//! Checks a [`VmConfig`] against itself and the host.

use std::collections::HashSet;

use serde::Serialize;
use specta::Type;

use super::{
    DriveInterface, DriveKind, Firmware, NetworkMode, VmConfig, KEYBOARD_LAYOUTS, MAX_NETWORKS,
};
use crate::host::HostInfo;
use crate::Arch;

/// Smallest memory size accepted, in MiB.
pub const MIN_MEMORY_MIB: u32 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// The VM cannot be saved or started like this.
    Error,
    /// Allowed, but probably not what the user wants.
    Warning,
}

/// One problem found by [`VmConfig::validate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct Issue {
    pub severity: Severity,
    /// Dotted path of the setting, e.g. `system.cores` or `drives`.
    pub field: String,
    pub message: String,
}

impl Issue {
    fn error(field: &str, message: String) -> Issue {
        Issue {
            severity: Severity::Error,
            field: field.to_string(),
            message,
        }
    }
    fn warning(field: &str, message: String) -> Issue {
        Issue {
            severity: Severity::Warning,
            field: field.to_string(),
            message,
        }
    }
}

impl VmConfig {
    /// Every problem with this configuration on `host`. Empty means fine.
    pub fn validate(&self, host: &HostInfo) -> Vec<Issue> {
        validate_with(self, host.resources.cpu_count, host.resources.memory_mib)
    }
}

/// [`VmConfig::validate`] with the host numbers passed in.
pub fn validate_with(vm: &VmConfig, host_cpus: u32, host_memory_mib: u32) -> Vec<Issue> {
    let mut issues = Vec::new();
    let sys = &vm.system;

    if vm.name.trim().is_empty() {
        issues.push(Issue::error("name", "The name must not be empty.".into()));
    }
    if sys.cores == 0 {
        issues.push(Issue::error(
            "system.cores",
            "At least 1 CPU core is needed.".into(),
        ));
    } else if sys.cores > host_cpus {
        issues.push(Issue::error(
            "system.cores",
            format!(
                "{} cores is more than this host has ({host_cpus}).",
                sys.cores
            ),
        ));
    }

    let max_memory = max_memory_mib(host_memory_mib);
    if sys.memory_mib < MIN_MEMORY_MIB {
        issues.push(Issue::error(
            "system.memory_mib",
            format!("At least {MIN_MEMORY_MIB} MiB of memory is needed."),
        ));
    } else if sys.memory_mib > max_memory {
        issues.push(Issue::error(
            "system.memory_mib",
            format!(
                "{} MiB is more than 80 % of the host's memory (max {max_memory} MiB).",
                sys.memory_mib
            ),
        ));
    }

    if sys.firmware == Firmware::Bios && vm.arch != Arch::X86_64 {
        issues.push(Issue::error(
            "system.firmware",
            "BIOS firmware is only available for x86_64 VMs; use UEFI.".into(),
        ));
    }

    if sys.secure_boot && sys.firmware != Firmware::Uefi {
        issues.push(Issue::error(
            "system.secure_boot",
            "Secure Boot needs UEFI firmware.".into(),
        ));
    }

    // An empty machine type means q35 on x86.
    let pc = vm.arch == Arch::X86_64 && vm.system.machine.trim().starts_with("pc");
    if !pc && vm.drives.iter().any(|d| d.interface == DriveInterface::Ide) {
        issues.push(Issue::error(
            "drives",
            "IDE drives need the x86 \"pc\" machine type.".into(),
        ));
    }

    let mut seen = HashSet::new();
    for d in &vm.drives {
        if d.id.trim().is_empty() {
            issues.push(Issue::error("drives", "A drive has an empty id.".into()));
        } else if !seen.insert(d.id.as_str()) {
            issues.push(Issue::error(
                "drives",
                format!("Drive id \"{}\" is used twice.", d.id),
            ));
        }
    }

    networks(vm, &mut issues);

    let layout = vm.display.keyboard_layout.as_str();
    if !KEYBOARD_LAYOUTS.iter().any(|(name, _)| *name == layout) {
        issues.push(Issue::error(
            "display.keyboard_layout",
            format!("\"{layout}\" is not a keyboard layout QEMU knows."),
        ));
    }

    // A disk or a CD-ROM with media inserted.
    let bootable = vm
        .drives
        .iter()
        .any(|d| matches!(d.kind, DriveKind::Disk | DriveKind::Cdrom) && d.path.is_some());
    if !bootable {
        issues.push(Issue::warning(
            "drives",
            "There is nothing to boot from: add a disk or insert an ISO.".into(),
        ));
    }

    issues
}

/// The network cards: how many, their MACs, bridged interfaces and host ports.
fn networks(vm: &VmConfig, issues: &mut Vec<Issue>) {
    if vm.networks.len() > MAX_NETWORKS {
        issues.push(Issue::error(
            "networks",
            format!("A VM can have at most {MAX_NETWORKS} network cards."),
        ));
    }
    let mut macs = HashSet::new();
    let mut ports = HashSet::new();
    for (i, net) in vm.networks.iter().enumerate() {
        let n = i + 1;
        if !valid_mac(&net.mac) {
            issues.push(Issue::error(
                &format!("networks.{i}.mac"),
                format!(
                    "Card {n}: \"{}\" is not a MAC address like 52:54:00:12:34:56.",
                    net.mac
                ),
            ));
        } else if !macs.insert(net.mac.to_ascii_lowercase()) {
            issues.push(Issue::error(
                &format!("networks.{i}.mac"),
                format!("Card {n} has the same MAC address as another card."),
            ));
        }
        if net.mode == NetworkMode::VmnetBridged {
            let field = format!("networks.{i}.bridge_interface");
            match net.bridge_interface.as_deref() {
                Some(iface) if crate::host::vmnet::valid_interface(iface) => {}
                Some(iface) => issues.push(Issue::error(
                    &field,
                    format!("Card {n}: \"{iface}\" is not a network interface name (like en0)."),
                )),
                None => issues.push(Issue::error(
                    &field,
                    format!("Card {n}: choose the Mac interface to bridge to (like en0)."),
                )),
            }
        }
        if net.mode == NetworkMode::VmnetShared {
            if let Some(name) = net.shared_network.as_deref() {
                if !crate::host::vmnet_service::valid_shared_name(name) {
                    issues.push(Issue::error(
                        &format!("networks.{i}.shared_network"),
                        format!("Card {n}: \"{name}\" is not a shared network name."),
                    ));
                }
            }
        }
        if net.mode == NetworkMode::User {
            for f in &net.port_forwards {
                if !ports.insert((f.protocol, f.host_port)) {
                    issues.push(Issue::error(
                        &format!("networks.{i}.port_forwards"),
                        format!(
                            "Host port {} is forwarded twice. Give each forward its own port.",
                            f.host_port
                        ),
                    ));
                }
            }
        }
    }
}

/// `xx:xx:xx:xx:xx:xx` in hex, and a unicast address (the lowest bit of the first byte is 0).
pub fn valid_mac(mac: &str) -> bool {
    let parts: Vec<&str> = mac.split(':').collect();
    parts.len() == 6
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
        && u8::from_str_radix(parts[0], 16).is_ok_and(|b| b & 1 == 0)
}

/// The most memory a VM may get: 80 % of the host's.
pub fn max_memory_mib(host_memory_mib: u32) -> u32 {
    (u64::from(host_memory_mib) * 4 / 5) as u32
}

/// True when no issue is an error.
pub fn is_valid(issues: &[Issue]) -> bool {
    issues.iter().all(|i| i.severity != Severity::Error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Drive, DriveInterface, OsKind};
    use crate::host::SearchPaths;

    const CPUS: u32 = 8;
    const MEM: u32 = 16384;

    fn vm(arch: Arch) -> VmConfig {
        let mut vm = VmConfig::new("Test", arch, OsKind::Linux);
        vm.drives
            .push(Drive::new_disk("disk0", DriveInterface::Virtio));
        vm
    }

    fn fields(issues: &[Issue]) -> Vec<(&str, Severity)> {
        issues
            .iter()
            .map(|i| (i.field.as_str(), i.severity))
            .collect()
    }

    #[test]
    fn a_default_vm_with_a_disk_is_valid() {
        for arch in Arch::ALL {
            let issues = validate_with(&vm(arch), CPUS, MEM);
            assert!(issues.is_empty(), "{issues:?}");
        }
    }

    #[test]
    fn keyboard_layout_must_be_a_qemu_keymap() {
        let mut v = vm(Arch::Aarch64);
        v.display.keyboard_layout = "de".into();
        assert!(validate_with(&v, CPUS, MEM).is_empty());
        v.display.keyboard_layout = "../../etc/passwd".into();
        assert_eq!(
            fields(&validate_with(&v, CPUS, MEM)),
            [("display.keyboard_layout", Severity::Error)]
        );
    }

    #[test]
    fn empty_name_is_an_error() {
        let mut v = vm(Arch::Aarch64);
        v.name = "  ".into();
        assert_eq!(
            fields(&validate_with(&v, CPUS, MEM)),
            [("name", Severity::Error)]
        );
    }

    #[test]
    fn cores_must_be_between_one_and_host() {
        let mut v = vm(Arch::Aarch64);
        v.system.cores = CPUS;
        assert!(validate_with(&v, CPUS, MEM).is_empty());
        v.system.cores = CPUS + 1;
        assert_eq!(
            fields(&validate_with(&v, CPUS, MEM)),
            [("system.cores", Severity::Error)]
        );
        v.system.cores = 0;
        assert_eq!(
            fields(&validate_with(&v, CPUS, MEM)),
            [("system.cores", Severity::Error)]
        );
    }

    #[test]
    fn memory_is_capped_at_80_percent_of_host() {
        assert_eq!(max_memory_mib(MEM), 13107);
        let mut v = vm(Arch::X86_64);
        v.system.memory_mib = 13107;
        assert!(validate_with(&v, CPUS, MEM).is_empty());
        v.system.memory_mib = 13108;
        assert_eq!(
            fields(&validate_with(&v, CPUS, MEM)),
            [("system.memory_mib", Severity::Error)]
        );
        v.system.memory_mib = 32;
        assert_eq!(
            fields(&validate_with(&v, CPUS, MEM)),
            [("system.memory_mib", Severity::Error)]
        );
    }

    #[test]
    fn bios_only_on_x86() {
        let mut x86 = vm(Arch::X86_64);
        x86.system.firmware = Firmware::Bios;
        assert!(validate_with(&x86, CPUS, MEM).is_empty());
        let mut arm = vm(Arch::Aarch64);
        arm.system.firmware = Firmware::Bios;
        assert_eq!(
            fields(&validate_with(&arm, CPUS, MEM)),
            [("system.firmware", Severity::Error)]
        );
    }

    #[test]
    fn drive_ids_must_be_unique_and_non_empty() {
        let mut v = vm(Arch::Aarch64);
        v.drives
            .push(Drive::new_disk("disk0", DriveInterface::Nvme));
        v.drives.push(Drive::new_cdrom("", DriveInterface::Usb));
        let issues = validate_with(&v, CPUS, MEM);
        assert_eq!(
            fields(&issues),
            [("drives", Severity::Error), ("drives", Severity::Error)]
        );
        assert!(issues[0].message.contains("disk0"));
        assert!(issues[1].message.contains("empty"));
        assert!(!is_valid(&issues));
    }

    #[test]
    fn ide_needs_the_pc_machine() {
        let mut v = vm(Arch::X86_64);
        v.drives[0].interface = DriveInterface::Ide;
        let issues = validate_with(&v, CPUS, MEM);
        assert_eq!(fields(&issues), [("drives", Severity::Error)]);
        assert!(issues[0].message.contains("\"pc\""));
        v.system.machine = "pc-i440fx-9.2".into();
        assert!(validate_with(&v, CPUS, MEM).is_empty());
    }

    #[test]
    fn no_boot_device_is_a_warning() {
        let mut v = vm(Arch::Aarch64);
        v.drives = vec![Drive::new_cdrom("cd0", DriveInterface::Usb)];
        let issues = validate_with(&v, CPUS, MEM);
        assert_eq!(fields(&issues), [("drives", Severity::Warning)]);
        assert!(is_valid(&issues));
        v.drives[0].path = Some("/tmp/x.iso".into());
        assert!(validate_with(&v, CPUS, MEM).is_empty());
    }

    #[test]
    fn bridged_needs_an_interface() {
        let mut v = vm(Arch::Aarch64);
        v.drives = vec![Drive::new_disk("disk0", DriveInterface::Nvme)];
        v.drives[0].path = Some("disks/disk0.qcow2".into());
        v.networks[0].mode = NetworkMode::VmnetBridged;
        let issues = validate_with(&v, CPUS, MEM);
        assert_eq!(
            fields(&issues),
            [("networks.0.bridge_interface", Severity::Error)]
        );
        v.networks[0].bridge_interface = Some("en0 ; x".into());
        assert!(!is_valid(&validate_with(&v, CPUS, MEM)));
        v.networks[0].bridge_interface = Some("en0".into());
        assert!(validate_with(&v, CPUS, MEM).is_empty());
        // Shared mode needs none.
        v.networks[0].mode = NetworkMode::VmnetShared;
        v.networks[0].bridge_interface = None;
        assert!(validate_with(&v, CPUS, MEM).is_empty());
    }

    #[test]
    fn network_cards() {
        use crate::config::{NetworkConfig, PortForward, Protocol};
        let mut v = vm(Arch::Aarch64);
        v.drives[0].path = Some("disks/disk0.qcow2".into());
        // No card at all is fine.
        v.networks.clear();
        assert!(validate_with(&v, CPUS, MEM).is_empty());
        let fwd = |host_port| PortForward {
            protocol: Protocol::Tcp,
            host_port,
            guest_port: 22,
        };
        let a = NetworkConfig {
            mac: "52:54:00:00:00:01".into(),
            port_forwards: vec![fwd(2222)],
            ..NetworkConfig::default()
        };
        let mut b = a.clone();
        b.mac = "52:54:00:00:00:01".into();
        v.networks = vec![a, b];
        assert_eq!(
            fields(&validate_with(&v, CPUS, MEM)),
            [
                ("networks.1.mac", Severity::Error),
                ("networks.1.port_forwards", Severity::Error)
            ]
        );
        v.networks[1].mac = "52:54:00:00:00:02".into();
        v.networks[1].port_forwards = vec![fwd(2223)];
        assert!(validate_with(&v, CPUS, MEM).is_empty());
        // Forwards of a vmnet card don't count (they're not used).
        v.networks[1].mode = NetworkMode::VmnetShared;
        v.networks[1].port_forwards = vec![fwd(2222)];
        assert!(validate_with(&v, CPUS, MEM).is_empty());
        // Bad and multicast MACs.
        v.networks[1].mac = "52:54:00:00:00".into();
        assert_eq!(
            fields(&validate_with(&v, CPUS, MEM)),
            [("networks.1.mac", Severity::Error)]
        );
        v.networks[1].mac = "01:00:5e:00:00:01".into();
        assert!(!is_valid(&validate_with(&v, CPUS, MEM)));
        // Too many cards.
        v.networks = (0..=MAX_NETWORKS)
            .map(|i| NetworkConfig {
                mac: format!("52:54:00:00:00:{i:02x}"),
                ..NetworkConfig::default()
            })
            .collect();
        assert_eq!(
            fields(&validate_with(&v, CPUS, MEM)),
            [("networks", Severity::Error)]
        );
    }

    #[test]
    fn validate_uses_host_resources() {
        let search = SearchPaths {
            user_override: None,
            bundled: None,
            path_env: None,
            fallbacks: vec![],
            firmware_descriptor_dirs: vec![],
        };
        let dir = tempfile::tempdir().unwrap();
        let mut host = HostInfo::detect(&search, dir.path());
        host.resources.cpu_count = 1;
        host.resources.memory_mib = 4096;
        let v = vm(Arch::Aarch64); // 2 cores, 2048 MiB
        assert_eq!(
            fields(&v.validate(&host)),
            [("system.cores", Severity::Error)]
        );
    }
}
