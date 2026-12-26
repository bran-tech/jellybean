//! Well-known locations.

use std::path::PathBuf;

/// The default VM library: `~/Library/Application Support/Jellybean/VMs` on macOS,
/// `$XDG_DATA_HOME/Jellybean/VMs` (`~/.local/share/…`) on Linux. Created by
/// [`crate::library::Library::open`].
pub fn default_library_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.data_dir().join("Jellybean").join("VMs"))
}

/// The preferences file: `~/Library/Application Support/Jellybean/preferences.toml` on
/// macOS (next to the default library, not in it, so moving the library leaves it in
/// place), `$XDG_CONFIG_HOME/Jellybean/preferences.toml` (`~/.config/…`) on Linux.
pub fn preferences_file() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.config_dir().join("Jellybean").join("preferences.toml"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn library_dir_ends_in_jellybean_vms() {
        let p = super::default_library_dir().expect("home dir");
        assert!(p.ends_with("Jellybean/VMs"), "{}", p.display());
        #[cfg(target_os = "macos")]
        assert!(p.to_string_lossy().contains("Library/Application Support"));
    }

    #[test]
    fn preferences_follow_the_platform() {
        let p = super::preferences_file().expect("home dir");
        assert!(p.ends_with("Jellybean/preferences.toml"), "{}", p.display());
        let dirs = directories::BaseDirs::new().unwrap();
        // macOS: one folder for both (as before); Linux: ~/.config, the VMs in ~/.local/share.
        assert!(p.starts_with(dirs.config_dir()));
        #[cfg(target_os = "macos")]
        assert_eq!(dirs.config_dir(), dirs.data_dir());
        #[cfg(target_os = "linux")]
        {
            assert!(super::default_library_dir()
                .unwrap()
                .starts_with(dirs.data_dir()));
            assert_ne!(dirs.config_dir(), dirs.data_dir());
        }
    }
}
