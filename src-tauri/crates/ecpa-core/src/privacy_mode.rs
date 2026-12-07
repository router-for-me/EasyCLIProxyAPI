// Privacy mode only changes how the GUI renders account identities. It is
// stored outside the webview so losing browser storage cannot silently turn it
// off while the user is sharing their screen.

use crate::app_settings::{read_json_file_opt, write_json_file};
use std::path::Path;

fn read_preference(path: &Path) -> Result<Option<bool>, String> {
    read_json_file_opt(path, "privacy mode preference")
}

fn write_preference(path: &Path, enabled: bool) -> Result<(), String> {
    write_json_file(path, &enabled, false)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_privacy_mode() -> Result<Option<bool>, String> {
    read_preference(&super::core_base_dir()?.join("privacy-mode.json"))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_privacy_mode(enabled: bool) -> Result<(), String> {
    write_preference(&super::core_base_dir()?.join("privacy-mode.json"), enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privacy_mode_survives_restart_and_rejects_invalid_values() {
        let directory = crate::unique_test_temp_path("ezcpa-privacy");
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("privacy-mode.json");
        assert_eq!(read_preference(&path).unwrap(), None);
        for enabled in [true, false] {
            write_preference(&path, enabled).unwrap();
            assert_eq!(read_preference(&path).unwrap(), Some(enabled));
        }
        std::fs::write(&path, b"\"on\"").unwrap();
        assert!(read_preference(&path).is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }
}
