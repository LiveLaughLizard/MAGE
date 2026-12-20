//! Foreground cancellation shortcuts. Never select general keyboard events.
use std::io::{self, Write};

use anyhow::{Context, Result, ensure};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{ConnectionExt, GrabMode, ModMask};
use xkeysym::key;

pub(super) enum Shortcut {
    Stop,
    Pause,
}

pub(super) fn listen(json: bool, shortcut: Shortcut) -> Result<()> {
    ensure!(
        !crate::assist::portal::wayland(),
        "Global shortcuts require native X11."
    );
    let (conn, _) = x11rb::connect(None)?;
    ensure!(
        !conn.query_extension(b"XWAYLAND")?.reply()?.present,
        "Global shortcuts cannot run on XWayland."
    );
    let setup = conn.setup();
    let first = setup.min_keycode;
    let map = conn
        .get_keyboard_mapping(first, setup.max_keycode - first + 1)?
        .reply()?;
    let code = |symbol| {
        map.keysyms
            .chunks_exact(usize::from(map.keysyms_per_keycode))
            .position(|row| row[0] == symbol)
            .map(|i| first + i as u8)
    };
    let (symbol, name) = match shortcut {
        Shortcut::Stop => (key::Escape, "Ctrl+Alt+Escape"),
        Shortcut::Pause => (key::Pause, "Ctrl+Alt+Pause"),
    };
    let trigger = code(symbol).with_context(|| format!("No key for {name} on this keyboard."))?;
    let mods = conn.get_modifier_mapping()?.reply()?;
    let width = mods.keycodes.len() / 8;
    ensure!(width > 0, "Missing X11 modifiers.");
    let modifier = |symbol| {
        let keycode = code(symbol)?;
        let index = mods.keycodes.iter().position(|k| *k == keycode)?;
        Some(ModMask::from(1u16 << (index / width)))
    };
    let ctrl = modifier(key::Control_L).context("Missing Control modifier.")?;
    let alt = modifier(key::Alt_L).context("Missing Alt modifier.")?;
    ensure!(ctrl != alt, "Ambiguous Control and Alt modifiers.");
    let mut masks = vec![ctrl | alt];
    for lock in [key::Caps_Lock, key::Num_Lock, key::Scroll_Lock] {
        if let Some(bit) = modifier(lock) {
            for i in 0..masks.len() {
                let mask = masks[i] | bit;
                if !masks.contains(&mask) {
                    masks.push(mask);
                }
            }
        }
    }
    // Disconnect releases every grab, including partial registration on conflict.
    for screen in &setup.roots {
        for &mask in &masks {
            conn.grab_key(
                false,
                screen.root,
                mask,
                trigger,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
            )?
            .check()
            .with_context(|| format!("Cannot register {name}. Check for a shortcut conflict."))?;
        }
    }
    let report = |kind: &str, message: &str| -> io::Result<()> {
        let mut out = io::stdout().lock();
        if json {
            super::event(&mut out, kind, message)?;
        } else {
            writeln!(out, "{message}")?;
        }
        out.flush()
    };
    report(
        "ready",
        &format!("Listening for {name}. Exit to release the shortcut."),
    )?;
    loop {
        match conn.wait_for_event()? {
            Event::KeyPress(event) if event.detail == trigger && event.response_type & 128 == 0 => {
                let result = match shortcut {
                    Shortcut::Stop => {
                        super::super::stop_remote().map(|()| ("stop", "Cancellation requested."))
                    }
                    Shortcut::Pause => {
                        super::super::set_paused(true).map(|()| ("pause", "Assist paused."))
                    }
                };
                match result {
                    Ok((kind, message)) => report(kind, message)?,
                    Err(reason) => report("inactive", &reason)?,
                }
            }
            Event::MappingNotify(_) => {
                // Switching to an XTEST keyboard can announce an identical map.
                let current = conn
                    .get_keyboard_mapping(first, setup.max_keycode - first + 1)?
                    .reply()?;
                ensure!(
                    current.keysyms == map.keysyms
                        && current.keysyms_per_keycode == map.keysyms_per_keycode
                        && conn.get_modifier_mapping()?.reply()?.keycodes == mods.keycodes,
                    "Keyboard mapping changed. Restart the shortcut listener."
                );
            }
            _ => {}
        }
    }
}
