//! The host operating system and CPU, in words for the Host info page and bug reports.

/// E.g. "macOS 26.2 (25C56)" or "Ubuntu 26.04.1 LTS (Linux 7.0.0-56-generic)"; the bare
/// OS name when nothing better is known.
pub fn os_description() -> String {
    #[cfg(target_os = "macos")]
    {
        use super::run::run_capture;
        use std::path::Path;
        let get = |arg: &str| {
            run_capture(Path::new("/usr/bin/sw_vers"), &[arg])
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        };
        match (get("-productVersion"), get("-buildVersion")) {
            (Some(v), Some(b)) => format!("macOS {v} ({b})"),
            (Some(v), None) => format!("macOS {v}"),
            _ => "macOS".into(),
        }
    }
    #[cfg(target_os = "linux")]
    {
        let release = ["/etc/os-release", "/usr/lib/os-release"]
            .iter()
            .find_map(|p| std::fs::read_to_string(p).ok());
        let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").ok();
        linux_description(release.as_deref(), kernel.as_deref())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        std::env::consts::OS.to_string()
    }
}

/// The distribution's name from `os-release` text and the kernel version, e.g.
/// "Ubuntu 26.04.1 LTS (Linux 7.0.0-56-generic)".
pub fn linux_description(os_release: Option<&str>, kernel: Option<&str>) -> String {
    let field = |key: &str| {
        os_release?
            .lines()
            .filter_map(|l| l.split_once('='))
            .find(|(k, _)| k.trim() == key)
            .map(|(_, v)| v.trim().trim_matches(|c| c == '"' || c == '\'').to_owned())
            .filter(|v| !v.is_empty())
    };
    let distro = field("PRETTY_NAME")
        .or_else(|| match (field("NAME"), field("VERSION_ID")) {
            (Some(n), Some(v)) => Some(format!("{n} {v}")),
            (n, _) => n,
        })
        .unwrap_or_else(|| "Linux".into());
    match kernel.map(str::trim).filter(|k| !k.is_empty()) {
        Some(k) => format!("{distro} (Linux {k})"),
        None => distro,
    }
}

/// The CPU's marketing name, e.g. "AMD Ryzen 7 7840U w/ Radeon 780M Graphics".
pub fn cpu_model() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        use super::run::run_capture;
        use std::path::Path;
        run_capture(
            Path::new("/usr/sbin/sysctl"),
            &["-n", "machdep.cpu.brand_string"],
        )
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    }
    #[cfg(target_os = "linux")]
    {
        cpu_model_from_cpuinfo(&std::fs::read_to_string("/proc/cpuinfo").ok()?)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

/// The first `model name` of `/proc/cpuinfo` (x86, and ARM kernels that report it).
pub fn cpu_model_from_cpuinfo(cpuinfo: &str) -> Option<String> {
    cpuinfo
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim() == "model name")
        .map(|(_, v)| v.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_description_prefers_pretty_name() {
        let ubuntu = "NAME=\"Ubuntu\"\nVERSION_ID=\"26.04\"\nPRETTY_NAME=\"Ubuntu 26.04.1 LTS\"\n";
        assert_eq!(
            linux_description(Some(ubuntu), Some("7.0.0-56-generic\n")),
            "Ubuntu 26.04.1 LTS (Linux 7.0.0-56-generic)"
        );
        let bare = "NAME=Arch\nVERSION_ID='rolling'\n";
        assert_eq!(linux_description(Some(bare), None), "Arch rolling");
        assert_eq!(linux_description(Some("NAME=Gentoo\n"), None), "Gentoo");
        assert_eq!(linux_description(None, Some("6.1")), "Linux (Linux 6.1)");
        assert_eq!(linux_description(Some("# nothing\n"), Some("")), "Linux");
    }

    #[test]
    fn cpu_model_from_the_first_model_name() {
        let x86 = "processor\t: 0\nmodel name\t: AMD Ryzen 7  7840U\nflags\t: svm\n\
                   processor\t: 1\nmodel name\t: other\n";
        assert_eq!(
            cpu_model_from_cpuinfo(x86).as_deref(),
            Some("AMD Ryzen 7 7840U")
        );
        assert_eq!(cpu_model_from_cpuinfo("Features\t: fp asimd\n"), None);
    }

    #[test]
    fn this_host_has_a_description() {
        let d = os_description();
        assert!(!d.is_empty());
        eprintln!("{d} · {:?}", cpu_model());
    }
}
