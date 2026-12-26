//! Everything the app knows about the host, gathered in one [`HostInfo`].

use std::path::{Path, PathBuf};

use serde::Serialize;
use specta::Type;

use super::accel::{detect_accelerators, is_native, kvm_status, Accel, KvmStatus};
use super::binaries::{QemuBinaries, SearchPaths};
use super::firmware::{firmware_for, FirmwareInfo};
use super::os::LinuxFamily;
use super::resources::{host_resources, HostResources};
use super::version::{detect_version, QemuVersion, MIN_QEMU_VERSION};
use super::vmnet::{self, VmnetInfo};
use crate::Arch;

/// What one guest architecture can use on this host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct GuestSupport {
    pub arch: Arch,
    /// The `qemu-system-*` binary, if found.
    pub binary: Option<PathBuf>,
    pub version: Option<QemuVersion>,
    /// Accelerators this binary offers and the host can use.
    pub accelerators: Vec<Accel>,
    /// True when the guest can run on the hypervisor (fast); false means TCG emulation.
    pub native: bool,
    /// Why detection failed for this binary, if it did.
    pub error: Option<String>,
}

/// The host as Jellybean sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct HostInfo {
    /// `None` when the host CPU is neither x86_64 nor AArch64.
    pub host_arch: Option<Arch>,
    /// `macos`, `linux`, `windows`, …
    pub os: String,
    /// The OS in words, e.g. "Ubuntu 26.04.1 LTS (Linux 7.0.0-56-generic)".
    pub os_description: String,
    /// The CPU's name, when the OS reports it.
    pub cpu_model: Option<String>,
    /// Which install commands fit this Linux distribution; `None` elsewhere or when unknown.
    pub linux_family: Option<LinuxFamily>,
    /// Running as a Flatpak: QEMU, firmware and swtpm are part of the app.
    pub flatpak: bool,
    /// At least one `qemu-system-*` binary was found.
    pub qemu_found: bool,
    pub binaries: QemuBinaries,
    /// The QEMU version (of the host-arch emulator when there is one).
    pub version: Option<QemuVersion>,
    pub min_version: QemuVersion,
    /// The version is known and at least [`MIN_QEMU_VERSION`].
    pub version_supported: bool,
    /// One entry per guest architecture, ARM first.
    pub guests: Vec<GuestSupport>,
    pub firmware: FirmwareInfo,
    pub resources: HostResources,
    /// Non-fatal problems to show the user.
    pub warnings: Vec<String>,
    /// Shell command that installs or upgrades QEMU, when that is needed.
    pub install_hint: Option<String>,
    /// socket_vmnet's sockets, for the experimental vmnet network modes.
    pub vmnet: VmnetInfo,
    /// The `swtpm` binary (software TPM for Windows 11 guests), if found.
    pub swtpm: Option<PathBuf>,
    /// Whether KVM can be used, on Linux; `None` elsewhere.
    pub kvm: Option<KvmStatus>,
}

impl HostInfo {
    /// Why the host's own hypervisor is unavailable, when Jellybean can tell (KVM).
    pub fn hypervisor_note(&self) -> Option<&'static str> {
        self.kvm.and_then(KvmStatus::note)
    }

    /// Runs every detection step. Never fails: problems end up in `warnings`,
    /// `GuestSupport::error` and `install_hint`.
    pub fn detect(search: &SearchPaths, library_dir: &Path) -> HostInfo {
        let host_arch = Arch::host();
        let os = std::env::consts::OS.to_string();
        let binaries = QemuBinaries::find(search);
        let guests: Vec<GuestSupport> = Arch::ALL
            .iter()
            .map(|&arch| guest_support(arch, host_arch, binaries.system(arch)))
            .collect();

        // Prefer the version of the emulator matching the host, else any.
        let version = guests
            .iter()
            .filter(|g| Some(g.arch) == host_arch)
            .chain(guests.iter())
            .find_map(|g| g.version);
        let version_supported = version.is_some_and(QemuVersion::is_supported);

        let firmware = firmware_for(&binaries, &search.firmware_descriptor_dirs);
        let kvm = cfg!(target_os = "linux").then(kvm_status);
        let qemu_found = binaries.any_system();

        let mut warnings = Vec::new();
        if !qemu_found {
            warnings.push("QEMU was not found.".to_string());
        } else {
            for g in &guests {
                if g.binary.is_none() {
                    warnings.push(format!(
                        "{} not found: {} guests cannot run.",
                        g.arch.qemu_system_binary(),
                        arch_label(g.arch)
                    ));
                }
                if let Some(e) = &g.error {
                    warnings.push(e.clone());
                }
            }
            if let Some(v) = version.filter(|v| !v.is_supported()) {
                warnings.push(format!(
                    "QEMU {v} is too old; Jellybean needs {MIN_QEMU_VERSION} or later."
                ));
            }
            if binaries.img.is_none() {
                warnings.push("qemu-img not found: disks cannot be created.".to_string());
            }
            if let Some(note) = kvm.and_then(KvmStatus::note) {
                warnings.push(note.to_string());
            }
            let missing = firmware.missing();
            if !missing.is_empty() {
                warnings.push(format!(
                    "UEFI firmware not found: {}. UEFI guests of that architecture will not boot.",
                    missing.join(", ")
                ));
            }
        }

        let flatpak = super::os::in_flatpak();
        // Inside a Flatpak the sandbox's os-release is the runtime's, and nothing gets installed.
        let linux_family = (!flatpak).then(super::os::linux_family).flatten();
        let install_hint = if flatpak {
            None
        } else if !qemu_found {
            install_command(&os, linux_family, false)
        } else if !version_supported {
            install_command(&os, linux_family, true)
        } else {
            None
        };

        HostInfo {
            host_arch,
            os,
            os_description: super::os::os_description(),
            cpu_model: super::os::cpu_model(),
            linux_family,
            flatpak,
            qemu_found,
            binaries,
            version,
            min_version: MIN_QEMU_VERSION,
            version_supported,
            guests,
            firmware,
            resources: host_resources(library_dir),
            warnings,
            install_hint,
            vmnet: vmnet::detect(),
            swtpm: search.find("swtpm"),
            kvm,
        }
    }
}

fn guest_support(arch: Arch, host: Option<Arch>, binary: Option<&Path>) -> GuestSupport {
    let mut g = GuestSupport {
        arch,
        binary: binary.map(Path::to_path_buf),
        version: None,
        accelerators: Vec::new(),
        native: false,
        error: None,
    };
    let Some(bin) = binary else { return g };
    match detect_version(bin) {
        Ok(v) => g.version = Some(v),
        Err(e) => g.error = Some(e.to_string()),
    }
    match detect_accelerators(bin) {
        Ok(a) => g.accelerators = a,
        Err(e) => g.error = Some(e.to_string()),
    }
    g.native = is_native(arch, host, &g.accelerators);
    g
}

fn arch_label(arch: Arch) -> &'static str {
    match arch {
        Arch::Aarch64 => "ARM",
        Arch::X86_64 => "x86",
    }
}

/// The command that installs (or upgrades) QEMU on this OS; on Linux, for its distribution
/// `family` (none for an unknown one).
pub fn install_command(os: &str, family: Option<LinuxFamily>, upgrade: bool) -> Option<String> {
    let cmd = match (os, upgrade, family) {
        ("macos", false, _) => "brew install qemu",
        ("macos", true, _) => "brew upgrade qemu",
        ("linux", _, Some(LinuxFamily::Debian)) => {
            "sudo apt install qemu-system-x86 qemu-system-arm qemu-utils"
        }
        ("linux", _, Some(LinuxFamily::Fedora)) => {
            "sudo dnf install qemu-system-x86 qemu-system-aarch64 qemu-img"
        }
        ("linux", _, Some(LinuxFamily::Arch)) => {
            "sudo pacman -S qemu-system-x86 qemu-system-aarch64 qemu-img"
        }
        ("windows", _, _) => "winget install SoftwareFreedomConservancy.QEMU",
        _ => return None,
    };
    Some(cmd.to_string())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::host::binaries::tests::fake_exe;
    use crate::host::FirmwareRole;
    use std::fs;

    fn search_only(dir: &Path) -> SearchPaths {
        SearchPaths {
            path_env: Some(dir.as_os_str().to_owned()),
            ..Default::default()
        }
    }

    /// A fake QEMU install: `<prefix>/bin/{qemu-system-*,qemu-img}` + `<prefix>/share/qemu/*.fd`.
    fn fake_qemu(prefix: &Path, version: &str, accels: &str, firmware: &[&str]) -> PathBuf {
        let bin = prefix.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let script = format!(
            "case \"$1\" in --version) echo 'QEMU emulator version {version}';; \
             -accel) printf 'Accelerators supported in QEMU binary:\\n{accels}\\n';; esac"
        );
        fake_exe(&bin, "qemu-system-aarch64", &script);
        fake_exe(&bin, "qemu-system-x86_64", &script);
        fake_exe(
            &bin,
            "qemu-img",
            &format!("echo 'qemu-img version {version}'"),
        );
        let share = prefix.join("share/qemu");
        fs::create_dir_all(&share).unwrap();
        for f in firmware {
            fs::write(share.join(f), b"fw").unwrap();
        }
        bin
    }

    #[test]
    fn complete_install_is_detected() {
        let prefix = tempfile::tempdir().unwrap();
        let all_fw = [
            "edk2-aarch64-code.fd",
            "edk2-arm-vars.fd",
            "edk2-x86_64-code.fd",
            "edk2-i386-vars.fd",
        ];
        let bin = fake_qemu(prefix.path(), "9.2.0", "tcg\\nhvf", &all_fw);
        let info = HostInfo::detect(&search_only(&bin), prefix.path());

        assert!(info.qemu_found);
        assert!(info.version_supported);
        assert_eq!(info.version.unwrap().to_string(), "9.2.0");
        assert_eq!(info.install_hint, None);
        // The only warning a complete install may get is about this machine's KVM.
        let kvm_note = info.hypervisor_note();
        assert!(
            info.warnings.iter().all(|w| Some(w.as_str()) == kvm_note),
            "{:?}",
            info.warnings
        );
        assert_eq!(info.kvm.is_some(), cfg!(target_os = "linux"));
        assert!(info
            .firmware
            .get(Arch::X86_64, FirmwareRole::Code)
            .is_some());
        for g in &info.guests {
            assert_eq!(g.accelerators, vec![Accel::Tcg, Accel::Hvf]);
            // Only the host's own architecture can be native.
            assert_eq!(g.native, Some(g.arch) == info.host_arch);
        }
    }

    #[test]
    fn install_commands_per_os_and_distribution() {
        let cmd = |os, family, up| install_command(os, family, up);
        assert_eq!(
            cmd("macos", None, true).as_deref(),
            Some("brew upgrade qemu")
        );
        let apt = cmd("linux", Some(LinuxFamily::Debian), false).unwrap();
        assert!(apt.starts_with("sudo apt install ") && apt.contains("qemu-system-arm"));
        assert!(cmd("linux", Some(LinuxFamily::Fedora), true)
            .unwrap()
            .starts_with("sudo dnf"));
        assert!(cmd("linux", Some(LinuxFamily::Arch), false)
            .unwrap()
            .starts_with("sudo pacman"));
        assert_eq!(cmd("linux", None, false), None);
    }

    #[test]
    fn missing_qemu_gives_an_install_hint() {
        let empty = tempfile::tempdir().unwrap();
        let info = HostInfo::detect(&search_only(empty.path()), empty.path());
        assert!(!info.qemu_found);
        assert_eq!(info.version, None);
        assert!(info.guests.iter().all(|g| g.binary.is_none() && !g.native));
        assert_eq!(info.warnings, vec!["QEMU was not found.".to_string()]);
        if info.os == "macos" {
            assert_eq!(info.install_hint.as_deref(), Some("brew install qemu"));
        }
    }

    #[test]
    fn old_qemu_and_missing_firmware_are_warnings() {
        let prefix = tempfile::tempdir().unwrap();
        let bin = fake_qemu(prefix.path(), "7.2.0", "tcg", &["edk2-aarch64-code.fd"]);
        let info = HostInfo::detect(&search_only(&bin), prefix.path());
        assert!(info.qemu_found);
        assert!(!info.version_supported);
        assert!(info.warnings.iter().any(|w| w.contains("too old")));
        assert!(info
            .warnings
            .iter()
            .any(|w| w.contains("edk2-i386-vars.fd")));
        assert!(info.guests.iter().all(|g| !g.native));
        if info.os == "macos" {
            assert_eq!(info.install_hint.as_deref(), Some("brew upgrade qemu"));
        }
    }
}
