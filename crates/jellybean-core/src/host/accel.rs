//! Accelerator detection (`qemu-system-* -accel help`) and the "native" decision.

use std::path::Path;

use serde::{Deserialize, Serialize};
use specta::Type;

use super::run::run_capture;
use crate::{Arch, Result};

/// A QEMU accelerator Jellybean knows about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum Accel {
    /// Apple Hypervisor.framework (macOS).
    Hvf,
    /// Linux KVM.
    Kvm,
    /// Windows Hypervisor Platform.
    Whpx,
    /// QEMU's portable emulator (always slow, always works).
    Tcg,
}

impl Accel {
    /// The name QEMU uses on the command line.
    pub fn qemu_name(self) -> &'static str {
        match self {
            Accel::Hvf => "hvf",
            Accel::Kvm => "kvm",
            Accel::Whpx => "whpx",
            Accel::Tcg => "tcg",
        }
    }

    fn from_qemu_name(name: &str) -> Option<Accel> {
        match name {
            "hvf" => Some(Accel::Hvf),
            "kvm" => Some(Accel::Kvm),
            "whpx" => Some(Accel::Whpx),
            "tcg" => Some(Accel::Tcg),
            _ => None,
        }
    }

    /// True for hardware virtualisation (everything but TCG).
    pub fn is_hypervisor(self) -> bool {
        !matches!(self, Accel::Tcg)
    }
}

/// Parses `-accel help` output. Handles the one-per-line form
/// (`Accelerators supported in QEMU binary:\ntcg\nhvf`) and the older
/// comma list (`Possible accelerators: kvm, xen, tcg`). Unknown names are ignored.
pub fn parse_accel_help(output: &str) -> Vec<Accel> {
    let mut found = Vec::new();
    for line in output.lines() {
        let list = match line.split_once(':') {
            Some((_, rest)) => rest,
            None => line,
        };
        for word in list.split([',', ' ', '\t']) {
            if let Some(a) = Accel::from_qemu_name(word.trim()) {
                if !found.contains(&a) {
                    found.push(a);
                }
            }
        }
    }
    found
}

/// Runs `<binary> -accel help` and returns the accelerators QEMU was built with,
/// dropping hypervisors the host cannot actually use (e.g. `kvm` without `/dev/kvm`).
pub fn detect_accelerators(binary: &Path) -> Result<Vec<Accel>> {
    let out = run_capture(binary, &["-accel", "help"])?;
    Ok(parse_accel_help(&out)
        .into_iter()
        .filter(|a| host_can_use(*a))
        .collect())
}

fn host_can_use(accel: Accel) -> bool {
    match accel {
        Accel::Kvm => kvm_status() == KvmStatus::Ready,
        _ => true,
    }
}

/// The KVM device.
pub const KVM_DEVICE: &str = "/dev/kvm";

/// Whether this user can run guests on KVM (Linux), and if not, why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum KvmStatus {
    /// `/dev/kvm` opens for reading and writing.
    Ready,
    /// `/dev/kvm` exists but this user may not open it (not in the `kvm` group).
    NoPermission,
    /// No `/dev/kvm`, although the CPU has virtualisation: the module is not loaded.
    NotLoaded,
    /// No `/dev/kvm` and the CPU shows no virtualisation (`vmx`/`svm`): it has none, or it
    /// is turned off in the firmware settings.
    NoCpuSupport,
    /// `/dev/kvm` exists but could not be opened for another reason.
    Unusable,
}

impl KvmStatus {
    /// One or two sentences for the user: what is wrong and how to fix it. `None` when ready.
    pub fn note(self) -> Option<&'static str> {
        Some(match self {
            KvmStatus::Ready => return None,
            KvmStatus::NoPermission => {
                "KVM is installed, but you may not use it. Add yourself to the kvm group \
                 (sudo usermod -aG kvm $USER), then log out and back in."
            }
            KvmStatus::NotLoaded => {
                "KVM is not loaded (/dev/kvm is missing). Load it with \
                 sudo modprobe kvm_intel (or kvm_amd on AMD)."
            }
            KvmStatus::NoCpuSupport => {
                "This CPU shows no virtualisation support (vmx/svm). Turn on Intel VT-x or \
                 AMD-V in the computer's firmware settings."
            }
            KvmStatus::Unusable => "KVM (/dev/kvm) could not be opened.",
        })
    }
}

/// [`KvmStatus`] of this host: [`KVM_DEVICE`] and `/proc/cpuinfo`.
pub fn kvm_status() -> KvmStatus {
    let cpuinfo = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    kvm_status_at(Path::new(KVM_DEVICE), &cpuinfo)
}

/// [`KvmStatus`] for the device `dev`, with `cpuinfo` (the text of `/proc/cpuinfo`) to tell
/// a missing module from a CPU without virtualisation.
pub fn kvm_status_at(dev: &Path, cpuinfo: &str) -> KvmStatus {
    use std::io::ErrorKind;
    match std::fs::OpenOptions::new().read(true).write(true).open(dev) {
        Ok(_) => KvmStatus::Ready,
        Err(e) if e.kind() == ErrorKind::PermissionDenied => KvmStatus::NoPermission,
        Err(e) if e.kind() == ErrorKind::NotFound => match cpu_has_virtualization(cpuinfo) {
            Some(false) => KvmStatus::NoCpuSupport,
            _ => KvmStatus::NotLoaded,
        },
        Err(_) => KvmStatus::Unusable,
    }
}

/// `Some(true)` when an x86 `flags` line of `/proc/cpuinfo` has `vmx` (Intel) or `svm`
/// (AMD); `None` when there is no `flags` line (e.g. ARM, which lists `Features`).
fn cpu_has_virtualization(cpuinfo: &str) -> Option<bool> {
    let mut flags = cpuinfo
        .lines()
        .filter_map(|l| l.split_once(':'))
        .filter(|(k, _)| k.trim() == "flags")
        .peekable();
    flags.peek()?;
    Some(flags.any(|(_, v)| v.split_whitespace().any(|f| f == "vmx" || f == "svm")))
}

/// A guest runs "natively" when it has the host's architecture and a hypervisor is available.
pub fn is_native(guest: Arch, host: Option<Arch>, accels: &[Accel]) -> bool {
    host == Some(guest) && accels.iter().any(|a| a.is_hypervisor())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_one_per_line_output() {
        let out = "Accelerators supported in QEMU binary:\ntcg\nhvf\n";
        assert_eq!(parse_accel_help(out), vec![Accel::Tcg, Accel::Hvf]);
    }

    #[test]
    fn parses_linux_and_windows_outputs() {
        let linux = "Accelerators supported in QEMU binary:\ntcg\nkvm\nxen\n";
        assert_eq!(parse_accel_help(linux), vec![Accel::Tcg, Accel::Kvm]);
        let win = "Accelerators supported in QEMU binary:\ntcg\nwhpx\n";
        assert_eq!(parse_accel_help(win), vec![Accel::Tcg, Accel::Whpx]);
    }

    #[test]
    fn parses_old_comma_list() {
        let out = "Possible accelerators: kvm, xen, hax, tcg\n";
        assert_eq!(parse_accel_help(out), vec![Accel::Kvm, Accel::Tcg]);
    }

    #[test]
    fn empty_output_has_no_accelerators() {
        assert!(parse_accel_help("").is_empty());
    }

    #[test]
    fn native_needs_same_arch_and_a_hypervisor() {
        use Arch::*;
        let cases = [
            (Aarch64, Some(Aarch64), vec![Accel::Tcg, Accel::Hvf], true),
            (X86_64, Some(Aarch64), vec![Accel::Tcg, Accel::Hvf], false),
            (Aarch64, Some(Aarch64), vec![Accel::Tcg], false),
            (X86_64, Some(X86_64), vec![Accel::Kvm, Accel::Tcg], true),
            (X86_64, Some(X86_64), vec![Accel::Whpx], true),
            (X86_64, None, vec![Accel::Kvm], false),
        ];
        for (guest, host, accels, want) in cases {
            assert_eq!(
                is_native(guest, host, &accels),
                want,
                "{guest:?} on {host:?} {accels:?}"
            );
        }
    }

    #[test]
    fn kvm_missing_device_needs_the_cpu_flags_to_explain() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("kvm");
        let intel = "processor\t: 0\nflags\t\t: fpu vme vmx sse2\n";
        let no_virt = "processor\t: 0\nflags\t\t: fpu vme sse2\n";
        let arm = "processor\t: 0\nFeatures\t: fp asimd\n";
        assert_eq!(kvm_status_at(&gone, intel), KvmStatus::NotLoaded);
        assert_eq!(kvm_status_at(&gone, "flags : svm"), KvmStatus::NotLoaded);
        assert_eq!(kvm_status_at(&gone, no_virt), KvmStatus::NoCpuSupport);
        assert_eq!(kvm_status_at(&gone, arm), KvmStatus::NotLoaded);
        assert_eq!(kvm_status_at(&gone, ""), KvmStatus::NotLoaded);
    }

    #[cfg(unix)]
    #[test]
    fn kvm_device_must_open_read_write() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let dev = dir.path().join("kvm");
        std::fs::write(&dev, b"").unwrap();
        assert_eq!(kvm_status_at(&dev, ""), KvmStatus::Ready);
        assert_eq!(KvmStatus::Ready.note(), None);
        // Readable but not writable, like root:kvm 0660 for a user outside the group.
        std::fs::set_permissions(&dev, std::fs::Permissions::from_mode(0o444)).unwrap();
        // Root opens anything; the check only means something for other users.
        if std::fs::OpenOptions::new().write(true).open(&dev).is_err() {
            assert_eq!(kvm_status_at(&dev, ""), KvmStatus::NoPermission);
            assert!(KvmStatus::NoPermission
                .note()
                .unwrap()
                .contains("usermod -aG kvm"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn detects_by_running_the_binary() {
        let dir = tempfile::tempdir().unwrap();
        let bin = crate::host::binaries::tests::fake_exe(
            dir.path(),
            "qemu-system-aarch64",
            "printf 'Accelerators supported in QEMU binary:\\ntcg\\nhvf\\n'",
        );
        assert_eq!(
            detect_accelerators(&bin).unwrap(),
            vec![Accel::Tcg, Accel::Hvf]
        );
    }
}
