//! Exercise the real CLI with neither a desktop nor provider credentials.
#![cfg(feature = "assist")]

use std::{fs, path::PathBuf, process::Command};

struct Profile(PathBuf);

impl Profile {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("mage-assist-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("config")).unwrap();
        Self(root)
    }

    #[allow(clippy::disallowed_methods)] // Integration tests spawn the compiled binary, not a user command.
    fn run(&self, args: &[&str], status: i32) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_mage"))
            .current_dir(&self.0)
            .env("HOME", &self.0)
            .env("MAGE_DATA_DIR", self.0.join("data"))
            .env("MAGE_CONFIG_DIR", self.0.join("config"))
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .arg("assist")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(status), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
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
