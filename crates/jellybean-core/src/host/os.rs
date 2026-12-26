//! The host operating system and CPU, in words for the Host info page and bug reports,
//! and the Linux distribution family (for install commands).

use serde::Serialize;
use specta::Type;

/// Linux distributions by package manager: what install commands Jellybean shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LinuxFamily {
    /// Debian, Ubuntu, Mint, Pop!_OS…: `apt`.
    Debian,
    /// Fedora, RHEL, CentOS Stream, Rocky, Alma…: `dnf`.
    Fedora,
    /// Arch, Manjaro, EndeavourOS…: `pacman`.
    Arch,
}

/// True inside a Flatpak sandbox (it always has `/.flatpak-info`): QEMU, its firmware and
/// swtpm come with the app there, so there is nothing to install with a package manager.
pub fn in_flatpak() -> bool {
    cfg!(target_os = "linux") && std::path::Path::new("/.flatpak-info").exists()
}

/// The family of this Linux host, from `os-release`; `None` elsewhere or when unknown.
pub fn linux_family() -> Option<LinuxFamily> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let text = ["/etc/os-release", "/usr/lib/os-release"]
        .iter()
        .find_map(|p| std::fs::read_to_string(p).ok())?;
    linux_family_from(&text)
}

/// The family from `os-release` text: `ID`, then each `ID_LIKE` entry.
pub fn linux_family_from(os_release: &str) -> Option<LinuxFamily> {
    let field = |key: &str| {
        os_release
            .lines()
            .filter_map(|l| l.split_once('='))
            .find(|(k, _)| k.trim() == key)
            .map(|(_, v)| {
                v.trim()
                    .trim_matches(|c| c == '"' || c == '\'')
                    .to_lowercase()
            })
            .unwrap_or_default()
    };
    let (id, like) = (field("ID"), field("ID_LIKE"));
    std::iter::once(id.as_str())
        .chain(like.split_whitespace())
        .find_map(|id| match id {
            "debian" | "ubuntu" => Some(LinuxFamily::Debian),
            "fedora" | "rhel" | "centos" => Some(LinuxFamily::Fedora),
            "arch" => Some(LinuxFamily::Arch),
            _ => None,
        })
}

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
    fn families_from_id_and_id_like() {
        use LinuxFamily::*;
        let cases = [
            ("ID=ubuntu\nID_LIKE=debian\n", Some(Debian)),
            ("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n", Some(Debian)),
            ("ID=fedora\n", Some(Fedora)),
            (
                "ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n",
                Some(Fedora),
            ),
            ("ID=arch\n", Some(Arch)),
            ("ID=manjaro\nID_LIKE=arch\n", Some(Arch)),
            ("ID=opensuse-tumbleweed\nID_LIKE=\"opensuse suse\"\n", None),
            ("", None),
        ];
        for (text, want) in cases {
            assert_eq!(linux_family_from(text), want, "{text}");
        }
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
