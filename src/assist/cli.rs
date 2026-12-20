//! The CLI is a client of the same lease, planner and executor as the window.
use std::fs::File;
use std::io::{self, Read, Write};

use serde_json::json;
use tokio::sync::{mpsc, oneshot};

const HELP: &str = "Usage: mage assist [--json] [--control] [--] REQUEST...
       mage assist [--json] [--control] [--lines]

Without arguments, read one request from stdin. --lines reads one request per line.
--json (or --ndjson) emits newline-delimited JSON including requested results.
Observation only by default. --control requires review on the controlling terminal.";

#[derive(Default)]
struct Options {
    json: bool,
    control: bool,
    lines: bool,
    text: Option<String>,
}

fn parse(args: Vec<String>) -> Result<Option<Options>, &'static str> {
    let mut options = Options::default();
    let mut args = args.into_iter().peekable();
    while let Some(arg) = args.peek() {
        match arg.as_str() {
            "--json" | "--ndjson" => options.json = true,
            "--lines" => options.lines = true,
            "--control" => options.control = true,
            "--help" | "-h" => return Ok(None),
            "--" => {
                args.next();
                break;
            }
            "-" => break,
            flag if flag.starts_with('-') => {
                return Err("Unknown assist option. See mage assist --help.");
            }
            _ => break,
        }
        args.next();
    }
    let words: Vec<_> = args.collect();
    if !words.is_empty() && words != ["-"] {
        if options.lines {
            return Err("--lines reads stdin, not arguments.");
        }
        options.text = Some(words.join(" "));
    }
    Ok(Some(options))
}

fn event(out: &mut impl Write, kind: &str, message: &str) -> io::Result<()> {
    writeln!(out, "{}", json!({"type": kind, "message": message}))?;
    out.flush()
}

fn error(json: bool, code: i32, message: &str) -> i32 {
    if json {
        let _ = event(&mut io::stdout(), "error", message);
    } else {
        eprintln!("mage assist: {message}");
    }
    code
}

fn terminal() -> Option<File> {
    #[cfg(unix)]
    {
        use std::io::IsTerminal;
        let tty = File::options()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .ok()?;
        tty.is_terminal().then_some(tty)
    }
    #[cfg(not(unix))]
    None
}

#[cfg(any(unix, test))]
fn approved(answer: &[u8], challenge: &str) -> bool {
    answer.strip_suffix(b"\n") == Some(challenge.as_bytes())
}

// Never read an approval from stdin, even when stdin happens to be a terminal.
// A fresh challenge also prevents queued input from approving the next request.
fn review(mut tty: File, summary: String) -> bool {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let mut card = format!("\nReview: {}\n", summary.escape_debug());
        if let Some(png) = super::preview() {
            let Ok(preview) = image::load_from_memory(&png) else {
                return false;
            };
            for row in preview.thumbnail(72, 22).to_luma8().rows() {
                for pixel in row {
                    card.push(b" .:-=+*#%@"[usize::from(pixel[0]) * 9 / 255] as char);
                }
                card.push('\n');
            }
        }
        let challenge = format!("yes {}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
        if write!(
            tty,
            "{card}Type '{challenge}' to approve within 30 seconds, or Enter to decline: "
        )
        .and_then(|_| tty.flush())
        .is_err()
        {
            return false;
        }
        let mut fd = libc::pollfd {
            fd: tty.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: fd describes one live, exclusively borrowed pollfd for this call.
        if unsafe { libc::poll(&mut fd, 1, 30_000) } != 1 || fd.revents != libc::POLLIN {
            return false;
        }
        let mut answer = [0; 64];
        tty.read(&mut answer)
            .is_ok_and(|len| approved(&answer[..len], &challenge))
    }
    #[cfg(not(unix))]
    {
        let _ = (tty, summary);
        false
    }
}

enum Update {
    Progress(String),
    Review(String, oneshot::Sender<bool>),
    Finished(Result<String, String>),
}

// Do not use Tokio's blocking pool for terminal reads. Its runtime would wait
// for another line before exiting on Ctrl+C.
async fn input(lines: bool) -> io::Result<Option<String>> {
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let result = if lines {
            io::stdin().read_line(&mut text)
        } else {
            io::stdin().read_to_string(&mut text)
        };
        let _ = tx.send(result.map(|n| (n != 0 || !lines).then_some(text)));
    });
    rx.await.map_err(|_| io::Error::other("Input stopped."))?
}

fn completed(out: &mut impl Write, message: &str) -> io::Result<()> {
    if message.starts_with("Mark:") {
        event(out, "mark", message)?;
        return event(out, "done", "Request completed.");
    }
    event(out, "done", message)
}

async fn request(owner: String, text: String, tty: Option<File>, json: bool) -> i32 {
    if json && event(&mut io::stdout(), "status", "Processing request.").is_err() {
        return 1;
    }
    let (tx, mut rx) = mpsc::channel(1);
    std::thread::spawn(move || {
        let reviews = tx.clone();
        let result = super::request(
            owner,
            text,
            move |summary| {
                let (answer, reply) = oneshot::channel();
                reviews
                    .blocking_send(Update::Review(summary, answer))
                    .is_ok()
                    && reply.blocking_recv().unwrap_or(false)
            },
            |status| tx.blocking_send(Update::Progress(status)).is_ok(),
        );
        let _ = tx.blocking_send(Update::Finished(result));
    });
    while let Some(update) = rx.recv().await {
        match update {
            Update::Progress(message) => {
                if json {
                    if event(&mut io::stdout(), "status", &message).is_err() {
                        super::stop();
                        return 1;
                    }
                } else {
                    eprintln!("{message}");
                }
            }
            Update::Review(summary, answer) => {
                if json && event(&mut io::stdout(), "action", "Review required.").is_err() {
                    let _ = answer.send(false);
                    return 1;
                }
                let Some(file) = tty.as_ref().and_then(|t| t.try_clone().ok()) else {
                    let _ = answer.send(false);
                    continue;
                };
                std::thread::spawn(move || {
                    let _ = answer.send(review(file, summary));
                });
            }
            Update::Finished(Ok(message)) => {
                if json {
                    return i32::from(completed(&mut io::stdout().lock(), &message).is_err());
                }
                println!("{message}");
                return 0;
            }
            Update::Finished(Err(message)) => {
                return error(
                    json,
                    1,
                    if json {
                        "Request failed or declined."
                    } else {
                        &message
                    },
                );
            }
        }
    }
    error(json, 1, "Desktop assistance stopped.")
}

async fn session(mut options: Options) -> i32 {
    let mode = if options.control {
        "control"
    } else {
        "observe"
    };
    let owner = format!("cli:{mode}:{}", uuid::Uuid::new_v4());
    let mut exit = 0;
    loop {
        let text = match options.text.take() {
            Some(text) => text,
            None => match input(options.lines).await {
                Ok(Some(text)) => text,
                Ok(None) => return exit,
                Err(_) => return error(options.json, 1, "Could not read stdin."),
            },
        };
        let text = text.trim_end_matches(['\r', '\n']);
        let code = if text.trim().is_empty() {
            error(options.json, 2, "A request is required.")
        } else {
            let tty = if options.control {
                let Some(file) = terminal() else {
                    return error(
                        options.json,
                        2,
                        "--control requires a controlling terminal.",
                    );
                };
                Some(file)
            } else {
                None
            };
            request(owner.clone(), text.to_owned(), tty, options.json).await
        };
        exit = exit.max(code);
        if !options.lines {
            return exit;
        }
    }
}

pub fn run(args: Vec<String>) -> i32 {
    let json = args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--json" | "--ndjson"));
    let options = match parse(args) {
        Ok(Some(options)) => options,
        Ok(None) => {
            println!("{HELP}");
            return 0;
        }
        Err(message) => return error(json, 2, message),
    };
    let json = options.json;
    if !super::enabled() {
        return error(json, 2, "Desktop assistance is disabled.");
    }
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return error(json, 1, "Could not start the assist runtime.");
    };
    runtime.block_on(async {
        tokio::select! {
            biased;
            signal = tokio::signal::ctrl_c() => {
                super::stop();
                if signal.is_ok() {
                    error(json, 130, "Interrupted.")
                } else {
                    error(json, 1, "Could not listen for interrupts.")
                }
            }
            code = session(options) => code,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observation_is_default_and_literal_text_is_preserved() {
        let options = parse(vec!["type".into(), "  hello ".into()])
            .unwrap()
            .unwrap();
        assert!(!options.control);
        assert_eq!(options.text.as_deref(), Some("type   hello "));
        assert!(parse(vec!["--yes".into()]).is_err());
        assert!(parse(vec!["--lines".into(), "type hello".into()]).is_err());
    }

    #[test]
    fn piped_yes_or_an_old_answer_is_not_approval() {
        assert!(!approved(b"yes\n", "yes 123456"));
        assert!(!approved(b"yes 123455\n", "yes 123456"));
        assert!(approved(b"yes 123456\n", "yes 123456"));
    }

    #[test]
    fn events_are_one_json_object_per_line() {
        let mut out = Vec::new();
        event(&mut out, "status", "one\ntwo").unwrap();
        completed(&mut out, "Mark: private label\nprivate screen").unwrap();
        let lines = String::from_utf8(out).unwrap();
        assert!(lines.contains("Mark: private"));
        let events: Vec<serde_json::Value> = lines
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(events.len(), 3);
        assert_eq!(events[0]["type"], "status");
        assert_eq!(events[1]["type"], "mark");
        assert_eq!(events[2]["type"], "done");
    }
}
