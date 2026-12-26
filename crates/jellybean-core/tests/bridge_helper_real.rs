//! Linux: the real QEMU accepts a Shared and a Bridged card's `-netdev bridge` and runs the
//! bridge helper for each, asking for the right bridge. A stand-in helper records what it was
//! asked and refuses (the real one needs root to make a tap), so QEMU must stop with the
//! helper's failure, not with an option error. Skipped when QEMU or its firmware is missing.

#![cfg(target_os = "linux")]

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use jellybean_core::config::{preset, NetworkConfig, NetworkMode};
use jellybean_core::host::vmnet::HostNet;
use jellybean_core::host::{HostInfo, SearchPaths};
use jellybean_core::library::{HostLimits, Tools};
use jellybean_core::qemu::{build_args, pick_accel, LaunchContext};
use jellybean_core::{Arch, Library, OsKind, QemuImg};

#[test]
fn qemu_runs_the_bridge_helper_per_card() {
    let tmp = tempfile::tempdir().unwrap();
    let host = HostInfo::detect(&SearchPaths::from_env(None, None), tmp.path());
    let guest = host.guests.iter().find(|g| g.arch == Arch::X86_64).unwrap();
    let (Some(img), Some(binary), true) = (
        host.binaries.img.clone(),
        guest.binary.clone(),
        host.firmware.missing().is_empty(),
    ) else {
        eprintln!("skipped: qemu-system-x86_64, qemu-img or edk2 firmware not found");
        return;
    };
    let log = tmp.path().join("helper.log");
    let helper = tmp.path().join("fake-bridge-helper");
    std::fs::write(
        &helper,
        format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\necho 'fake helper: no tap for you' >&2\nexit 1\n",
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();

    let lib = Library::open(tmp.path().join("VMs")).unwrap();
    let tools = Tools {
        qemu_img: Some(QemuImg::new(img)),
        firmware: host.firmware.clone(),
    };
    let mut config = preset(Arch::X86_64, OsKind::Linux);
    config.name = "Bridged".into();
    config.drives.clear();
    config.system.tpm = false;
    config.display.vnc = false;
    config.networks = vec![
        NetworkConfig::default(),
        NetworkConfig {
            mode: NetworkMode::VmnetShared,
            ..Default::default()
        },
        NetworkConfig {
            mode: NetworkMode::VmnetBridged,
            bridge_interface: Some("enp3s0".into()),
            ..Default::default()
        },
    ];
    let limits = HostLimits {
        cpus: 64,
        memory_mib: 1 << 20,
    };
    let entry = lib.create_vm(&config, None, &tools, limits).unwrap();
    let vm = entry.config.unwrap();
    let nets = [
        None,
        Some(HostNet::Bridge {
            bridge: "jb-default".into(),
            helper: helper.clone(),
        }),
        Some(HostNet::Bridge {
            bridge: "jbbr-enp3s0".into(),
            helper: helper.clone(),
        }),
    ];
    let accel = pick_accel(
        Arch::X86_64,
        host.host_arch,
        &guest.accelerators,
        vm.system.accel_pref,
    )
    .unwrap();
    let ctx = LaunchContext {
        bundle_dir: &entry.path,
        accel,
        firmware: &host.firmware,
        extra_args: "",
        console: None,
        host_nets: &nets,
    };
    let mut args = build_args(&vm, &ctx).unwrap();
    args.extend(["-S", "-qmp", "stdio"].map(String::from));
    let mut child = Command::new(&binary)
        .args(&args)
        .current_dir(&entry.path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // In case QEMU got past the helper after all: quit.
    let _ = child
        .stdin
        .take()
        .unwrap()
        .write_all(b"{\"execute\":\"qmp_capabilities\"}\n{\"execute\":\"quit\"}\n");
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "QEMU did not stop"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut stderr = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut stderr).unwrap();
    assert!(!status.success(), "the fake helper can't give QEMU a tap");
    assert!(
        !stderr.contains("Invalid parameter") && !stderr.contains("is not a valid"),
        "QEMU refused the options:\n{stderr}"
    );
    let asked = std::fs::read_to_string(&log).unwrap_or_default();
    // QEMU opens the netdevs in order and stops at the first that fails.
    assert!(
        asked.contains("--br=jb-default") && asked.contains("--fd="),
        "helper was called with: {asked:?}\nQEMU said: {stderr}"
    );
    assert!(stderr.contains("bridge helper"), "{stderr}");
}
