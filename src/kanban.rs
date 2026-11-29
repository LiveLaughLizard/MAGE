//! Crack's side of autokan (crates/autokan): where its data lives, and (in the window)
//! the native board views.

/// Autokan's settings: its `AUTOKAN_*` variables, with the data in crack's data
/// directory (`kanban/`) unless `AUTOKAN_DATA_DIR` says otherwise.
pub fn config() -> autokan::Config {
    let mut cfg = autokan::Config::from_env();
    if std::env::var_os("AUTOKAN_DATA_DIR").is_none() {
        cfg.data_dir = crate::config::data_dir().join("kanban");
    }
    cfg
}
