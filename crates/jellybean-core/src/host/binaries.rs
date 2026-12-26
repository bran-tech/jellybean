//! Finding the QEMU executables on the host.
//!
//! Search order (first hit wins, per binary): user override → bundled dir → `PATH` →
//! the OS's well-known locations ([`default_fallbacks`]): `/opt/homebrew/bin` and
//! `/usr/local/bin` on macOS, `/usr/bin` and `/usr/local/bin` on Linux.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::Serialize;
use specta::Type;

use crate::Arch;

/// `qemu-img`, used for disk images.
pub const QEMU_IMG: &str = "qemu-img";

/// Where to look for QEMU.
#[derive(Debug, Clone, Default)]
pub struct SearchPaths {
    /// Directory chosen by the user (Preferences, M8); searched first.
    pub user_override: Option<PathBuf>,
    /// QEMU bundled inside the app (decided in M9); searched second.
    pub bundled: Option<PathBuf>,
    /// The `PATH` value to search, in order.
    pub path_env: Option<OsString>,
    /// Well-known install locations searched last.
    pub fallbacks: Vec<PathBuf>,
    /// System-wide QEMU firmware descriptor directories, searched after the QEMU
    /// installation's own (see [`firmware_for`](super::firmware::firmware_for)).
    pub firmware_descriptor_dirs: Vec<PathBuf>,
}

impl SearchPaths {
    /// Default search paths: the process `PATH` plus [`default_fallbacks`].
    pub fn from_env(user_override: Option<PathBuf>, bundled: Option<PathBuf>) -> Self {
        SearchPaths {
            user_override,
            bundled,
            path_env: std::env::var_os("PATH"),
            fallbacks: default_fallbacks(),
            firmware_descriptor_dirs: super::firmware::DESCRIPTOR_DIRS
                .iter()
                .map(PathBuf::from)
                .collect(),
        }
    }

    /// All directories to search, in priority order, without duplicates.
    pub fn dirs(&self) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = Vec::new();
        let mut push = |d: PathBuf| {
            if !d.as_os_str().is_empty() && !dirs.contains(&d) {
                dirs.push(d);
            }
        };
        if let Some(d) = &self.user_override {
            push(d.clone());
        }
        if let Some(d) = &self.bundled {
            push(d.clone());
        }
        if let Some(p) = &self.path_env {
            for d in std::env::split_paths(p) {
                push(d);
            }
        }
        for d in &self.fallbacks {
            push(d.clone());
        }
        dirs
    }

    /// Finds `name` in the search directories.
    pub fn find(&self, name: &str) -> Option<PathBuf> {
        self.dirs()
            .into_iter()
            .map(|d| d.join(exe_name(name)))
            .find(|p| is_executable(p))
    }
}

/// Well-known install locations searched after `PATH` (an app started from the desktop
/// may get a short `PATH`): Homebrew's on macOS, the distribution's on Linux.
pub fn default_fallbacks() -> Vec<PathBuf> {
    let dirs: &[&str] = if cfg!(target_os = "macos") {
        &["/opt/homebrew/bin", "/usr/local/bin"]
    } else {
        &["/usr/bin", "/usr/local/bin"]
    };
    dirs.iter().map(PathBuf::from).collect()
}

/// `qemu-bridge-helper`: the setuid helper that attaches a VM's tap device to a host bridge
/// (Linux). Distributions keep it outside `PATH`.
pub const BRIDGE_HELPER: &str = "qemu-bridge-helper";

/// Where distributions install [`BRIDGE_HELPER`]: Debian/Ubuntu and Arch
/// (`/usr/lib/qemu`), Fedora (`/usr/libexec`), source builds (`/usr/local/libexec`).
pub const BRIDGE_HELPER_DIRS: [&str; 4] = [
    "/usr/lib/qemu",
    "/usr/libexec",
    "/usr/libexec/qemu",
    "/usr/local/libexec",
];

/// Finds [`BRIDGE_HELPER`] in `dirs` (first hit wins).
pub fn find_bridge_helper<P: AsRef<Path>>(dirs: &[P]) -> Option<PathBuf> {
    dirs.iter()
        .map(|d| d.as_ref().join(BRIDGE_HELPER))
        .find(|p| is_executable(p))
}

/// Paths of the QEMU executables that were found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Type)]
pub struct QemuBinaries {
    pub x86_64: Option<PathBuf>,
    pub aarch64: Option<PathBuf>,
    pub img: Option<PathBuf>,
}

impl QemuBinaries {
    /// Looks up all QEMU binaries.
    pub fn find(paths: &SearchPaths) -> Self {
        QemuBinaries {
            x86_64: paths.find(Arch::X86_64.qemu_system_binary()),
            aarch64: paths.find(Arch::Aarch64.qemu_system_binary()),
            img: paths.find(QEMU_IMG),
        }
    }

    /// The system emulator for a guest architecture.
    pub fn system(&self, arch: Arch) -> Option<&Path> {
        match arch {
            Arch::X86_64 => self.x86_64.as_deref(),
            Arch::Aarch64 => self.aarch64.as_deref(),
        }
    }

    /// True when at least one system emulator exists.
    pub fn any_system(&self) -> bool {
        self.x86_64.is_some() || self.aarch64.is_some()
    }
}

fn exe_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;

    /// Creates an executable file `dir/name` with the given shell script body.
    pub(crate) fn fake_exe(dir: &Path, name: &str, script: &str) -> PathBuf {
        let p = dir.join(name);
        fs::write(&p, format!("#!/bin/sh\n{script}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    }

    fn only(dirs: &[&Path]) -> SearchPaths {
        SearchPaths {
            path_env: Some(std::env::join_paths(dirs).unwrap()),
            ..Default::default()
        }
    }

    #[test]
    fn finds_binaries_in_path() {
        let dir = tempfile::tempdir().unwrap();
        let a = fake_exe(dir.path(), "qemu-system-aarch64", "true");
        let img = fake_exe(dir.path(), "qemu-img", "true");
        let found = QemuBinaries::find(&only(&[dir.path()]));
        assert_eq!(found.aarch64, Some(a));
        assert_eq!(found.img, Some(img));
        assert_eq!(found.x86_64, None);
        assert!(found.any_system());
    }

    #[test]
    fn nothing_found_in_empty_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let found = QemuBinaries::find(&only(&[dir.path()]));
        assert_eq!(found, QemuBinaries::default());
        assert!(!found.any_system());
    }

    #[test]
    fn ignores_non_executable_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("qemu-img"), "not a program").unwrap();
        assert_eq!(only(&[dir.path()]).find("qemu-img"), None);
    }

    #[test]
    fn priority_is_override_bundled_path_fallback() {
        let [user, bundled, path, fallback] = std::array::from_fn(|_| tempfile::tempdir().unwrap());
        for d in [&user, &bundled, &path, &fallback] {
            fake_exe(d.path(), "qemu-img", "true");
        }
        let mut sp = SearchPaths {
            user_override: Some(user.path().into()),
            bundled: Some(bundled.path().into()),
            path_env: Some(path.path().as_os_str().to_owned()),
            fallbacks: vec![fallback.path().into()],
            ..Default::default()
        };
        assert_eq!(sp.find("qemu-img").unwrap().parent(), Some(user.path()));
        sp.user_override = None;
        assert_eq!(sp.find("qemu-img").unwrap().parent(), Some(bundled.path()));
        sp.bundled = None;
        assert_eq!(sp.find("qemu-img").unwrap().parent(), Some(path.path()));
        sp.path_env = None;
        assert_eq!(sp.find("qemu-img").unwrap().parent(), Some(fallback.path()));
    }

    #[test]
    fn default_fallbacks_fit_the_os() {
        let dirs = SearchPaths::from_env(None, None).dirs();
        assert!(dirs.contains(&PathBuf::from("/usr/local/bin")));
        let homebrew = PathBuf::from("/opt/homebrew/bin");
        if cfg!(target_os = "macos") {
            assert!(dirs.contains(&homebrew));
        } else {
            assert_eq!(
                default_fallbacks(),
                [PathBuf::from("/usr/bin"), "/usr/local/bin".into()]
            );
        }
    }

    #[test]
    fn bridge_helper_first_hit_wins() {
        let [a, b] = std::array::from_fn(|_| tempfile::tempdir().unwrap());
        assert_eq!(find_bridge_helper(&[a.path(), b.path()]), None);
        let in_b = fake_exe(b.path(), BRIDGE_HELPER, "true");
        assert_eq!(find_bridge_helper(&[a.path(), b.path()]), Some(in_b));
        let in_a = fake_exe(a.path(), BRIDGE_HELPER, "true");
        assert_eq!(find_bridge_helper(&[a.path(), b.path()]), Some(in_a));
    }
}
