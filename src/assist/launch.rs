//! Only fixed application identities can receive a reviewed Activate request.

use std::{
    collections::HashMap,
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

// Never infer a bus name from a proposal, a desktop file or an executable.
const TARGETS: &[(&str, &str)] = &[
    ("calculator", "org.gnome.Calculator"),
    ("calendar", "org.gnome.Calendar"),
    ("files", "org.gnome.Nautilus"),
    ("music", "org.gnome.Music"),
    ("settings", "org.gnome.Settings"),
    ("textedit", "org.gnome.TextEditor"),
];

fn destination(app: &str) -> Option<&'static str> {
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

fn resolve(app: &str) -> Result<(Connection, &'static str), String> {
    let name = destination(app).ok_or("Unsupported application.")?;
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
    let connection = rx
        .recv_timeout(Duration::from_secs(1))
        .map_err(|_| "Application discovery timed out.")??;
    Ok((connection, name))
}

pub fn available(app: &str) -> bool {
    resolve(app).is_ok()
}

pub fn activate(app: &str) -> Result<(), String> {
    if super::cancelled() {
        return Err("Stopped.".into());
    }
    let (connection, name) = resolve(app)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assist::action::{FOLDERS, app_id};

    #[test]
    fn targets_are_canonical_catalogue_apps() {
        for &(id, name) in TARGETS {
            assert_eq!(app_id(id), Some(id));
            assert!(!FOLDERS.contains(&id));
            assert_eq!(destination(id), Some(name));
        }
        assert_eq!(destination("calculator"), Some("org.gnome.Calculator"));
    }

    #[test]
    fn rejects_noncanonical_and_unmapped_inputs_before_discovery() {
        for input in [
            "Calculator",
            "calculator.app",
            "finder",
            " files ",
            "documents",
            "org.gnome.Nautilus",
            "/org/gnome/Nautilus",
            "/bin/sh",
            "files; echo",
            "word",
        ] {
            assert_eq!(destination(input), None);
            assert!(!available(input));
            assert!(activate(input).is_err());
        }
    }
}
