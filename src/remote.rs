//! Where shell commands run: on this machine (the default, sandboxed), in a Docker or
//! Podman container, or on another machine over SSH. From the user's own config only
//! (a project's could otherwise send every command somewhere of its choosing):
//!
//! ```toml
//! [shell]
//! backend = "docker"          # or "ssh"; "local" is the default
//! image = "rust:1.90"         # docker: a fresh container per command from this image,
//! container = "dev"           #   or commands run in this running container
//! runtime = "podman"          # docker: the program (default docker)
//! network = false             # docker: no network in the container
//! host = "me@build-box"       # ssh: where commands run
//! remote_dir = "/srv/app"     # ssh: the project's copy there (default: the same path)
//! ```
//!
//! A container gets the project mounted at the same path, so the file tools and the
//! commands see the same files. Over SSH, commands run in the remote copy: keep it in
//! step (a shared filesystem, or a sync tool), since the file tools work on this
//! machine's copy.

use serde::Deserialize;
use std::path::Path;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ShellConfig {
    pub backend: Option<String>,
    pub image: Option<String>,
    pub container: Option<String>,
    pub runtime: Option<String>,
    pub network: Option<bool>,
    pub host: Option<String>,
    pub remote_dir: Option<String>,
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

impl ShellConfig {
    fn backend(&self) -> &str {
        self.backend.as_deref().unwrap_or("local")
    }

    /// Whether commands run somewhere other than this machine's sandbox.
    pub fn remote(&self) -> bool {
        matches!(self.backend(), "docker" | "podman" | "ssh")
    }

    /// The command line that runs `command` in `workdir` there, or `None` to run it here.
    pub fn argv(
        &self,
        command: &str,
        workdir: &Path,
        root: &Path,
    ) -> anyhow::Result<Option<Vec<String>>> {
        // Where `workdir` is inside the project, in `/` form.
        let inside = posix(workdir.strip_prefix(root).unwrap_or(Path::new("")));
        let below = |top: &str| {
            if inside.is_empty() {
                top.to_owned()
            } else {
                format!("{}/{inside}", top.trim_end_matches('/'))
            }
        };
        match self.backend() {
            "local" | "" => Ok(None),
            "docker" | "podman" => {
                let runtime = self.runtime.clone().unwrap_or_else(|| {
                    if self.backend() == "podman" {
                        "podman".into()
                    } else {
                        "docker".into()
                    }
                });
                let mut argv = vec![runtime];
                // The project, mounted where it is here; a Windows path can't be one in a
                // Linux container, so there it's /workspace.
                let mounted = if cfg!(windows) {
                    "/workspace".to_owned()
                } else {
                    root.display().to_string()
                };
                let workdir = below(&mounted);
                if let Some(container) = self.container.as_deref().filter(|c| !c.is_empty()) {
                    argv.extend([
                        "exec".into(),
                        "-i".into(),
                        "-w".into(),
                        workdir,
                        container.to_owned(),
                    ]);
                } else {
                    let image =
                        self.image
                            .as_deref()
                            .filter(|i| !i.is_empty())
                            .ok_or_else(|| {
                                anyhow::anyhow!(
                                    "[shell] backend = \"docker\" needs an `image` or a `container`"
                                )
                            })?;
                    let mount = format!("{}:{mounted}", root.display());
                    argv.extend(
                        [
                            "run", "--rm", "-i", "--init", "-v", &mount, "-w", &workdir, "-e",
                            "CRACK=1",
                        ]
                        .map(str::to_owned),
                    );
                    if self.network == Some(false) {
                        argv.extend(["--network".into(), "none".into()]);
                    }
                    // Files the command makes belong to the user, not root.
                    #[cfg(unix)]
                    {
                        // SAFETY: getuid and getgid can't fail.
                        let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
                        argv.extend(["--user".into(), format!("{uid}:{gid}")]);
                    }
                    argv.push(image.to_owned());
                }
                argv.extend(["bash".into(), "-lc".into(), command.to_owned()]);
                Ok(Some(argv))
            }
            "ssh" => {
                let host = self
                    .host
                    .as_deref()
                    .filter(|h| !h.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("[shell] backend = \"ssh\" needs a `host`"))?;
                let there = match self.remote_dir.as_deref().filter(|d| !d.is_empty()) {
                    Some(dir) => below(dir),
                    None => below(&posix(root)),
                };
                let remote = format!("cd {} && bash -lc {}", quote(&there), quote(command));
                Ok(Some(
                    [
                        "ssh",
                        "-o",
                        "BatchMode=yes",
                        "-o",
                        "ConnectTimeout=15",
                        host,
                        "--",
                        &remote,
                    ]
                    .map(str::to_owned)
                    .to_vec(),
                ))
            }
            other => anyhow::bail!("[shell] backend {other:?}: use local, docker, podman or ssh"),
        }
    }

    /// Where commands run, in a few words (the sidebar).
    pub fn summary(&self) -> String {
        match self.backend() {
            "ssh" => format!("ssh {}", self.host.as_deref().unwrap_or("?")),
            other => match (&self.container, &self.image) {
                (Some(c), _) => format!("{other} exec {c}"),
                (None, Some(i)) => format!("{other} {i}"),
                _ => other.to_owned(),
            },
        }
    }

    /// A line for the system prompt saying where commands run.
    pub fn describe(&self) -> Option<String> {
        let place = match self.backend() {
            "docker" | "podman" => match (&self.container, &self.image) {
                (Some(c), _) => format!("inside the running container `{c}`"),
                (None, Some(i)) => format!(
                    "in a fresh `{i}` container each time (the project mounted at the same path)"
                ),
                _ => return None,
            },
            "ssh" => format!(
                "on {} over SSH, in {}",
                self.host.as_deref().unwrap_or("?"),
                self.remote_dir.as_deref().unwrap_or("the same path")
            ),
            _ => return None,
        };
        Some(format!(
            "\n# Shell\nYour shell commands run {place}, not on the user's machine: tools and files there are \
             what count. The file tools (read, edit, write) work on the user's copy of the project.\n"
        ))
    }
}

/// `path` with `/` between its parts, as the far side (a container, an SSH host) wants.
fn posix(path: &Path) -> String {
    use std::path::Component;
    let parts: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            // The root becomes the empty part before the first `/`.
            Component::RootDir => Some(String::new()),
            Component::CurDir => None,
            other => Some(other.as_os_str().to_string_lossy().into_owned()),
        })
        .collect();
    match parts.as_slice() {
        [only] if only.is_empty() => "/".into(),
        _ => parts.join("/"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_wrapped_for_where_they_run() {
        let root = Path::new("/home/me/app");
        let docker = ShellConfig {
            backend: Some("docker".into()),
            image: Some("rust:1".into()),
            network: Some(false),
            ..Default::default()
        };
        let argv = docker
            .argv("cargo test", &root.join("crates/a"), root)
            .unwrap()
            .unwrap();
        let line = argv.join(" ");
        // On Windows the project is mounted at /workspace.
        let there = if cfg!(windows) {
            "/workspace"
        } else {
            "/home/me/app"
        };
        assert!(
            line.starts_with(&format!(
                "docker run --rm -i --init -v /home/me/app:{there} -w {there}/crates/a"
            )),
            "{line}"
        );
        assert!(
            line.contains("--network none") && line.ends_with("rust:1 bash -lc cargo test"),
            "{line}"
        );

        let exec = ShellConfig {
            backend: Some("docker".into()),
            container: Some("dev".into()),
            ..Default::default()
        };
        assert_eq!(
            exec.argv("ls", root, root).unwrap().unwrap().join(" "),
            format!("docker exec -i -w {there} dev bash -lc ls")
        );
        assert_eq!(posix(Path::new("/")), "/");
        assert_eq!(posix(Path::new("a/./b")), "a/b");

        let ssh = ShellConfig {
            backend: Some("ssh".into()),
            host: Some("me@box".into()),
            remote_dir: Some("/srv/app".into()),
            ..Default::default()
        };
        let argv = ssh
            .argv("echo 'hi'", &root.join("src"), root)
            .unwrap()
            .unwrap();
        assert_eq!(
            argv.last().unwrap(),
            r"cd '/srv/app/src' && bash -lc 'echo '\''hi'\'''"
        );
        assert_eq!(
            argv[..6],
            [
                "ssh",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=15",
                "me@box"
            ]
        );

        assert!(
            ShellConfig::default()
                .argv("ls", root, root)
                .unwrap()
                .is_none()
        );
        assert!(
            ShellConfig {
                backend: Some("docker".into()),
                ..Default::default()
            }
            .argv("ls", root, root)
            .is_err()
        );
    }
}
