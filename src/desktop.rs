//! Desktop integration on Linux. Wayland compositors (KDE, GNOME) find a window's icon
//! through the desktop entry named after its app id (`mage.desktop`), not through
//! anything the window sets. A binary run straight from a download or a build has no
//! such entry, so the window would show a generic icon. At startup mage installs its
//! icon and, if no other `mage.desktop` exists, its own entry under `~/.local/share`.
//! Turn it off with `desktop_integration = false`.

use std::path::{Path, PathBuf};

const ICON_512: &[u8] = include_bytes!("../assets/icon-512.png");
const ICON_64: &[u8] = include_bytes!("../assets/icon-64.png");
/// Marks an entry mage wrote, so it's kept up to date (and others are left alone).
const MARKER: &str = "X-MAGE-Generated=true";

/// Installs the icon and desktop entry if they're missing or out of date. Never fails
/// the launch: problems are only logged.
pub fn integrate() {
    if !cfg!(target_os = "linux") {
        return;
    }
    let Some(data) = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))
    else {
        return;
    };
    let exe = std::env::current_exe().ok();
    if let Err(error) = install(&data, exe.as_deref(), &system_entry_exists()) {
        tracing::warn!("desktop integration: {error:#}");
    }
}

fn install(data: &Path, exe: Option<&Path>, system_entry: &dyn Fn() -> bool) -> anyhow::Result<()> {
    let icons = data.join("icons/hicolor");
    let icon = icons.join("64x64/apps/mage.png");
    let large = write_if_changed(&icons.join("512x512/apps/mage.png"), ICON_512)?;
    let small = write_if_changed(&icon, ICON_64)?;
    // Also when the icon is newer than the theme folder: an earlier version installed
    // it without saying so.
    let modified = |path: &Path| std::fs::metadata(path).and_then(|m| m.modified()).ok();
    if large || small || modified(&icons) < modified(&icon) {
        announce_icons(&icons);
    }

    let entry = data.join("applications/mage.desktop");
    let ours = std::fs::read_to_string(&entry).map(|t| t.contains(MARKER));
    match ours {
        // Someone else's entry (a package, or the user's own): leave it.
        Ok(false) => return Ok(()),
        Err(_) if system_entry() => return Ok(()),
        _ => {}
    }
    let Some(exe) = exe.and_then(launchable) else {
        return Ok(());
    };
    write_if_changed(&entry, desktop_entry(&exe).as_bytes())?;
    Ok(())
}

/// Tells running desktops that the icon theme at `theme` has a new icon. GTK (and so
/// Cinnamon, GNOME, MATE and Xfce) only looks at a theme again when the time on the
/// theme's own folder changes, and a file written two folders down doesn't change it:
/// until then the taskbar and the menu show a blank where the icon belongs. The same
/// time also tells GTK that an `icon-theme.cache` there is out of date. It does no harm
/// if it fails.
fn announce_icons(theme: &Path) {
    let touched =
        std::fs::File::open(theme).and_then(|dir| dir.set_modified(std::time::SystemTime::now()));
    if let Err(error) = touched {
        tracing::debug!("desktop integration: icon theme folder not touched: {error}");
    }
}

/// What a desktop entry should run for the binary at `exe`, or `None` when it shouldn't
/// have one.
///
/// A cargo build in a `target/` folder doesn't: it's a work in progress, and on NixOS
/// it only finds the libraries a window needs (Wayland, Vulkan) inside the dev shell,
/// so launched from the desktop it would fail before showing anything. A Nix package
/// runs as `.mage-wrapped` from a wrapper that adds those libraries; the entry runs
/// the wrapper.
fn launchable(exe: &Path) -> Option<PathBuf> {
    if crate::update::in_cargo_build(exe) {
        return None;
    }
    let name = exe.file_name()?.to_string_lossy();
    if let Some(wrapped) = name
        .strip_prefix('.')
        .and_then(|n| n.strip_suffix("-wrapped"))
    {
        let wrapper = exe.with_file_name(wrapped);
        if wrapper.is_file() {
            return Some(wrapper);
        }
    }
    Some(exe.to_owned())
}

fn desktop_entry(exe: &Path) -> String {
    // Exec quoting per the desktop entry spec: quote the path, escape what needs it.
    let path = exe
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('`', "\\`")
        .replace('$', "\\$");
    format!(
        "[Desktop Entry]\nType=Application\nName=MAGE\nGenericName=Coding agent\n\
         Comment=Magic is just advanced engineering.\nExec=\"{path}\"\nIcon=mage\nTerminal=false\n\
         Categories=Development;IDE;\nStartupWMClass=mage\n{MARKER}\n"
    )
}

/// A `mage.desktop` installed system-wide or by a package manager.
fn system_entry_exists() -> impl Fn() -> bool {
    || {
        let dirs =
            std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
        let mut candidates: Vec<PathBuf> = dirs.split(':').map(PathBuf::from).collect();
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join(".nix-profile/share"));
        }
        candidates
            .iter()
            .any(|d| d.join("applications/mage.desktop").is_file())
    }
}

/// Writes the file unless it already holds `bytes`. Returns whether it wrote.
fn write_if_changed(path: &Path, bytes: &[u8]) -> anyhow::Result<bool> {
    if std::fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let staged = path.with_extension("mage-tmp");
    std::fs::write(&staged, bytes)?;
    std::fs::rename(&staged, path)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installs_icon_and_entry_and_respects_others() {
        let root = std::env::temp_dir().join(format!("mage-desktop-{}", uuid::Uuid::new_v4()));
        let data = root.join("a");
        let data = data.as_path();
        let exe = Path::new("/opt/my apps/mage");
        install(data, Some(exe), &|| false).unwrap();
        assert_eq!(
            std::fs::read(data.join("icons/hicolor/512x512/apps/mage.png")).unwrap(),
            ICON_512
        );
        let entry = std::fs::read_to_string(data.join("applications/mage.desktop")).unwrap();
        assert!(entry.contains("Exec=\"/opt/my apps/mage\""));
        assert!(entry.contains("Icon=mage"));

        // Ours is updated when the binary moves.
        install(data, Some(Path::new("/usr/bin/mage")), &|| false).unwrap();
        let entry = std::fs::read_to_string(data.join("applications/mage.desktop")).unwrap();
        assert!(entry.contains("Exec=\"/usr/bin/mage\""));

        // Someone else's entry is left alone.
        std::fs::write(
            data.join("applications/mage.desktop"),
            "[Desktop Entry]\nExec=mine\n",
        )
        .unwrap();
        install(data, Some(exe), &|| false).unwrap();
        let entry = std::fs::read_to_string(data.join("applications/mage.desktop")).unwrap();
        assert_eq!(entry, "[Desktop Entry]\nExec=mine\n");

        // A packaged entry elsewhere: no entry of our own, but the icon is still there.
        let other = root.join("b");
        install(&other, Some(exe), &|| true).unwrap();
        assert!(!other.join("applications/mage.desktop").exists());
        assert!(other.join("icons/hicolor/64x64/apps/mage.png").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_new_icon_touches_the_theme_folder_so_desktops_notice() {
        let root = std::env::temp_dir().join(format!("mage-desktop-{}", uuid::Uuid::new_v4()));
        let theme = root.join("icons/hicolor");
        // The theme is already there, last changed long ago, as when another app's icon
        // was installed before the desktop started.
        std::fs::create_dir_all(theme.join("64x64/apps")).unwrap();
        let long_ago =
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        let set = |time| {
            let dir = std::fs::File::open(&theme).unwrap();
            dir.set_modified(time).unwrap();
        };
        let modified = || std::fs::metadata(&theme).unwrap().modified().unwrap();
        set(long_ago);
        std::fs::create_dir_all(theme.join("512x512/apps")).unwrap();
        set(long_ago);
        assert_eq!(modified(), long_ago);

        install(&root, None, &|| false).unwrap();
        assert!(modified() > long_ago);

        // Nothing new to install: the folder is left alone.
        let announced = modified();
        install(&root, None, &|| false).unwrap();
        assert_eq!(modified(), announced);

        // An icon an earlier version installed without touching the folder is announced.
        set(long_ago);
        install(&root, None, &|| false).unwrap();
        assert!(modified() > long_ago);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn builds_in_a_cargo_target_folder_leave_the_entry_alone() {
        let root = std::env::temp_dir().join(format!("mage-desktop-{}", uuid::Uuid::new_v4()));
        let data = root.join("data");
        // A checkout with a debug build in it.
        let checkout = root.join("mage");
        std::fs::create_dir_all(checkout.join("target/debug")).unwrap();
        std::fs::write(checkout.join("Cargo.toml"), "[package]\n").unwrap();
        let debug = checkout.join("target/debug/mage");
        assert_eq!(launchable(&debug), None);
        assert_eq!(launchable(&checkout.join("target/release/mage")), None);

        // An installed binary writes the entry; a dev build run later doesn't take it.
        let installed = Path::new("/opt/mage/bin/mage");
        install(&data, Some(installed), &|| false).unwrap();
        install(&data, Some(&debug), &|| false).unwrap();
        let entry = std::fs::read_to_string(data.join("applications/mage.desktop")).unwrap();
        assert!(entry.contains("Exec=\"/opt/mage/bin/mage\""), "{entry}");
        // The icon is still installed by a dev build.
        let fresh = root.join("fresh");
        install(&fresh, Some(&debug), &|| false).unwrap();
        assert!(fresh.join("icons/hicolor/64x64/apps/mage.png").exists());
        assert!(!fresh.join("applications/mage.desktop").exists());

        // A folder named target that isn't a cargo build's is fine.
        assert_eq!(
            launchable(Path::new("/srv/target/bin/mage")),
            Some(PathBuf::from("/srv/target/bin/mage"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_nix_wrapped_binary_is_launched_through_its_wrapper() {
        let root = std::env::temp_dir().join(format!("mage-desktop-{}", uuid::Uuid::new_v4()));
        let bin = root.join("store-mage/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("mage"), "#!/bin/sh\n").unwrap();
        std::fs::write(bin.join(".mage-wrapped"), "").unwrap();
        assert_eq!(
            launchable(&bin.join(".mage-wrapped")),
            Some(bin.join("mage"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
