//! "Copy diagnostics": one plain-text report about the host, a VM's configuration and
//! its newest QEMU log, to paste into a bug report.

use std::fmt::Write;
use std::path::Path;

use crate::host::HostInfo;
use crate::library::CONFIG_FILE;
use crate::runner::logs;

fn arch_name(arch: crate::Arch) -> &'static str {
    match arch {
        crate::Arch::X86_64 => "x86_64",
        crate::Arch::Aarch64 => "aarch64",
    }
}

/// How many lines of the newest log the report includes.
pub const LOG_LINES: usize = 200;

/// The report for the VM in `bundle_dir`. `os_version` is e.g. "macOS 26.2"
/// ([`HostInfo::os_description`]).
pub fn report(app_version: &str, os_version: &str, host: &HostInfo, bundle_dir: &Path) -> String {
    let mut out = String::new();
    let w = &mut out;
    let _ = writeln!(w, "Jellybean diagnostics");
    let _ = writeln!(w, "=====================");
    let _ = writeln!(w, "Jellybean {app_version} on {os_version}");
    let arch = host.host_arch.map_or("unknown CPU", arch_name);
    let r = &host.resources;
    let _ = writeln!(
        w,
        "Host: {arch}, {} CPUs{}, {} GiB memory",
        r.cpu_count,
        r.physical_cores
            .map(|c| format!(" ({c} cores)"))
            .unwrap_or_default(),
        r.memory_mib / 1024
    );
    if let Some(cpu) = &host.cpu_model {
        let _ = writeln!(w, "CPU: {cpu}");
    }
    let _ = writeln!(
        w,
        "QEMU: {}{}",
        host.version
            .map_or_else(|| "not found".to_string(), |v| v.to_string()),
        if host.version.is_some() && !host.version_supported {
            format!(" (older than {})", host.min_version)
        } else {
            String::new()
        }
    );
    for g in &host.guests {
        let accels: Vec<_> = g.accelerators.iter().map(|a| a.qemu_name()).collect();
        let _ = writeln!(
            w,
            "  {}: {} [{}]{}{}",
            arch_name(g.arch),
            g.binary
                .as_ref()
                .map_or_else(|| "missing".into(), |p| p.display().to_string()),
            accels.join(", "),
            if g.native { " native" } else { " emulated" },
            g.error
                .as_ref()
                .map(|e| format!(" — {e}"))
                .unwrap_or_default()
        );
    }
    let _ = writeln!(
        w,
        "  qemu-img: {}",
        host.binaries
            .img
            .as_ref()
            .map_or_else(|| "missing".into(), |p| p.display().to_string())
    );
    let _ = writeln!(w, "Firmware:");
    for f in &host.firmware.files {
        let _ = writeln!(
            w,
            "  {} {:?}: {}",
            arch_name(f.arch),
            f.role,
            f.path.as_ref().map_or_else(
                || format!(
                    "{} missing{}",
                    f.file_name,
                    if f.optional { " (optional)" } else { "" }
                ),
                |p| p.display().to_string()
            )
        );
    }
    let _ = writeln!(
        w,
        "swtpm: {}",
        host.swtpm
            .as_ref()
            .map_or_else(|| "missing".into(), |p| p.display().to_string())
    );
    for warning in &host.warnings {
        let _ = writeln!(w, "Warning: {warning}");
    }

    let _ = writeln!(w);
    let _ = writeln!(w, "VM configuration ({CONFIG_FILE})");
    let _ = writeln!(w, "------------------------------");
    match std::fs::read_to_string(bundle_dir.join(CONFIG_FILE)) {
        Ok(text) => w.push_str(text.trim_end()),
        Err(e) => {
            let _ = write!(w, "(could not read it: {e})");
        }
    }
    let _ = writeln!(w);

    let _ = writeln!(w);
    let logs_dir = bundle_dir.join("logs");
    match logs::newest_log(&logs_dir) {
        Some(log) => {
            let name = log.file_name().unwrap_or_default().to_string_lossy();
            let title = format!("Newest QEMU log ({name}, last {LOG_LINES} lines)");
            let _ = writeln!(w, "{title}");
            let _ = writeln!(w, "{}", "-".repeat(title.chars().count()));
            for line in logs::tail_lines(&log, LOG_LINES) {
                let _ = writeln!(w, "{line}");
            }
        }
        None => {
            let _ = writeln!(w, "No QEMU log yet (the VM was never started).");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{OsKind, VmConfig};
    use crate::host::SearchPaths;
    use crate::library::Bundle;
    use crate::Arch;

    #[test]
    fn reports_host_config_and_log_end() {
        let tmp = tempfile::tempdir().unwrap();
        let empty = tmp.path().join("empty");
        std::fs::create_dir(&empty).unwrap();
        // No QEMU anywhere.
        let paths = SearchPaths {
            user_override: None,
            bundled: None,
            path_env: Some(empty.clone().into_os_string()),
            fallbacks: vec![],
            firmware_descriptor_dirs: vec![],
        };
        let host = HostInfo::detect(&paths, tmp.path());
        let b = Bundle::create(
            tmp.path(),
            &VmConfig::new("Diag", Arch::Aarch64, OsKind::Linux),
        )
        .unwrap();

        let r = report("1.2.3", "macOS 26.2", &host, &b.dir);
        assert!(r.contains("Jellybean 1.2.3 on macOS 26.2"), "{r}");
        assert!(r.contains("QEMU: not found"), "{r}");
        assert!(r.contains("name = \"Diag\""), "{r}");
        assert!(r.contains("No QEMU log yet"), "{r}");

        let lines: String = (0..300).map(|i| format!("line {i}\n")).collect();
        std::fs::write(b.dir.join("logs/qemu-20261223-100000.log"), lines).unwrap();
        let r = report("1.2.3", "macOS 26.2", &host, &b.dir);
        assert!(r.contains("Newest QEMU log (qemu-20261223-100000.log, last 200 lines)"));
        assert!(r.contains("line 299\n") && r.contains("line 100\n"), "{r}");
        assert!(!r.contains("line 99\n"), "{r}");
    }
}
