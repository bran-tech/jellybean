//! Runs a real (disk-less, UEFI-only) AArch64 VM through the supervisor: QMP-driven
//! states, pause/resume, and adoption of a QEMU left running by an earlier app session.
//! Skipped when QEMU or its firmware is not installed.

use std::process::Stdio;
use std::time::Duration;

use jellybean_core::config::{preset, NetworkMode};
use jellybean_core::host::{HostInfo, SearchPaths};
use jellybean_core::library::{HostLimits, Tools};
use jellybean_core::qemu::{build_args, pick_accel, LaunchContext, SERIAL_LOG};
use jellybean_core::runner::{
    ports, ConsoleAccess, LaunchSpec, SerialTail, ShutdownOutcome, Supervisor, VmState, THUMB_FILE,
};
use jellybean_core::{Arch, Library, OsKind, QemuImg};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

async fn wait_for(sup: &Supervisor, id: Uuid, want: VmState) {
    for _ in 0..200 {
        if sup.state(id) == want {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("wanted {want:?}, still {:?}", sup.state(id));
}

async fn wait_access(sup: &Supervisor, id: Uuid) -> ConsoleAccess {
    for _ in 0..100 {
        if let Some(a) = sup.console_access(id) {
            return a;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no console password was set");
}

/// The security types QEMU's VNC server offers (RFB 3.8 handshake).
async fn vnc_security_types(port: u16) -> Vec<u8> {
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let mut version = [0u8; 12];
    s.read_exact(&mut version).await.unwrap();
    assert_eq!(&version[..4], b"RFB ");
    s.write_all(b"RFB 003.008\n").await.unwrap();
    let n = s.read_u8().await.unwrap();
    let mut types = vec![0u8; n.into()];
    s.read_exact(&mut types).await.unwrap();
    types
}

#[tokio::test]
async fn start_pause_resume_adopt_quit() {
    let tmp = tempfile::tempdir().unwrap();
    let host = HostInfo::detect(&SearchPaths::from_env(None, None), tmp.path());
    let (Some(img), true) = (
        host.binaries.img.clone(),
        host.firmware.missing().is_empty(),
    ) else {
        eprintln!("skipped: qemu-img or edk2 firmware not found");
        return;
    };
    let Ok(spec) = LaunchSpec::from_host(&host, Arch::Aarch64) else {
        eprintln!("skipped: no qemu-system-aarch64");
        return;
    };
    let lib = Library::open(tmp.path().join("VMs")).unwrap();
    let mut config = preset(Arch::Aarch64, OsKind::Other);
    config.name = "Supervised".into();
    config.drives.clear();
    config.networks.clear();
    config.system.memory_mib = 256;
    config.system.cores = 1;
    let tools = Tools {
        qemu_img: Some(QemuImg::new(img)),
        firmware: host.firmware.clone(),
    };
    let limits = HostLimits {
        cpus: 64,
        memory_mib: 1 << 20,
    };
    let entry = lib.create_vm(&config, None, &tools, limits).unwrap();
    let id = entry.config.as_ref().unwrap().id;
    let bundle = lib.find(id).unwrap();

    // Started by the supervisor: QMP drives the state.
    let sup = Supervisor::new();
    let mut thumbs = sup.subscribe_thumbnails();
    sup.start(&bundle, &spec).unwrap();
    wait_for(&sup, id, VmState::Running).await;
    // The screen is served on loopback and locked with this boot's password.
    let ports = sup.console(id).expect("the preset has VNC on");
    let access = wait_access(&sup, id).await;
    assert_eq!(access.websocket, ports.websocket);
    assert_eq!(access.password.len(), 8);
    assert_eq!(
        vnc_security_types(ports.vnc).await,
        [2],
        "VNC password auth only"
    );
    // A thumbnail of the screen arrives within a few seconds.
    let thumb_id = tokio::time::timeout(Duration::from_secs(10), thumbs.recv())
        .await
        .expect("a thumbnail within 10 s")
        .unwrap();
    assert_eq!(thumb_id, id);
    let thumb = std::fs::read(bundle.dir.join(THUMB_FILE)).unwrap();
    assert!(thumb.starts_with(b"\x89PNG"));
    // A screenshot is a PNG written by QEMU.
    let shot = tmp.path().join("shot.png");
    sup.screenshot(id, &shot).await.unwrap();
    assert!(std::fs::read(&shot).unwrap().starts_with(b"\x89PNG"));
    // The UEFI firmware writes to the serial port, which goes to run/serial.log.
    let mut tail = SerialTail::new(bundle.dir.join(SERIAL_LOG));
    let mut serial = String::new();
    for _ in 0..100 {
        if let Some(c) = tail.read_new().unwrap() {
            serial.push_str(&c.text);
        }
        if !serial.trim().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!serial.trim().is_empty(), "no serial output");
    sup.pause(id).await.unwrap();
    wait_for(&sup, id, VmState::Paused).await;
    sup.reset(id).await.unwrap();
    sup.resume(id).await.unwrap();
    wait_for(&sup, id, VmState::Running).await;
    // Starting it again is refused by the pid-file lock.
    assert!(Supervisor::new().start(&bundle, &spec).is_err());
    // A disk-less guest may or may not act on the power button; either way the
    // VM ends up stopped or back to Running.
    match sup.shutdown(id, Duration::from_secs(3)).await.unwrap() {
        ShutdownOutcome::Stopped => {
            assert_eq!(sup.state(id), VmState::Stopped);
            sup.start(&bundle, &spec).unwrap();
            wait_for(&sup, id, VmState::Running).await;
        }
        ShutdownOutcome::TimedOut => assert_eq!(sup.state(id), VmState::Running),
    }
    // Force stop: QMP quit is enough, no SIGKILL needed.
    sup.kill(id).await.unwrap();
    assert_eq!(sup.state(id), VmState::Stopped);

    // Left running by an earlier session of the app: QEMU runs, nobody holds its QMP
    // socket (QEMU serves one client at a time). A new supervisor adopts it.
    let accel = pick_accel(
        Arch::Aarch64,
        spec.host_arch,
        &spec.accelerators,
        config.system.accel_pref,
    )
    .unwrap();
    // The earlier session recorded the screen's ports in run/console.json.
    let orphan_ports = ports::allocate(&[]).unwrap();
    ports::save(&bundle.dir, &orphan_ports).unwrap();
    let args = build_args(
        &bundle.config,
        &LaunchContext {
            bundle_dir: &bundle.dir,
            accel: accel.clone(),
            firmware: &spec.firmware,
            extra_args: "",
            console: Some(orphan_ports),
            host_nets: &[],
        },
    )
    .unwrap();
    let mut orphan = std::process::Command::new(&spec.binary)
        .args(&args)
        .current_dir(&bundle.dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let again = Supervisor::new();
    let mut adopted = false;
    for _ in 0..100 {
        // QEMU writes its pid file shortly after it starts.
        if again.adopt(&bundle, Some(accel.clone())) {
            adopted = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(adopted, "a live QEMU is adopted");
    wait_for(&again, id, VmState::Running).await;
    assert_eq!(again.pid(id), Some(orphan.id()));
    // Adoption knows the screen again and locks it with a new password.
    assert_eq!(again.console(id), Some(orphan_ports));
    let adopted_access = wait_access(&again, id).await;
    assert_eq!(adopted_access.websocket, orphan_ports.websocket);
    assert_ne!(adopted_access.password, access.password);
    assert!(!again.adopt(&bundle, None), "adopted only once");
    assert!(Supervisor::new().start(&bundle, &spec).is_err());

    again.qmp(id).unwrap().quit().await.unwrap();
    // The app is not its parent: the closed QMP connection is taken as the exit.
    let _ = orphan.wait();
    wait_for(&again, id, VmState::Stopped).await;
    assert!(!again.adopt(&bundle, None), "nothing left to adopt");
}

/// Swaps discs in a real ARM VM's CD drives (a USB one and an empty one, which is SCSI)
/// the way the console's CD/DVD menu does, and follows the tray events. The VM also has
/// a port forward: QEMU listens on it while the VM runs.
#[tokio::test]
async fn swaps_cd_media_and_forwards_a_port_while_running() {
    use jellybean_core::config::{Drive, DriveInterface, PortForward, Protocol};
    use jellybean_core::runner::MediaState;
    let tmp = tempfile::tempdir().unwrap();
    let host = HostInfo::detect(&SearchPaths::from_env(None, None), tmp.path());
    let (Some(img), true) = (
        host.binaries.img.clone(),
        host.firmware.missing().is_empty(),
    ) else {
        eprintln!("skipped: qemu-img or edk2 firmware not found");
        return;
    };
    let Ok(spec) = LaunchSpec::from_host(&host, Arch::Aarch64) else {
        eprintln!("skipped: no qemu-system-aarch64");
        return;
    };
    let one = tmp.path().join("one.iso");
    let two = tmp.path().join("two.iso");
    std::fs::write(&one, vec![0u8; 64 * 1024]).unwrap();
    std::fs::write(&two, vec![0u8; 64 * 1024]).unwrap();

    let lib = Library::open(tmp.path().join("VMs")).unwrap();
    let mut config = preset(Arch::Aarch64, OsKind::Other);
    config.name = "Discs".into();
    let mut usb = Drive::new_cdrom("cd0", DriveInterface::Usb);
    usb.path = Some(one.clone());
    // Empty: becomes a SCSI CD-ROM.
    config.drives = vec![usb, Drive::new_cdrom("cd1", DriveInterface::Usb)];
    let host_port = {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        l.local_addr().unwrap().port()
    };
    config.networks[0].mode = NetworkMode::User;
    config.networks[0].port_forwards = vec![PortForward {
        protocol: Protocol::Tcp,
        host_port,
        guest_port: 22,
    }];
    config.display.vnc = false;
    config.system.memory_mib = 256;
    config.system.cores = 1;
    let tools = Tools {
        qemu_img: Some(QemuImg::new(img)),
        firmware: host.firmware.clone(),
    };
    let limits = HostLimits {
        cpus: 64,
        memory_mib: 1 << 20,
    };
    let entry = lib.create_vm(&config, None, &tools, limits).unwrap();
    let id = entry.config.as_ref().unwrap().id;
    let bundle = lib.find(id).unwrap();

    let sup = Supervisor::new();
    let mut rx = sup.subscribe_media();
    sup.start(&bundle, &spec).unwrap();
    wait_for(&sup, id, VmState::Running).await;
    // Live stats: the QEMU process is sampled.
    let mut sampled = Vec::new();
    let _ = tokio::time::timeout(
        Duration::from_millis(700),
        sup.sample_stats(Duration::from_millis(300), |s| sampled.push(s)),
    )
    .await;
    assert!(sampled.len() >= 2, "{sampled:?}");
    let last = &sampled.last().unwrap()[0];
    assert_eq!(last.id, id);
    assert!(last.rss_bytes > 32 << 20, "{last:?}");
    assert!(last.cpu_percent >= 0.0, "{last:?}");
    // QEMU holds the forwarded port on loopback.
    assert!(std::net::TcpListener::bind(("127.0.0.1", host_port)).is_err());
    let media = |path: Option<&std::path::Path>, d: &str| MediaState {
        drive_id: d.into(),
        path: path.map(Into::into),
        tray_open: false,
    };
    let mut seen = next_media(&mut rx).await;
    seen.sort_by(|a, b| a.drive_id.cmp(&b.drive_id));
    assert_eq!(seen, [media(Some(&one), "cd0"), media(None, "cd1")]);

    sup.insert_media(id, "cd0", &two).await.unwrap();
    sup.insert_media(id, "cd1", &one).await.unwrap();
    sup.eject_media(id, "cd0").await.unwrap();
    // Tray events arrive as QEMU moves the trays; wait for the final picture.
    let want = {
        let mut w = vec![
            MediaState {
                drive_id: "cd0".into(),
                path: None,
                tray_open: true,
            },
            media(Some(&one), "cd1"),
        ];
        w.sort_by(|a, b| a.drive_id.cmp(&b.drive_id));
        w
    };
    for _ in 0..20 {
        let mut m = sup.media(id);
        m.sort_by(|a, b| a.drive_id.cmp(&b.drive_id));
        if m == want {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut m = sup.media(id);
    m.sort_by(|a, b| a.drive_id.cmp(&b.drive_id));
    assert_eq!(m, want);

    sup.kill(id).await.unwrap();
    assert!(sup.media(id).is_empty());
    assert!(std::net::TcpListener::bind(("127.0.0.1", host_port)).is_ok());
}

async fn next_media(
    rx: &mut tokio::sync::broadcast::Receiver<jellybean_core::runner::VmMediaEvent>,
) -> Vec<jellybean_core::runner::MediaState> {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap()
        .media
}

/// Takes, restores and deletes snapshots of a real running UEFI ARM VM, then restores a
/// live snapshot while it is stopped and checks the next start resumes from it.
#[tokio::test]
async fn snapshots_of_a_running_and_a_stopped_vm() {
    use jellybean_core::library::{NewDiskSpec, EFI_VARS_FILE};
    use jellybean_core::snapshot::{
        eligibility, list_offline, restore_offline, take_offline, LOADVM_FILE,
    };
    let tmp = tempfile::tempdir().unwrap();
    let host = HostInfo::detect(&SearchPaths::from_env(None, None), tmp.path());
    let (Some(img_bin), true) = (
        host.binaries.img.clone(),
        host.firmware.missing().is_empty(),
    ) else {
        eprintln!("skipped: qemu-img or edk2 firmware not found");
        return;
    };
    let Ok(spec) = LaunchSpec::from_host(&host, Arch::Aarch64) else {
        eprintln!("skipped: no qemu-system-aarch64");
        return;
    };
    let img = QemuImg::new(img_bin);
    let lib = Library::open(tmp.path().join("VMs")).unwrap();
    let mut config = preset(Arch::Aarch64, OsKind::Other);
    config.name = "Snaps".into();
    config
        .drives
        .retain(|d| d.kind == jellybean_core::config::DriveKind::Disk);
    // A VirtIO disk, which runs in its own iothread: snapshots must work with it.
    config.drives[0].interface = jellybean_core::config::DriveInterface::Virtio;
    config.networks.clear();
    config.display.vnc = false;
    config.system.memory_mib = 256;
    config.system.cores = 1;
    let tools = Tools {
        qemu_img: Some(img.clone()),
        firmware: host.firmware.clone(),
    };
    let limits = HostLimits {
        cpus: 64,
        memory_mib: 1 << 20,
    };
    let entry = lib
        .create_vm(&config, Some(NewDiskSpec { size_gib: 1 }), &tools, limits)
        .unwrap();
    let id = entry.config.as_ref().unwrap().id;
    let bundle = lib.find(id).unwrap();
    let e = eligibility(&bundle.config);
    assert!(e.allowed, "{e:?}");
    let disk = bundle.config.drives[0].resolve(&bundle.dir).unwrap();
    let vars = bundle.dir.join(EFI_VARS_FILE);
    let tags = |p: &std::path::Path| -> Vec<(String, bool)> {
        img.snapshots(p)
            .unwrap()
            .into_iter()
            .map(|s| (s.name, s.vm_state_size > 0))
            .collect()
    };

    let sup = Supervisor::new();
    let first = sup.start(&bundle, &spec).unwrap();
    wait_for(&sup, id, VmState::Running).await;
    if let Err(e) = sup.snapshot_save(&bundle, "live one").await {
        tokio::time::sleep(Duration::from_millis(300)).await;
        panic!(
            "{e}\n{}",
            std::fs::read_to_string(&first.log).unwrap_or_default()
        );
    }
    // Memory state goes into the first disk; the UEFI variables are covered too.
    assert_eq!(tags(&disk), [("live one".to_owned(), true)]);
    assert_eq!(tags(&vars), [("live one".to_owned(), false)]);
    wait_for(&sup, id, VmState::Running).await;
    let dup = sup.snapshot_save(&bundle, "live one").await.unwrap_err();
    assert!(dup.to_string().contains("already exists"), "{dup}");
    sup.snapshot_load(&bundle, "live one").await.unwrap();
    sup.snapshot_save(&bundle, "second").await.unwrap();
    let live: Vec<_> = sup
        .snapshot_list(&bundle)
        .await
        .unwrap()
        .into_iter()
        .map(|s| (s.name, s.has_state, s.complete))
        .collect();
    assert_eq!(
        live,
        [
            ("live one".to_owned(), true, true),
            ("second".to_owned(), true, true)
        ]
    );
    sup.snapshot_delete(&bundle, "second").await.unwrap();
    assert_eq!(tags(&disk).len(), 1);
    sup.kill(id).await.unwrap();

    // Stopped: a disk-only snapshot, and restoring the live one resumes it next start.
    take_offline(&bundle, &img, "cold").unwrap();
    assert_eq!(tags(&disk)[1], ("cold".to_owned(), false));
    let stopped: Vec<_> = list_offline(&bundle, &img)
        .unwrap()
        .into_iter()
        .map(|s| (s.name, s.has_state))
        .collect();
    assert_eq!(
        stopped,
        [("live one".to_owned(), true), ("cold".to_owned(), false)]
    );
    restore_offline(&bundle, &img, "live one").unwrap();
    assert_eq!(
        std::fs::read_to_string(bundle.dir.join(LOADVM_FILE)).unwrap(),
        "live one"
    );
    let started = sup.start(&bundle, &spec).unwrap();
    assert!(!bundle.dir.join(LOADVM_FILE).exists());
    wait_for(&sup, id, VmState::Running).await;
    let log = std::fs::read_to_string(&started.log).unwrap();
    // Started paused for the snapshot, then running: QEMU loaded it (no error in the log).
    assert!(log.contains(" -S"), "{log}");
    assert!(!log.contains("snapshot"), "{log}");
    // A disk-only snapshot can't be loaded into a running VM.
    let err = sup.snapshot_load(&bundle, "cold").await.unwrap_err();
    eprintln!("loading a disk-only snapshot live: {err}");
    sup.kill(id).await.unwrap();
}
