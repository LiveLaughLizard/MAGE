//! Exercise the real CLI without user credentials or access to the user's desktop.
#![cfg(feature = "assist")]

use std::{fs, path::PathBuf, process::Command};

struct Profile(PathBuf);

#[test]
fn command_locale_is_user_only_and_environment_overrides_it() {
    let profile = Profile::new();
    fs::write(
        profile.0.join("config/config.toml"),
        "[desktop]\nenabled=true\nbackend='assist'\nlanguage='en'\nui_language='ko'\n",
    )
    .unwrap();
    fs::create_dir_all(profile.0.join(".mage")).unwrap();
    fs::write(
        profile.0.join(".mage/config.toml"),
        "[desktop]\nlanguage='ko'\n",
    )
    .unwrap();
    let args = ["--dry-run", "아래로 스크롤"];
    profile.run(&args, 2);
    let result = profile
        .command()
        .env("MAGE_ASSIST_LANGUAGE", "ko")
        .args(args)
        .output()
        .unwrap();
    assert!(result.status.success());
    profile.run(&["pause"], 0);
    let paused = profile.run(&["--json", "displays"], 1);
    let error: serde_json::Value = serde_json::from_str(paused.lines().last().unwrap()).unwrap();
    assert_eq!(error["code"], "paused");
}

impl Profile {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("mage-assist-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("config")).unwrap();
        Self(root)
    }

    fn command(&self) -> Command {
        let mut command = self.isolated(env!("CARGO_BIN_EXE_mage"));
        command.arg("assist");
        command
    }

    #[allow(clippy::disallowed_methods)] // Tests launch the CLI or Bash with an isolated profile.
    fn isolated(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        #[cfg(target_os = "linux")]
        {
            // Keep the loader path for Nix builds, but no desktop session or credentials.
            command.env_clear();
            if let Some(path) = std::env::var_os("LD_LIBRARY_PATH") {
                command.env("LD_LIBRARY_PATH", path);
            }
        }
        command
            .current_dir(&self.0)
            .env("HOME", &self.0)
            .env("MAGE_DATA_DIR", self.0.join("data"))
            .env("MAGE_CONFIG_DIR", self.0.join("config"))
            .env_remove("DISPLAY")
            .env_remove("MAGE_ASSIST_LANGUAGE")
            .env_remove("MAGE_ASSIST_PROTOCOL")
            .env_remove("MAGE_ASSIST_REQUIRE_LOGIND")
            .env_remove("WAYLAND_DISPLAY");
        command
    }

    fn run(&self, args: &[&str], status: i32) -> String {
        let output = self.command().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(status), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }
}

#[cfg(target_os = "linux")]
#[test]
fn bash_uses_the_installed_binary_for_local_suggestions() {
    let profile = Profile::new();
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_mage"))
        .parent()
        .unwrap();
    let output = profile
        .isolated("bash")
        .args([
            "--norc",
            "--noprofile",
            "-ec",
            r#"
            PATH=$1
            source "$2"
            complete -p mage >/dev/null
            COMP_WORDS=(mage assist --dr); COMP_CWORD=2
            _mage_assist_complete
            printf '%s\n' "${COMPREPLY[@]}"
            COMP_WORDS=(mage assist --json list w); COMP_CWORD=4
            _mage_assist_complete
            printf '%s\n' "${COMPREPLY[@]}"
            COMP_WORDS=(mage assist type private); COMP_CWORD=3
            _mage_assist_complete
            [[ ${#COMPREPLY[@]} == 0 ]]
        "#,
            "bash",
        ])
        .arg(bin)
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/completions/mage.bash"
        ))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"--dry-run\nworkflow\nworkflows\n");
}

#[test]
fn diagnostics_is_local_and_available_while_disabled_or_paused() {
    let profile = Profile::new();
    let report = || {
        let text = profile.run(&["--json", "--diagnostics"], 0);
        assert!(!text.contains(profile.0.to_str().unwrap()));
        let mut lines = text.lines();
        let value: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
        assert_eq!(value["type"], "diagnostics");
        let fields = value["report"].as_object().unwrap();
        assert_eq!(fields.len(), if cfg!(unix) { 11 } else { 10 });
        #[cfg(unix)]
        assert_eq!(fields["recording"], "idle");
        assert!(lines.next().unwrap().contains("\"done\""));
        assert!(lines.next().is_none());
        value["report"].clone()
    };
    assert_eq!(report()["enabled"], false);
    fs::write(
        profile.0.join("config/config.toml"),
        "[desktop]\nenabled = true\nbackend = \"assist\"\n",
    )
    .unwrap();
    assert_eq!(report()["enabled"], true);
    assert_eq!(report()["paused"], false);
    profile.run(&["pause"], 0);
    assert_eq!(report()["paused"], true);
    profile.run(&["--diagnostics", "resume"], 2);
    assert_eq!(report()["paused"], true);
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "Starts a private Xvfb display with RandR."]
fn screen_geometry_matches_legacy_descriptions() {
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Stdio};

    struct Server(Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let profile = Profile::new();
    fs::write(
        profile.0.join("config/config.toml"),
        "[desktop]\nenabled = true\nbackend = \"assist\"\n",
    )
    .unwrap();
    let mut server = Server(
        profile
            .isolated("Xvfb")
            .args([
                "-displayfd",
                "1",
                "-screen",
                "0",
                "1024x768x24",
                "-nolisten",
                "tcp",
            ])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut number = String::new();
    BufReader::new(server.0.stdout.take().unwrap())
        .read_line(&mut number)
        .unwrap();
    let display = format!(":{}", number.trim().parse::<u16>().unwrap());
    let run = |args: &[&str]| {
        let output = profile
            .command()
            .env("DISPLAY", &display)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let text = run(&["displays"]);
    assert!(text.ends_with(" (1024×768 at 0, 0)\n"), "{text}");
    assert_eq!(
        run(&["display", "0"]),
        format!("Selected {}.\n", text.trim_end())
    );
    let events = run(&["--json", "displays"]);
    let event = events
        .lines()
        .map(|s| serde_json::from_str::<serde_json::Value>(s).unwrap())
        .find(|v| v["type"] == "screens")
        .expect(&events);
    assert_eq!(event["displays"], serde_json::json!([text.trim_end()]));
    assert_eq!(
        event["bounds"],
        serde_json::json!([{"x":0,"y":0,"width":1024,"height":768}])
    );
    let invalid = profile
        .command()
        .env("DISPLAY", &display)
        .args(["--json", "display", "1"])
        .output()
        .unwrap();
    assert_eq!(invalid.status.code(), Some(1));
    let events = String::from_utf8(invalid.stdout).unwrap();
    let error: serde_json::Value = serde_json::from_str(events.lines().last().unwrap()).unwrap();
    assert_eq!(error["type"], "error");
    assert_eq!(error["code"], "request_failed");
    assert_eq!(error["message"], "Request failed or declined.");

    // Only send synthetic events to the server started above.
    check_global_shortcut(&profile, &display, false);
    check_global_shortcut(&profile, &display, true);
}

#[cfg(target_os = "linux")]
fn check_global_shortcut(profile: &Profile, display: &str, pause: bool) {
    use std::io::{BufRead, BufReader};
    use std::os::fd::AsRawFd;
    use std::process::Stdio;
    use x11rb::connection::Connection;
    use x11rb::protocol::{xproto::*, xtest::ConnectionExt as _};
    use xkeysym::key;

    let (conn, _) = x11rb::connect(Some(display)).unwrap();
    let setup = conn.setup();
    let first = setup.min_keycode;
    let map = conn
        .get_keyboard_mapping(first, setup.max_keycode - first + 1)
        .unwrap()
        .reply()
        .unwrap();
    let (symbol, flag) = if pause {
        (key::Pause, "--global-pause")
    } else {
        (key::Escape, "--global-stop")
    };
    let chord = [key::Control_L, key::Alt_L, symbol].map(|symbol| {
        first
            + map
                .keysyms
                .chunks_exact(map.keysyms_per_keycode.into())
                .position(|row| row[0] == symbol)
                .unwrap() as u8
    });
    let listener = || {
        let mut cmd = profile.command();
        cmd.env("DISPLAY", display)
            .args(["--json", flag])
            .stdout(Stdio::piped());
        cmd
    };
    let mut child = listener().spawn().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let stdout = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let next = || rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    assert!(next().contains("\"ready\""));
    assert!(!listener().output().unwrap().status.success());
    let root = profile.0.join("data/assist");
    let lock = fs::File::open(root.join("session.lock")).unwrap();
    // SAFETY: The profile lock remains open until the test finishes.
    assert_eq!(
        unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    let active = root.join(format!(".running-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&active).unwrap();
    let mut reversed = chord;
    reversed.reverse();
    for (kind, keys) in [(KEY_PRESS_EVENT, chord), (KEY_RELEASE_EVENT, reversed)] {
        for code in keys {
            conn.xtest_fake_input(kind, code, 0, 0, 0, 0, 0)
                .unwrap()
                .check()
                .unwrap();
        }
    }
    let result = next();
    child.kill().unwrap();
    child.wait().unwrap();
    let expected = if pause { "\"pause\"" } else { "\"stop\"" };
    assert!(result.contains(expected), "{result}");
    assert_eq!(root.join("paused").exists(), pause);
    assert_eq!(active.exists(), pause);
}

#[cfg(target_os = "linux")]
#[test]
fn slow_mode_does_not_grant_control_or_change_a_dry_run() {
    let profile = Profile::new();
    assert_eq!(profile.run(&["--complete", "--sl"], 0), "--slow\n");
    profile.run(&["--slow", "--diagnostics"], 2);
    profile.run(&["--slow", "type private"], 2);
    fs::write(
        profile.0.join("config/config.toml"),
        "[desktop]\nenabled = true\nbackend = \"assist\"\n",
    )
    .unwrap();
    profile.run(&["--slow", "type private"], 1);
    assert_eq!(
        profile.run(&["--slow", "--dry-run", "type private"], 0),
        profile.run(&["--dry-run", "type private"], 0)
    );
}

#[test]
fn completions_are_local_and_errors_have_stable_codes() {
    let profile = Profile::new();
    assert_eq!(profile.run(&["--complete", "--dr"], 0), "--dry-run\n");
    let output = profile.run(&["--ndjson", "--complete", "list", "w"], 0);
    let events: Vec<serde_json::Value> = output
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events.len(), 3);
    assert_eq!(events[0]["type"], "completion");
    assert_eq!(events[0]["message"], "list workflow");
    assert_eq!(events[1]["message"], "list workflows");
    assert_eq!(events[2]["type"], "done");
    for (request, status, code) in [
        ("--bogus", 2, "invalid_options"),
        ("help", 2, "disabled"),
        ("stop", 1, "stop_failed"),
    ] {
        let output = profile.run(&["--json", request], status);
        let event: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(event["type"], "error");
        assert_eq!(event["code"], code);
        assert_eq!(event["exit_code"], status);
    }
}

#[test]
fn provider_selection_is_explicit_and_model_bound() {
    let home = Profile::new();
    for flags in [
        vec!["--provider", "../lab"],
        vec!["--provider", "https://example.invalid"],
        vec!["--model", ""],
        vec!["--model", "--json"],
        vec!["--model", "a", "--model", "b"],
        vec!["--model=", "--diagnostics"],
        vec!["--provider=lab", "--provider", "lab"],
        vec!["--model", "other", "--provider", "lab"],
    ] {
        let output = home
            .command()
            .env("MAGE_ASSIST_LAB_PROTOCOL", "gemini")
            .env(
                "MAGE_ASSIST_LAB_ENDPOINT",
                "http://127.0.0.1:1/models/vision:generateContent",
            )
            .args(flags)
            .arg("--diagnostics")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
    }
    let output = home
        .command()
        .env("MAGE_ASSIST_LAB_PROTOCOL", "gemini")
        .env(
            "MAGE_ASSIST_LAB_ENDPOINT",
            "http://127.0.0.1:1/models/vision:generateContent",
        )
        .env("MAGE_ASSIST_LAB_MODEL", "other")
        .args(["--provider=lab", "--model=vision", "--diagnostics"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(!String::from_utf8(output.stdout).unwrap().contains("vision"));
}

#[test]
fn implicit_stdin_stream_keeps_failures_and_dash_reads_one_payload() {
    use std::io::Write;
    use std::process::Stdio;

    let home = Profile::new();
    fs::write(
        home.0.join("config/config.toml"),
        "[desktop]\nenabled = true\nbackend = \"assist\"\n",
    )
    .unwrap();
    for (flags, input, status, count) in [
        (vec![], "\nhelp\r\n\t\nhelp", 0, 2),
        (vec![], "ask no-image\nhelp\n", 1, 2),
        (vec![], "", 0, 0),
        (vec!["-"], "ask no-image\nhelp\n", 1, 1),
    ] {
        let mut child = home
            .command()
            .arg("--json")
            .args(flags)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(status), "{output:?}");
        let events = String::from_utf8(output.stdout).unwrap();
        let terminal = events.matches("\"type\":\"done\"").count()
            + events.matches("\"type\":\"error\"").count();
        assert_eq!(terminal, count, "{events}");
    }
}

#[test]
fn in_session_previews_route_the_whole_catalogue_without_a_planner() {
    use std::io::Write;
    use std::process::Stdio;

    let home = Profile::new();
    fs::write(
        home.0.join("config/config.toml"),
        "[desktop]\nenabled = true\nbackend = \"assist\"\n",
    )
    .unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut input = String::new();
    for line in include_str!("../src/assist/fixtures/opensky-shortcuts.txt")
        .lines()
        .filter(|line| !line.starts_with('#'))
    {
        input.push_str(&format!("dry run {}\n", line.split('|').next().unwrap()));
    }
    let data: serde_json::Value =
        serde_json::from_str(include_str!("../src/assist/fixtures/opensky-phrases.json")).unwrap();
    for entry in data.as_object().unwrap().values() {
        for key in ["up", "down", "calculator", "browser"] {
            let cell = &entry[key];
            for phrase in cell
                .as_array()
                .map_or(std::slice::from_ref(cell), Vec::as_slice)
            {
                input.push_str(&format!("dry run {}\n", phrase.as_str().unwrap()));
            }
        }
    }
    assert_eq!(input.lines().count(), 444);
    input.push_str("dry run ask private\n");
    let address = listener.local_addr().unwrap();
    let mut child = home
        .command()
        .args(["--lines", "--json"])
        .env(
            "MAGE_ASSIST_ENDPOINT",
            format!("http://{address}/v1/chat/completions"),
        )
        .env("MAGE_ASSIST_MODEL", "never")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()).unwrap());
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    let events = String::from_utf8(output.stdout).unwrap();
    assert_eq!(events.matches("Dry run only:").count(), 444);
    assert_eq!(events.matches("\"type\":\"error\"").count(), 1);
    assert!(!events.contains("private"));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn dry_run_never_opens_a_desktop_or_echoes_typed_content() {
    let home = Profile::new();
    fs::write(
        home.0.join("config/config.toml"),
        "[desktop]\nenabled = true\nbackend = \"assist\"\n",
    )
    .unwrap();
    let output = home.run(&["--json", "--dry-run", "type private  "], 0);
    let event: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(event["type"], "done");
    assert!(output.contains("Type 9 characters") && !output.contains("private"));
    home.run(&["--dry-run", "ask test"], 2);
    home.run(&["--dry-run", "--control", "type test"], 2);
    let data = home.0.join("data/assist");
    fs::create_dir_all(&data).unwrap();
    let path = data.join("workflows.json");
    let fixture = r#"{"version":1,"workflows":{"draft":[{"act":{"action":"type","text":"{{body}}"}},{"expect":"Ready"}]}}"#;
    fs::write(&path, fixture).unwrap();
    home.run(&["--dry-run", "run workflow draft"], 2);
    let preview = home.run(
        &["--dry-run", r#"run workflow draft {"body":"private"}"#],
        0,
    );
    assert!(preview.contains("1. type [redacted]") && preview.contains("2. expect [redacted]"));
    assert!(!preview.contains("private") && !preview.contains("Ready"));
    use std::{io::Write, process::Stdio};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!(
        "http://{}/v1/chat/completions",
        listener.local_addr().unwrap()
    );
    let mut input =
        String::from("\nask no-image\n \t\r\nrun workflow draft {\"body\":\"private\"}\n");
    for line in include_str!("../src/assist/fixtures/opensky-shortcuts.txt")
        .lines()
        .filter(|line| !line.starts_with('#'))
    {
        input.push_str(line.split('|').next().unwrap());
        input.push('\n');
    }
    let mut child = home
        .command()
        .args(["--lines", "--json", "--dry-run"])
        .env("MAGE_ASSIST_ENDPOINT", endpoint)
        .env("MAGE_ASSIST_MODEL", "never")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let events = String::from_utf8(output.stdout).unwrap();
    assert_eq!(events.matches("\"type\":\"done\"").count(), 41, "{events}");
    assert_eq!(events.matches("\"type\":\"error\"").count(), 1);
    assert!(!events.contains("private"));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), fixture);
}

#[cfg(target_os = "linux")]
#[test]
fn wayland_indicators_prevent_x11_fallback_before_review() {
    let profile = Profile::new();
    fs::write(
        profile.0.join("config/config.toml"),
        "[desktop]\nenabled = true\nbackend = \"assist\"\n",
    )
    .unwrap();
    for (key, value) in [
        ("WAYLAND_SOCKET", "99"),
        ("WAYLAND_DISPLAY", "missing"),
        ("SWAYSOCK", "missing"),
        ("NIRI_SOCKET", "missing"),
        ("HYPRLAND_INSTANCE_SIGNATURE", "missing"),
        ("XDG_SESSION_TYPE", "Wayland"),
        ("XDG_SESSION_TYPE", " wayland "),
    ] {
        let output = profile
            .command()
            .env_remove("WAYLAND_SOCKET")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("SWAYSOCK")
            .env_remove("XDG_SESSION_TYPE")
            .env("XDG_RUNTIME_DIR", &profile.0)
            .env_remove("DISPLAY")
            .env(key, value)
            .args(["--control", "type hello"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("Wayland input blocked"),
            "{output:?}"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn idle_line_client_releases_lease_and_reports_interrupt() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;

    let profile = Profile::new();
    fs::write(
        profile.0.join("config/config.toml"),
        "[desktop]\nenabled = true\nbackend = \"assist\"\n",
    )
    .unwrap();
    let mut child = profile
        .command()
        .args(["--json", "--lines"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut event =
        || serde_json::from_str::<serde_json::Value>(&lines.next().unwrap().unwrap()).unwrap();
    for _ in 0..2 {
        writeln!(input, "list workflows").unwrap();
        assert_eq!(event()["type"], "status");
        assert_eq!(event()["type"], "done");
        assert!(profile.run(&["help"], 0).contains("displays"));
    }
    // SAFETY: This is our live child, which has not been reaped.
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
    for _ in 0..200 {
        if let Some(status) = child.try_wait().unwrap() {
            assert_eq!(status.code(), Some(130));
            let error = event();
            assert_eq!(error["code"], "interrupted");
            assert_eq!(error["exit_code"], 130);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
    panic!("The line client did not exit while stdin was open.");
}

#[cfg(target_os = "linux")]
#[test]
#[allow(clippy::disallowed_methods)] // The private bus is Linux-only.
fn logind_guard_requires_an_active_unlocked_session_on_a_private_bus() {
    use std::io::{BufRead, BufReader};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Bus(std::process::Child);
    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    struct Manager;
    #[zbus::interface(name = "org.freedesktop.login1.Manager")]
    impl Manager {
        #[zbus(name = "GetSessionByPID")]
        fn get_session(&self, pid: u32) -> zbus::zvariant::OwnedObjectPath {
            assert_eq!(pid, 0);
            "/org/freedesktop/login1/session/self".try_into().unwrap()
        }
    }
    struct Seat(Arc<AtomicBool>, Arc<AtomicBool>);
    #[zbus::interface(name = "org.freedesktop.login1.Session")]
    impl Seat {
        #[zbus(property)]
        fn active(&self) -> bool {
            self.0.load(Ordering::SeqCst)
        }
        #[zbus(property)]
        fn locked_hint(&self) -> bool {
            self.1.load(Ordering::SeqCst)
        }
    }

    let mut bus = Bus(Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address=1"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap());
    let mut addr = String::new();
    BufReader::new(bus.0.stdout.take().unwrap())
        .read_line(&mut addr)
        .unwrap();
    let active = Arc::new(AtomicBool::new(true));
    let locked = Arc::new(AtomicBool::new(false));
    let server = zbus::blocking::connection::Builder::address(addr.trim())
        .unwrap()
        .name("org.freedesktop.login1")
        .unwrap()
        .serve_at("/org/freedesktop/login1", Manager)
        .unwrap()
        .serve_at(
            "/org/freedesktop/login1/session/self",
            Seat(active.clone(), locked.clone()),
        )
        .unwrap()
        .build()
        .unwrap();
    let profile = Profile::new();
    fs::write(
        profile.0.join("config/config.toml"),
        "[desktop]\nenabled = true\nbackend = \"assist\"\n",
    )
    .unwrap();
    let allowed = || {
        profile
            .command()
            .env("DBUS_SYSTEM_BUS_ADDRESS", addr.trim())
            .env("MAGE_ASSIST_REQUIRE_LOGIND", "1")
            .arg("list workflows")
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(allowed());
    locked.store(true, Ordering::SeqCst);
    assert!(!allowed());
    locked.store(false, Ordering::SeqCst);
    active.store(false, Ordering::SeqCst);
    assert!(!allowed());
    active.store(true, Ordering::SeqCst);
    assert!(allowed());
    drop(server);
    assert!(!allowed());
}

#[cfg(all(target_os = "linux", feature = "assist-audio"))]
#[test]
fn concurrent_control_client_cannot_save_during_review() {
    use std::{
        io::{BufRead, BufReader, Write},
        os::{fd::FromRawFd, unix::process::CommandExt},
        process::{Child, Stdio},
        ptr::null_mut,
    };

    fn control(profile: &Profile, request: &str) -> (Child, fs::File) {
        let (mut master, mut slave) = (-1, -1);
        // SAFETY: openpty writes two fresh descriptors. Each is owned exactly once.
        let (master, slave) = unsafe {
            assert_eq!(
                libc::openpty(&mut master, &mut slave, null_mut(), null_mut(), null_mut()),
                0
            );
            (fs::File::from_raw_fd(master), fs::File::from_raw_fd(slave))
        };
        let mut command = profile.command();
        command
            .args(["--control", "--json", request])
            .env("MAGE_ASSIST_WHISPER_PORT", "1")
            .stdin(slave)
            .stdout(Stdio::piped());
        // SAFETY: Only session and terminal syscalls run between fork and exec.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        (command.spawn().unwrap(), master)
    }

    fn event(line: std::io::Result<String>) -> serde_json::Value {
        serde_json::from_str(&line.unwrap()).unwrap()
    }

    for (signal, pause) in [
        (0, false),
        (libc::SIGINT, false),
        (libc::SIGSTOP, false),
        (libc::SIGSTOP, true),
    ] {
        let profile = Profile::new();
        fs::write(
            profile.0.join("config/config.toml"),
            "[desktop]\nenabled = true\nbackend = \"assist\"\n",
        )
        .unwrap();
        // The action event signals that review holds the lease. Never approve recording.
        let (mut owner, mut tty) = control(&profile, "listen 1");
        let mut events = BufReader::new(owner.stdout.take().unwrap())
            .lines()
            .map(event);
        assert_eq!(events.next().unwrap()["type"], "status");
        assert_eq!(events.next().unwrap()["type"], "action");

        let save = r#"save workflow Race ["wait"]"#;
        let (contender, _tty) = control(&profile, save);
        let output = contender.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        let rejected: Vec<_> = output.stdout.lines().map(event).collect();
        assert_eq!(rejected.len(), 2);
        assert_eq!(rejected[0]["type"], "status");
        assert_eq!(rejected[1]["type"], "error");
        assert!(!profile.0.join("data/assist/workflows.json").exists());

        let pid = owner.id() as libc::pid_t;
        if signal == 0 {
            tty.write_all(b"\n").unwrap();
        } else {
            // SAFETY: The unreaped child's PID cannot have been reused.
            assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
        }
        if signal == libc::SIGSTOP {
            let mut status = 0;
            // SAFETY: Only observe this child, writing one status word.
            let waited = unsafe { libc::waitpid(pid, &mut status, libc::WUNTRACED) };
            assert_eq!(waited, pid);
            assert!(libc::WIFSTOPPED(status));
            let action = if pause { "pause" } else { "stop" };
            let stop = profile.command().args(["--json", action]).output();
            let early = pause.then(|| profile.command().arg("resume").output());
            // SAFETY: Resume the same stopped child before checking the result.
            assert_eq!(unsafe { libc::kill(pid, libc::SIGCONT) }, 0);
            let stop = stop.unwrap();
            assert!(stop.status.success(), "{stop:?}");
            assert_eq!(event(stop.stdout.lines().last().unwrap())["type"], "done");
            if let Some(result) = early {
                assert_eq!(result.unwrap().status.code(), Some(1));
            }
        }
        let resumed = std::time::Instant::now();
        let terminal = events.next().unwrap();
        assert_eq!(terminal["type"], "error");
        assert!(resumed.elapsed() < std::time::Duration::from_secs(10));
        assert!(events.next().is_none());
        assert_eq!(
            owner.wait().unwrap().code(),
            Some(if signal == libc::SIGINT { 130 } else { 1 })
        );

        if pause {
            profile.run(&["list workflows"], 1);
            assert!(profile.run(&["resume"], 0).contains("ready"));
            assert!(!profile.0.join("data/assist/workflows.json").exists());
        }
        // The very same request must succeed once the owner releases the lease.
        let (retry, _tty) = control(&profile, save);
        let output = retry.wait_with_output().unwrap();
        assert!(output.status.success());
        let accepted: Vec<_> = output.stdout.lines().map(event).collect();
        assert_eq!(accepted.len(), 2);
        assert_eq!(accepted[0]["type"], "status");
        assert_eq!(accepted[1]["type"], "done");
        assert!(profile.0.join("data/assist/workflows.json").is_file());
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn project_cannot_enable_assist_and_read_only_client_cannot_save_or_send_input() {
    let profile = Profile::new();
    let config = "[desktop]\nenabled = true\nbackend = \"assist\"\n";
    fs::write(profile.0.join("mage.toml"), config).unwrap();
    profile.run(&["help"], 2);
    fs::write(profile.0.join("config/config.toml"), config).unwrap();
    assert!(profile.run(&["help"], 0).contains("displays"));
    profile.run(&["save workflow Bad [\"wait\"]"], 1);
    profile.run(&["type private"], 1);
    for command in [
        "duplex 1",
        "transcribe 1",
        "narrate hello",
        "auto click",
        "portal probe",
        "portal stream",
        "portal record 3",
        "portal record webm 3",
        "portal bind 20 30",
        "portal guard",
    ] {
        profile.run(&[command], 1);
    }
    let json = profile.run(&["--json", "list workflows"], 0);
    let lines = json
        .lines()
        .map(|s| serde_json::from_str::<serde_json::Value>(s).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["type"], "status");
    assert_eq!(lines[1]["type"], "done");
    assert_eq!(lines[1]["message"], "No saved workflows");
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let lock = fs::File::open(profile.0.join("data/assist/session.lock")).unwrap();
        // SAFETY: The file remains open while the second client runs.
        assert_eq!(
            unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        profile.run(&["help"], 1);
        drop(lock);
        profile.run(&["help"], 0);
    }
}
