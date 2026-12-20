//! Reviewed application activation and standard folders use fixed bus identities.

use std::{
    collections::HashMap,
    fs::File,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
use zbus::{
    blocking::{Connection, connection::Builder, fdo::DBusProxy},
    zvariant::Value,
};

// Each key has one destination for both review and execution. In particular,
// browser means GNOME Web, not whichever browser is running or set as default.
const TARGETS: &[(&str, &str)] = &[
    ("browser", "org.gnome.Epiphany"),
    ("calculator", "org.gnome.Calculator"),
    ("calendar", "org.gnome.Calendar"),
    ("camera", "org.gnome.Snapshot"),
    ("files", "org.gnome.Nautilus"),
    ("mail", "org.gnome.Geary"),
    ("music", "org.gnome.Music"),
    ("notes", "org.gnome.Notes"),
    ("settings", "org.gnome.Settings"),
    ("textedit", "org.gnome.TextEditor"),
];

/// Show the same fixed bus identity at review that activation will use.
pub(super) fn destination(app: &str) -> Option<&'static str> {
    TARGETS.iter().find_map(|&(id, name)| {
        (id == app && super::action::app_id(id) == Some(id)).then_some(name)
    })
}

fn discover(name: &'static str) -> Result<Connection, String> {
    let connection = Builder::session()
        .and_then(|builder| builder.method_timeout(Duration::from_secs(5)).build())
        .map_err(|e| e.to_string())?;
    let bus = DBusProxy::new(&connection).map_err(|e| e.to_string())?;
    let names = bus.list_activatable_names().map_err(|e| e.to_string())?;
    if names.iter().any(|n| n.as_str() == name)
        || bus
            .name_has_owner(name.try_into().map_err(|_| "Invalid application ID.")?)
            .map_err(|e| e.to_string())?
    {
        Ok(connection)
    } else {
        Err("The application is unavailable on the session bus.".into())
    }
}

fn connect(name: &'static str) -> Result<Connection, String> {
    // Method timeouts do not cover the bus handshake. A stalled worker can
    // only query the bus, never activate an app after the caller times out.
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::AcqRel) {
        return Err("Application discovery is busy.".into());
    }
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let result = discover(name);
            BUSY.store(false, Ordering::Release);
            let _ = tx.send(result);
        })
        .map_err(|e| {
            BUSY.store(false, Ordering::Release);
            e.to_string()
        })?;
    rx.recv_timeout(Duration::from_secs(1))
        .map_err(|_| "Application discovery timed out.")?
}

pub fn available(app: &str) -> bool {
    if let Some(folder) = folder(app) {
        return folder.is_ok() && connect(FILE_MANAGER).is_ok();
    }
    destination(app).is_some_and(|name| connect(name).is_ok())
}

pub fn activate(app: &str) -> Result<(), String> {
    if super::cancelled() {
        return Err("Stopped.".into());
    }
    let name = destination(app).ok_or("Unsupported application.")?;
    let connection = connect(name)?;
    let path = format!("/{}", name.replace('.', "/"));
    let platform_data = HashMap::<&str, Value<'_>>::new();
    if super::cancelled() {
        return Err("Stopped.".into());
    }
    connection
        .call_method(
            Some(name),
            path.as_str(),
            Some("org.freedesktop.Application"),
            "Activate",
            &(platform_data,),
        )
        .map_err(|e| format!("Could not activate {app}: {e}"))?;
    Ok(())
}

const FILE_MANAGER: &str = "org.freedesktop.FileManager1";
const UNAVAILABLE: &str = "No safe private XDG folder is available for this request.";

pub(super) struct Folder {
    id: &'static str,
    uri: reqwest::Url,
    directory: File,
}

pub(super) fn folder(input: &str) -> Option<Result<Folder, String>> {
    let id = super::action::FOLDERS
        .iter()
        .copied()
        .find(|&id| id == input)?;
    Some(Folder::resolve(id).ok_or_else(|| UNAVAILABLE.into()))
}

// Open one component at a time beneath a pinned parent. O_NOFOLLOW on just
// the last component would allow an intermediate link to redirect the walk.
fn private_directory(home: &Path, path: &Path) -> Option<File> {
    if !home.is_absolute() || home.parent().is_none() || path == home || !path.starts_with(home) {
        return None;
    }
    let open = |path: &Path| {
        File::options()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)
            .ok()
    };
    let mut dir = open(Path::new("/"))?;
    let mut prefix = PathBuf::from("/");
    let mut private = false;
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    for component in path.components().skip(1) {
        let Component::Normal(name) = component else {
            return None;
        };
        if prefix.starts_with(home) && name.as_encoded_bytes().starts_with(b".") {
            return None;
        }
        prefix.push(name);
        dir = open(&PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd())).join(name))?;
        if prefix.starts_with(home) {
            let meta = dir.metadata().ok()?;
            if meta.uid() != uid || meta.mode() & 0o022 != 0 {
                return None;
            }
            private |= meta.mode() & 0o077 == 0;
        }
    }
    (private && prefix.as_os_str() == path.as_os_str()).then_some(dir)
}

impl Folder {
    fn resolve(id: &'static str) -> Option<Self> {
        let path = match id {
            "desktop" => dirs::desktop_dir(),
            "documents" => dirs::document_dir(),
            "downloads" => dirs::download_dir(),
            "pictures" => dirs::picture_dir(),
            "videos" => dirs::video_dir(),
            _ => None,
        }?;
        let directory = private_directory(&dirs::home_dir()?, &path)?;
        let uri = reqwest::Url::from_file_path(&path).ok()?;
        Some(Self { id, uri, directory })
    }

    pub(super) fn description(&self) -> String {
        format!("Show {:?} via {FILE_MANAGER}: {}", self.id, self.uri)
    }

    pub(super) fn show(self) -> Result<(), String> {
        if super::cancelled() {
            return Err("Stopped.".into());
        }
        let connection = connect(FILE_MANAGER)?;
        // Recheck after review and discovery. Keep the original descriptor
        // alive so even a replacement under the same name cannot reuse its inode.
        let current = Self::resolve(self.id).ok_or(UNAVAILABLE)?;
        let before = self.directory.metadata().map_err(|_| UNAVAILABLE)?;
        let after = current.directory.metadata().map_err(|_| UNAVAILABLE)?;
        if current.uri != self.uri || before.dev() != after.dev() || before.ino() != after.ino() {
            return Err("The reviewed folder changed.".into());
        }
        if super::cancelled() {
            return Err("Stopped.".into());
        }
        connection
            .call_method(
                Some(FILE_MANAGER),
                "/org/freedesktop/FileManager1",
                Some(FILE_MANAGER),
                "ShowFolders",
                &(vec![self.uri.as_str()], ""),
            )
            .map_err(|_| "Could not show the reviewed folder.".to_owned())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assist::action::{FOLDERS, app_id};
    use std::fs;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};

    #[test]
    fn targets_are_canonical_catalogue_apps() {
        let mut keys = std::collections::HashSet::new();
        for &(id, name) in TARGETS {
            assert!(keys.insert(id));
            assert_eq!(app_id(id), Some(id));
            assert!(!FOLDERS.contains(&id));
            assert_eq!(destination(id), Some(name));
        }
        assert_eq!(destination("calculator"), Some("org.gnome.Calculator"));
        assert_eq!(destination("browser"), Some("org.gnome.Epiphany"));
        assert_eq!(destination("camera"), Some("org.gnome.Snapshot"));
        assert_eq!(destination("mail"), Some("org.gnome.Geary"));
        assert_eq!(destination("notes"), Some("org.gnome.Notes"));
    }

    #[test]
    fn rejects_noncanonical_and_unmapped_inputs_before_discovery() {
        for input in [
            "Calculator",
            "calculator.app",
            "chrome",
            "edge",
            "firefox",
            "org.gnome.Epiphany",
            "browser.desktop",
            "finder",
            " files ",
            "documents/",
            "downloads; echo",
            "file:///tmp",
            "org.gnome.Nautilus",
            "/org/gnome/Nautilus",
            "/bin/sh",
            "files; echo",
            "word",
        ] {
            assert_eq!(destination(input), None);
            assert!(folder(input).is_none());
            assert!(!available(input));
            assert!(activate(input).is_err());
        }
    }

    #[test]
    fn delivers_only_reviewed_browser_and_folder_requests() {
        // Only the child uses the private bus. Never change the session bus
        // address in the process running the other tests.
        const CHILD: &str = "MAGE_TEST_PRIVATE_LAUNCH_BUS";
        if std::env::var_os(CHILD).is_none() {
            let home = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("mage-launch-{}", uuid::Uuid::new_v4()));
            fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
            let status = crate::procs::command("dbus-run-session")
                .arg("--")
                .arg(std::env::current_exe().unwrap())
                .arg("--exact")
                .arg(format!(
                    "{}::delivers_only_reviewed_browser_and_folder_requests",
                    module_path!().split_once("::").unwrap().1
                ))
                .env(CHILD, &home)
                .env("HOME", &home)
                .env("XDG_CONFIG_HOME", &home)
                .status()
                .unwrap();
            fs::remove_dir_all(home).unwrap();
            assert_eq!(status.code(), Some(42));
            return;
        }

        struct App(mpsc::Sender<usize>);
        #[zbus::interface(name = "org.freedesktop.Application")]
        impl App {
            fn activate(&self, data: HashMap<String, zbus::zvariant::OwnedValue>) {
                self.0.send(data.len()).unwrap();
            }
        }

        let (web, calls) = mpsc::channel();
        let (other, wrong_calls) = mpsc::channel();
        let server = Builder::session()
            .unwrap()
            .name("org.gnome.Epiphany")
            .unwrap()
            .serve_at("/org/gnome/Epiphany", App(web))
            .unwrap()
            .build()
            .unwrap();
        let firefox = Builder::session()
            .unwrap()
            .name("org.mozilla.firefox")
            .unwrap()
            .serve_at("/org/mozilla/firefox", App(other))
            .unwrap()
            .build()
            .unwrap();
        assert!(available("browser"));
        assert!(calls.try_recv().is_err());
        activate("browser").unwrap();
        assert_eq!(calls.try_recv().unwrap(), 0);
        assert!(calls.try_recv().is_err());
        assert!(!available("firefox"));
        assert!(activate("firefox").is_err());
        assert!(wrong_calls.try_recv().is_err());
        drop((server, firefox));
        let home = PathBuf::from(std::env::var_os(CHILD).unwrap());
        assert_eq!(dirs::home_dir().as_ref(), Some(&home));
        assert_eq!(dirs::config_dir().as_ref(), Some(&home));
        check_folders(&home);
        // A misspelled test filter would also exit successfully.
        std::process::exit(42);
    }

    fn check_folders(home: &Path) {
        struct Manager(mpsc::Sender<(Vec<String>, String)>);
        #[zbus::interface(name = "org.freedesktop.FileManager1")]
        impl Manager {
            fn show_folders(&self, uris: Vec<String>, startup_id: String) {
                self.0.send((uris, startup_id)).unwrap();
            }
        }

        let (tx, calls) = mpsc::channel();
        let _server = Builder::session()
            .unwrap()
            .name(FILE_MANAGER)
            .unwrap()
            .serve_at("/org/freedesktop/FileManager1", Manager(tx))
            .unwrap()
            .build()
            .unwrap();
        let config = home.join("user-dirs.dirs");
        File::create_new(&config).unwrap();
        let set = |value: &str| {
            fs::write(&config, format!("XDG_DOWNLOAD_DIR=\"{value}\"\n")).unwrap();
        };
        let path = home.join("Locales/Docs #1");
        fs::create_dir_all(&path).unwrap();
        symlink(home.join("Locales"), home.join("link")).unwrap();
        fs::create_dir(home.join(".hidden")).unwrap();
        for value in [
            "/tmp",
            "$HOME/",
            "$HOME/missing",
            "$HOME/user-dirs.dirs",
            "$HOME/link",
            "$HOME/link/Docs #1",
            "$HOME/.hidden",
            "$HOME/Locales/../Locales",
        ] {
            set(value);
            assert!(folder("downloads").unwrap().is_err(), "{value}");
        }
        set("$HOME/Locales/Docs #1");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(!available("downloads"));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let review = || folder("downloads").unwrap().unwrap();
        let old = review();
        set("$HOME/Locales");
        assert!(old.show().is_err());
        set("$HOME/Locales/Docs #1");
        let old = review();
        fs::rename(&path, home.join("old")).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(old.show().is_err());
        for (id, key) in [
            ("downloads", "DOWNLOAD"),
            ("pictures", "PICTURES"),
            ("documents", "DOCUMENTS"),
            ("desktop", "DESKTOP"),
            ("videos", "VIDEOS"),
        ] {
            fs::write(
                &config,
                format!("XDG_{key}_DIR=\"$HOME/Locales/Docs #1\"\n"),
            )
            .unwrap();
            assert!(available(id));
            let pending = folder(id).unwrap().unwrap();
            let uri = format!(
                "{}/Locales/Docs%20%231",
                reqwest::Url::from_file_path(home).unwrap()
            );
            assert!(pending.description().contains(&uri));
            assert!(calls.try_recv().is_err());
            pending.show().unwrap();
            assert_eq!(calls.try_recv().unwrap(), (vec![uri], String::new()));
            assert!(calls.try_recv().is_err());
        }
    }
}
