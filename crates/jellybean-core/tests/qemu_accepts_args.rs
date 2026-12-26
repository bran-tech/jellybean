//! Starts the real QEMU, paused, with the command line of every preset and checks that it
//! accepts every option and device (plus a second network card on a vmnet socket). Skipped when QEMU or its firmware is not installed.

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use jellybean_core::config::{preset, DriveKind};
use jellybean_core::host::{HostInfo, SearchPaths};
use jellybean_core::library::{HostLimits, NewDiskSpec, Tools};
use jellybean_core::qemu::{build_args, pick_accel, LaunchContext};
use jellybean_core::{Arch, Library, OsKind, QemuImg};

#[test]
fn qemu_accepts_every_preset() {
    let tmp = tempfile::tempdir().unwrap();
    let host = HostInfo::detect(&SearchPaths::from_env(None, None), tmp.path());
    let (Some(img), true) = (
        host.binaries.img.clone(),
        host.firmware.missing().is_empty(),
    ) else {
        eprintln!("skipped: qemu-img or edk2 firmware not found");
        return;
    };
    let lib = Library::open(tmp.path().join("VMs")).unwrap();
    let tools = Tools {
        qemu_img: Some(QemuImg::new(img)),
        firmware: host.firmware.clone(),
    };
    let limits = HostLimits {
        cpus: 64,
        memory_mib: 1 << 20,
    };
    // A stand-in for socket_vmnet: QEMU only needs to connect.
    let vmnet = tmp.path().join("vmnet.sock");
    let _listener = std::os::unix::net::UnixListener::bind(&vmnet).unwrap();
    let host_nets = [
        None,
        Some(jellybean_core::host::vmnet::HostNet::Socket(vmnet.clone())),
    ];
    let iso = tmp.path().join("empty.iso");
    std::fs::write(&iso, vec![0u8; 1 << 20]).unwrap();

    for arch in Arch::ALL {
        let guest = host.guests.iter().find(|g| g.arch == arch).unwrap();
        let Some(binary) = guest.binary.clone() else {
            eprintln!("skipped {arch:?}: no qemu-system binary");
            continue;
        };
        for os in [OsKind::Linux, OsKind::Windows, OsKind::Other] {
            let mut config = preset(arch, os);
            jellybean_core::config::fit_to_firmware(&mut config, &host.firmware);
            config.name = format!("{arch:?} {os:?}");
            let entry = lib
                .create_vm(&config, Some(NewDiskSpec { size_gib: 1 }), &tools, limits)
                .unwrap();
            let mut vm = entry.config.unwrap();
            for d in vm.drives.iter_mut().filter(|d| d.kind == DriveKind::Cdrom) {
                d.path = Some(iso.clone());
            }
            // A writable and a read-only shared folder (virtio-9p).
            for (tag, read_only) in [("share", false), ("ro", true)] {
                let dir = tmp.path().join(tag);
                std::fs::create_dir_all(&dir).unwrap();
                vm.shared_dirs.push(jellybean_core::config::SharedDir {
                    host_path: dir,
                    tag: tag.into(),
                    read_only,
                });
            }
            // A second network card, on vmnet (shared).
            vm.networks.push(jellybean_core::config::NetworkConfig {
                mode: jellybean_core::config::NetworkMode::VmnetShared,
                nic_model: vm.networks[0].nic_model.clone(),
                ..Default::default()
            });
            // A TPM needs its swtpm running before QEMU connects to it.
            if vm.system.tpm {
                match &host.swtpm {
                    Some(bin) => jellybean_core::runner::tpm::start(&entry.path, bin).unwrap(),
                    None => vm.system.tpm = false,
                }
            }
            let accel = pick_accel(
                arch,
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
                // Real ports, so QEMU also checks the screen devices and `-vnc`.
                console: Some(jellybean_core::runner::ports::allocate(&[]).unwrap()),
                host_nets: &host_nets,
            };
            let mut args = build_args(&vm, &ctx).unwrap();
            // Paused, with a second monitor on stdin to quit right away.
            args.extend(["-S", "-qmp", "stdio"].map(String::from));
            let mut child = Command::new(&binary)
                .args(&args)
                .current_dir(&entry.path)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(b"{\"execute\":\"qmp_capabilities\"}\n{\"execute\":\"quit\"}\n")
                .unwrap();
            let start = Instant::now();
            let status = loop {
                if let Some(s) = child.try_wait().unwrap() {
                    break s;
                }
                if start.elapsed() > Duration::from_secs(30) {
                    child.kill().unwrap();
                    panic!("{arch:?} {os:?}: QEMU did not quit");
                }
                std::thread::sleep(Duration::from_millis(50));
            };
            let mut stderr = String::new();
            std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut stderr).unwrap();
            assert!(
                status.success(),
                "{arch:?} {os:?} rejected:\n{stderr}\nargs: {args:?}"
            );
        }
    }
}
