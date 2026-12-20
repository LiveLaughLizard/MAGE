//! Review on the controlling console, never a pipe or a redirected standard handle.
use std::fs::File;
use std::io::{IsTerminal, Write};
use std::os::windows::io::AsRawHandle;
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::HANDLE,
    System::Console::{GetNumberOfConsoleInputEvents, INPUT_RECORD, KEY_EVENT, ReadConsoleInputW},
};

pub(super) fn input() -> Option<File> {
    let file = File::open("CONIN$").ok()?;
    file.is_terminal().then_some(file)
}

pub(super) fn approve(file: File, card: &str, challenge: &str) -> bool {
    let Ok(mut out) = File::options().write(true).open("CONOUT$") else {
        return false;
    };
    if !out.is_terminal()
        || writeln!(
            out,
            "{card}Type '{challenge}' then Enter within 30s (no echo), or Enter to decline."
        )
        .and_then(|_| out.flush())
        .is_err()
    {
        return false;
    }
    let handle = HANDLE(file.as_raw_handle());
    let start = Instant::now();
    let mut answer = Vec::new();
    while start.elapsed() < Duration::from_secs(30) && super::super::check().is_ok() {
        let mut count = 0;
        // SAFETY: The console file owns this handle throughout the read.
        if unsafe { GetNumberOfConsoleInputEvents(handle, &mut count) }.is_err() {
            return false;
        }
        if count == 0 {
            std::thread::sleep(Duration::from_millis(25));
            continue;
        }
        let mut record = [INPUT_RECORD::default()];
        // SAFETY: At most one initialized record is returned. Check its tag before reading the union.
        if unsafe { ReadConsoleInputW(handle, &mut record, &mut count) }.is_err() || count != 1 {
            return false;
        }
        if u32::from(record[0].EventType) != KEY_EVENT {
            continue;
        }
        let key = unsafe { record[0].Event.KeyEvent };
        if !key.bKeyDown.as_bool() {
            continue;
        }
        // SAFETY: ReadConsoleInputW supplies UTF-16 in key events.
        match unsafe { key.uChar.UnicodeChar } {
            0 => continue,
            13 => {
                return answer == challenge.as_bytes() && start.elapsed() < Duration::from_secs(30);
            }
            c @ 32..=126 if answer.len() < challenge.len() && key.wRepeatCount == 1 => {
                answer.push(c as u8)
            }
            _ => return false,
        }
    }
    false
}
