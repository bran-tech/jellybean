//! Measures how long the Alpine x86_64 live ISO takes to reach its login prompt under
//! TCG with different `-accel` and `-cpu` settings. Slow and needs the ISO, so ignored:
//!
//!   scripts/fetch-test-images.sh
//!   cargo test --release -p jellybean-core --test bench_tcg -- --ignored --nocapture
//!
//! `JELLYBEAN_BENCH_RUNS` sets the runs per variant (default 3);
//! `JELLYBEAN_BENCH_VARIANTS` picks variants by name (comma separated).
//! Results are written up in `docs/performance.md`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use jellybean_core::config::{preset, DriveKind};
use jellybean_core::host::{HostInfo, SearchPaths};
use jellybean_core::library::{HostLimits, NewDiskSpec, Tools};
use jellybean_core::qemu::{build_args, pick_accel, LaunchContext, SERIAL_LOG};
use jellybean_core::{Arch, Library, OsKind, QemuImg};

fn cache_dir() -> PathBuf {
    std::env::var_os("JELLYBEAN_TEST_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").expect("HOME is set"))
                .join(".cache/jellybean-test")
        })
}

/// One configuration to measure: the `-accel` and `-cpu` values and the core count.
struct Variant {
    name: &'static str,
    accel: &'static str,
    cpu: &'static str,
    cores: u32,
}

const VARIANTS: &[Variant] = &[
    Variant {
        name: "single-thread",
        accel: "tcg,thread=single",
        cpu: "max",
        cores: 2,
    },
    Variant {
        name: "baseline",
        accel: "tcg,thread=multi",
        cpu: "max",
        cores: 2,
    },
    Variant {
        name: "tb-256",
        accel: "tcg,thread=multi,tb-size=256",
        cpu: "max",
        cores: 2,
    },
    Variant {
        name: "tb-2048",
        accel: "tcg,thread=multi,tb-size=2048",
        cpu: "max",
        cores: 2,
    },
    Variant {
        name: "qemu64",
        accel: "tcg,thread=multi",
        cpu: "qemu64",
        cores: 2,
    },
    Variant {
        name: "haswell",
        accel: "tcg,thread=multi",
        cpu: "Haswell-v4",
        cores: 2,
    },
    Variant {
        name: "skylake",
        accel: "tcg,thread=multi",
        cpu: "Skylake-Client-v4",
        cores: 2,
    },
    Variant {
        name: "nehalem",
        accel: "tcg,thread=multi",
        cpu: "Nehalem-v2",
        cores: 2,
    },
    Variant {
        name: "qemu64-v2",
        accel: "tcg,thread=multi",
        cpu: "qemu64,+ssse3,+sse4.1,+sse4.2,+popcnt,+3dnowprefetch",
        cores: 2,
    },
    Variant {
        name: "max-noavx",
        accel: "tcg,thread=multi",
        cpu: "max,-avx,-avx2,-avx512f",
        cores: 2,
    },
    Variant {
        name: "max-nola57",
        accel: "tcg,thread=multi",
        cpu: "max,-la57",
        cores: 2,
    },
    Variant {
        name: "max-4cores",
        accel: "tcg,thread=multi",
        cpu: "max",
        cores: 4,
    },
];

/// Starts QEMU with `args` in `dir` and returns the time to "login:" on the serial port.
fn time_to_login(binary: &Path, dir: &Path, args: &[String], timeout: Duration) -> Duration {
    let log = dir.join(SERIAL_LOG);
    let _ = std::fs::remove_file(&log);
    let mut child = Command::new(binary)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let begun = Instant::now();
    let result = loop {
        let text = std::fs::read(&log).unwrap_or_default();
        if String::from_utf8_lossy(&text).contains("login:") {
            break Ok(begun.elapsed());
        }
        if let Some(status) = child.try_wait().unwrap() {
            break Err(format!("QEMU exited: {status}"));
        }
        if begun.elapsed() > timeout {
            break Err("timed out".to_owned());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let _ = child.kill();
    let _ = child.wait();
    result.unwrap()
}

#[test]
#[ignore = "boots a real ISO many times: run scripts/fetch-test-images.sh, then use --ignored"]
fn tcg_boot_times() {
    let iso = cache_dir().join("alpine-virt-x86_64.iso");
    assert!(iso.exists(), "{} is missing", iso.display());
    let runs: usize = std::env::var("JELLYBEAN_BENCH_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3);
    let only = std::env::var("JELLYBEAN_BENCH_VARIANTS").ok();
    let tmp = tempfile::tempdir().unwrap();
    let host = HostInfo::detect(&SearchPaths::from_env(None, None), tmp.path());
    let guest = host.guests.iter().find(|g| g.arch == Arch::X86_64).unwrap();
    let binary = guest
        .binary
        .clone()
        .expect("qemu-system-x86_64 is installed");
    let lib = Library::open(tmp.path().join("VMs")).unwrap();
    let tools = Tools {
        qemu_img: host.binaries.img.clone().map(QemuImg::new),
        firmware: host.firmware.clone(),
    };
    let limits = HostLimits {
        cpus: 64,
        memory_mib: 1 << 20,
    };
    let mut config = preset(Arch::X86_64, OsKind::Linux);
    config.name = "Bench".into();
    config.system.memory_mib = 1024;
    config.networks.clear();
    config.display.vnc = false;
    let entry = lib
        .create_vm(&config, Some(NewDiskSpec { size_gib: 1 }), &tools, limits)
        .unwrap();
    let mut vm = entry.config.unwrap();
    vm.drives
        .iter_mut()
        .find(|d| d.kind == DriveKind::Cdrom)
        .unwrap()
        .path = Some(iso);
    let accel = pick_accel(
        Arch::X86_64,
        host.host_arch,
        &guest.accelerators,
        jellybean_core::config::AccelPref::Tcg,
    )
    .unwrap();

    eprintln!("variant         cores  runs  median   min      max");
    for v in VARIANTS {
        if only
            .as_deref()
            .is_some_and(|o| !o.split(',').any(|n| n == v.name))
        {
            continue;
        }
        vm.system.cores = v.cores;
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
        let set = |args: &mut Vec<String>, flag: &str, value: &str| {
            let i = args.iter().position(|a| a == flag).unwrap();
            args[i + 1] = value.to_owned();
        };
        set(&mut args, "-accel", v.accel);
        set(&mut args, "-cpu", v.cpu);
        let mut times: Vec<Duration> = (0..runs)
            .map(|_| time_to_login(&binary, &entry.path, &args, Duration::from_secs(300)))
            .collect();
        times.sort();
        eprintln!(
            "{:<15} {:>5}  {:>4}  {:>6.1}s  {:>6.1}s  {:>6.1}s",
            v.name,
            v.cores,
            runs,
            times[times.len() / 2].as_secs_f64(),
            times[0].as_secs_f64(),
            times[times.len() - 1].as_secs_f64(),
        );
    }
}
