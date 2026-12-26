//! Disk I/O in a guest with different QEMU cache / iothread settings, measured with fio.
//! Boots the Alpine aarch64 live ISO (hvf) with a 4 GiB qcow2 VirtIO disk, installs fio
//! from the Alpine mirrors (needs internet) and runs four jobs against the raw disk.
//! Slow, so ignored:
//!
//!   scripts/fetch-test-images.sh
//!   cargo test --release -p jellybean-core --test bench_disk -- --ignored --nocapture
//!
//! `JELLYBEAN_BENCH_VARIANTS` picks variants by name (comma separated).
//! Results are written up in `docs/performance.md`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use jellybean_core::config::{preset, AccelPref, DriveKind, NetworkMode};
use jellybean_core::host::{HostInfo, SearchPaths};
use jellybean_core::library::{HostLimits, NewDiskSpec, Tools};
use jellybean_core::qemu::{build_args, pick_accel, LaunchContext, SERIAL_LOG, SERIAL_SOCKET};
use jellybean_core::runner::SerialTail;
use jellybean_core::{Arch, Library, OsKind, QemuImg};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn cache_dir() -> PathBuf {
    std::env::var_os("JELLYBEAN_TEST_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").expect("HOME is set"))
                .join(".cache/jellybean-test")
        })
}

/// Settings for the disk: extra options on its `-blockdev`, and whether its VirtIO
/// device gets its own iothread.
struct Variant {
    name: &'static str,
    blockdev: &'static str,
    iothread: bool,
}

const VARIANTS: &[Variant] = &[
    Variant {
        name: "writeback",
        blockdev: "",
        iothread: false,
    },
    Variant {
        name: "none",
        blockdev: ",cache.direct=on",
        iothread: false,
    },
    Variant {
        name: "writeback+io",
        blockdev: "",
        iothread: true,
    },
    Variant {
        name: "none+io",
        blockdev: ",cache.direct=on",
        iothread: true,
    },
];

/// (name, fio arguments) of each job; all go to the raw disk with O_DIRECT in the guest.
const JOBS: &[(&str, &str)] = &[
    ("seq write 1M", "--rw=write --bs=1M --iodepth=8"),
    ("seq read 1M", "--rw=read --bs=1M --iodepth=8"),
    ("rand read 4k", "--rw=randread --bs=4k --iodepth=32"),
    ("rand write 4k", "--rw=randwrite --bs=4k --iodepth=32"),
];

struct Console {
    tail: SerialTail,
    out: String,
    pos: usize,
    sock: tokio::net::unix::OwnedWriteHalf,
}

impl Console {
    async fn wait_for(&mut self, marker: &str, timeout: Duration) -> String {
        let from = self.pos;
        let begun = Instant::now();
        loop {
            if let Some(c) = self.tail.read_new().unwrap() {
                self.out.push_str(&c.text);
            }
            if let Some(i) = self.out[from..].find(marker) {
                self.pos = from + i + marker.len();
                return self.out[from..from + i].to_owned();
            }
            assert!(
                begun.elapsed() < timeout,
                "no {marker:?} after {timeout:?}; serial output:\n{}",
                &self.out[from..]
            );
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    async fn run(&mut self, n: u32, line: &str, timeout: Duration) -> String {
        let cmd = format!("{line}; echo @@done {n}@@\n");
        self.sock.write_all(cmd.as_bytes()).await.unwrap();
        self.wait_for(&format!("echo @@done {n}@@"), Duration::from_secs(30))
            .await;
        self.wait_for(&format!("@@done {n}@@"), timeout).await
    }
}

async fn connect(path: &Path) -> tokio::net::unix::OwnedWriteHalf {
    for _ in 0..100 {
        if let Ok(s) = tokio::net::UnixStream::connect(path).await {
            let (mut read, write) = s.into_split();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                while matches!(read.read(&mut buf).await, Ok(n) if n > 0) {}
            });
            return write;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("no serial socket at {}", path.display());
}

/// `IOPS=12.3k, BW=48.1MiB/s` from fio's summary line.
fn summary(out: &str) -> String {
    out.lines()
        .find_map(|l| {
            let l = l.trim();
            let i = l.find("IOPS=")?;
            let end = l[i..].find(" (").map_or(l.len(), |e| i + e);
            Some(l[i..end].to_owned())
        })
        .unwrap_or_else(|| format!("? {out}"))
}

#[tokio::test]
#[ignore = "boots a real ISO and downloads fio: run scripts/fetch-test-images.sh, then use --ignored"]
async fn disk_io() {
    let iso = cache_dir().join("alpine-virt-aarch64.iso");
    assert!(iso.exists(), "{} is missing", iso.display());
    let only = std::env::var("JELLYBEAN_BENCH_VARIANTS").ok();
    let tmp = tempfile::tempdir().unwrap();
    let host = HostInfo::detect(&SearchPaths::from_env(None, None), tmp.path());
    let guest = host
        .guests
        .iter()
        .find(|g| g.arch == Arch::Aarch64)
        .unwrap();
    let binary = guest.binary.clone().expect("qemu-system-aarch64");
    let tools = Tools {
        qemu_img: host.binaries.img.clone().map(QemuImg::new),
        firmware: host.firmware.clone(),
    };
    let limits = HostLimits {
        cpus: 64,
        memory_mib: 1 << 20,
    };
    let accel = pick_accel(
        Arch::Aarch64,
        host.host_arch,
        &guest.accelerators,
        AccelPref::Auto,
    )
    .unwrap();

    let mut results: Vec<(String, Vec<String>)> = Vec::new();
    for (i, v) in VARIANTS.iter().enumerate() {
        if only
            .as_deref()
            .is_some_and(|o| !o.split(',').any(|n| n == v.name))
        {
            continue;
        }
        // A fresh VM and disk per variant, so every run starts from an empty image.
        let lib = Library::open(tmp.path().join(format!("L{i}"))).unwrap();
        let mut config = preset(Arch::Aarch64, OsKind::Linux);
        config.name = format!("io{i}");
        config.system.memory_mib = 2048;
        config.system.cores = 4;
        config.networks[0].mode = NetworkMode::User;
        config.display.vnc = false;
        let entry = lib
            .create_vm(&config, Some(NewDiskSpec { size_gib: 4 }), &tools, limits)
            .unwrap();
        let mut vm = entry.config.unwrap();
        vm.drives
            .iter_mut()
            .find(|d| d.kind == DriveKind::Cdrom)
            .unwrap()
            .path = Some(iso.clone());
        let mut args = build_args(
            &vm,
            &LaunchContext {
                bundle_dir: &entry.path,
                accel: accel.clone(),
                firmware: &host.firmware,
                extra_args: "",
                console: None,
                host_nets: &[],
            },
        )
        .unwrap();
        for a in args.iter_mut() {
            if a.starts_with("driver=qcow2,node-name=disk0") {
                a.push_str(v.blockdev);
            }
            if v.iothread && a.starts_with("virtio-blk-pci,id=dev-disk0") {
                a.push_str(",iothread=io0");
            }
        }
        if v.iothread {
            args.extend(["-object".to_owned(), "iothread,id=io0".to_owned()]);
        }
        eprintln!("== {}: {}", v.name, args.join(" "));
        let mut child = Command::new(&binary)
            .args(&args)
            .current_dir(&entry.path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let mut con = Console {
            tail: SerialTail::new(entry.path.join(SERIAL_LOG)),
            out: String::new(),
            pos: 0,
            sock: connect(&entry.path.join(SERIAL_SOCKET)).await,
        };
        con.wait_for("login:", Duration::from_secs(120)).await;
        con.sock.write_all(b"root\n").await.unwrap();
        con.wait_for("Welcome to Alpine", Duration::from_secs(30))
            .await;
        let mut n = 0;
        let mut run = async |line: &str, secs: u64| {
            n += 1;
            con.run(n, line, Duration::from_secs(secs)).await
        };
        run("stty cols 400", 10).await;
        run("ip link set eth0 up && udhcpc -q -i eth0 >/dev/null", 60).await;
        let out = run(
            "v=$(cut -d. -f1,2 /etc/alpine-release); \
             printf 'https://dl-cdn.alpinelinux.org/alpine/v%s/main\\nhttps://dl-cdn.alpinelinux.org/alpine/v%s/community\\n' $v $v \
             > /etc/apk/repositories && apk add -q fio && fio --version",
            300,
        )
        .await;
        assert!(out.contains("fio-"), "fio did not install:\n{out}");
        let mut row = Vec::new();
        for (job, opts) in JOBS {
            let out = run(
                &format!(
                    "fio --name=t --filename=/dev/vda --direct=1 --ioengine=libaio --size=2G \
                     --runtime=15 --time_based --numjobs=1 {opts} | grep -E 'IOPS='"
                ),
                120,
            )
            .await;
            let s = summary(&out);
            eprintln!("{:<14} {:<14} {s}", v.name, job);
            row.push(s);
        }
        let _ = child.kill();
        let _ = child.wait();
        results.push((v.name.to_owned(), row));
    }
    let heads: Vec<&str> = JOBS.iter().map(|j| j.0).collect();
    eprintln!("\n| Variant | {} |", heads.join(" | "));
    for (name, row) in results {
        eprintln!("| {name} | {} |", row.join(" | "));
    }
}
