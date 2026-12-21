// On Windows mage attaches to the launching terminal instead of opening a console.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    mage_core::run_desktop();
}
