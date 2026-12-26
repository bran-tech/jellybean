//! The M4 flow without the UI: create a VM the way the wizard does (stage, fill, publish,
//! with the installer ISO in its CD drive), boot it to the login prompt, then make a full
//! and a linked clone and boot the linked one. Slow and needs the ISOs, so ignored:
//!
//!   scripts/fetch-test-images.sh
//!   cargo test -p jellybean-core --test m4_flow -- --ignored --nocapture

use std::path::PathBuf;
use std::time::{Duration, Instant};

use jellybean_core::config::{preset, AccelPref, DriveKind, VmConfig};
use jellybean_core::host::{HostInfo, SearchPaths};
use jellybean_core::library::{fill_clone, fill_staged, Bundle, DiskSource, HostLimits, Tools};
use jellybean_core::qemu::{SERIAL_LOG, SERIAL_SOCKET};
use jellybean_core::runner::{lock, LaunchSpec, SerialTail, Supervisor, VmState};
use jellybean_core::{Arch, Library, OsKind, QemuImg};

const LIMITS: HostLimits = HostLimits {
    cpus: 64,
    memory_mib: 1 << 20,
};

fn iso(arch: Arch) -> PathBuf {
    let name = match arch {
        Arch::X86_64 => "x86_64",
        Arch::Aarch64 => "aarch64",
    };
    let dir = std::env::var_os("JELLYBEAN_TEST_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").expect("HOME is set"))
                .join(".cache/jellybean-test")
        });
    let iso = dir.join(format!("alpine-virt-{name}.iso"));
    assert!(
        iso.exists(),
        "{} is missing: run scripts/fetch-test-images.sh",
        iso.display()
    );
    iso
}

struct KillOnDrop(u32);
impl Drop for KillOnDrop {
    fn drop(&mut self) {
        lock::kill_qemu(self.0);
    }
}

/// What the wizard's summary hands to `create_vm_from`: a preset, the ISO in the CD drive.
fn wizard_config(arch: Arch, accel: AccelPref) -> VmConfig {
    let mut config = preset(arch, OsKind::Linux);
    config.name = format!("Linux {arch:?}");
    config.system.memory_mib = 1024;
    config.system.accel_pref = accel;
    // The preset's NAT card stays (no port forwards): clones must get new MACs.
    config
        .drives
        .iter_mut()
        .find(|d| d.kind == DriveKind::Cdrom)
        .expect("the Linux preset has a CD drive")
        .path = Some(iso(arch));
    config
}

async fn boot_to_login(bundle: &Bundle, spec: &LaunchSpec, timeout: Duration) {
    let sup = Supervisor::new();
    let started = sup.start(bundle, spec).unwrap();
    let _guard = KillOnDrop(started.pid);
    let mut tail = SerialTail::new(bundle.dir.join(SERIAL_LOG));
    let mut serial = String::new();
    let begun = Instant::now();
    while !serial.contains("login:") {
        if let Some(c) = tail.read_new().unwrap() {
            serial.push_str(&c.text);
        }
        let state = sup.state(bundle.config.id);
        assert!(state.is_active(), "QEMU ended: {state:?}\n{serial}");
        assert!(
            begun.elapsed() < timeout,
            "no login prompt after {timeout:?}:\n{serial}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    eprintln!(
        "{} ({:?}) reached the login prompt after {:.0?}",
        bundle.config.name,
        started.accel.accel,
        begun.elapsed()
    );
    // The serial port is interactive through run/serial.sock: log in as root.
    let mut sock = tokio::net::UnixStream::connect(bundle.dir.join(SERIAL_SOCKET))
        .await
        .unwrap();
    tokio::io::AsyncWriteExt::write_all(&mut sock, b"root\n")
        .await
        .unwrap();
    let begun = Instant::now();
    while !serial.contains("Welcome to Alpine") {
        if let Some(c) = tail.read_new().unwrap() {
            serial.push_str(&c.text);
        }
        assert!(
            begun.elapsed() < Duration::from_secs(30),
            "typing into the serial socket did not log in:\n{serial}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    sup.kill(bundle.config.id).await.unwrap();
    assert_eq!(sup.state(bundle.config.id), VmState::Stopped);
}

async fn flow(arch: Arch, accel: AccelPref, timeout: Duration) {
    let tmp = tempfile::tempdir().unwrap();
    let host = HostInfo::detect(&SearchPaths::from_env(None, None), tmp.path());
    let tools = Tools {
        qemu_img: Some(QemuImg::new(host.binaries.img.clone().expect("qemu-img"))),
        firmware: host.firmware.clone(),
    };
    let spec = LaunchSpec::from_host(&host, arch).expect("QEMU for the guest is installed");
    let lib = Library::open(tmp.path().join("VMs")).unwrap();

    // Create, as the wizard does.
    let mut staged = lib.stage_vm(&wizard_config(arch, accel), LIMITS).unwrap();
    fill_staged(
        &mut staged,
        &DiskSource::New { size_gib: 2 },
        &tools,
        &mut |_| {},
    )
    .unwrap();
    let created = lib.publish_staged(staged).unwrap().config.unwrap();
    let original = lib.find(created.id).unwrap();
    boot_to_login(&original, &spec, timeout).await;

    // Clone it both ways.
    let mut clones = Vec::new();
    for (name, linked) in [("Full", false), ("Linked", true)] {
        let (source, mut staged) = lib.stage_clone(created.id, name, LIMITS).unwrap();
        fill_clone(&source, &mut staged, linked, &tools, &mut |_| {}).unwrap();
        let entry = lib.publish_staged(staged).unwrap();
        clones.push(lib.find(entry.config.unwrap().id).unwrap());
    }
    for c in &clones {
        assert_ne!(c.config.id, created.id);
        assert_ne!(c.config.networks[0].mac, created.networks[0].mac);
    }
    assert_eq!(lib.list().unwrap().len(), 3);
    boot_to_login(&clones[1], &spec, timeout).await;
}

#[tokio::test]
#[ignore = "boots a real ISO: run scripts/fetch-test-images.sh, then use --ignored"]
async fn arm_linux_create_clone_boot() {
    flow(Arch::Aarch64, AccelPref::Auto, Duration::from_secs(120)).await;
}

#[tokio::test]
#[ignore = "boots a real ISO: run scripts/fetch-test-images.sh, then use --ignored"]
async fn x86_linux_create_clone_boot() {
    flow(Arch::X86_64, AccelPref::Tcg, Duration::from_secs(300)).await;
}
