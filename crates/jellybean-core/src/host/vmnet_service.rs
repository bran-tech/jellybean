//! Jellybean's own socket_vmnet daemons: what to install so Shared (vmnet) and Bridged networks
//! work without Terminal commands. It builds the launchd plists and the one script that runs
//! with administrator rights (pure), and reads what is installed now without root ([`status`]).
//! See `docs/decisions/vmnet-service.md`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;

use super::vmnet::valid_interface;
use crate::{Error, Result};

/// The prefix of every launchd label, plist name and socket name.
pub const LABEL_PREFIX: &str = "dev.jellybean.vmnet.";
/// The root-owned folder holding the copy of socket_vmnet that runs as root.
pub const INSTALL_DIR: &str = "/Library/Application Support/Jellybean/vmnet";
/// Where launchd finds the daemons.
pub const LAUNCHD_DIR: &str = "/Library/LaunchDaemons";
/// Where the sockets are made (cleared at boot; socket_vmnet makes them again).
pub const RUN_DIR: &str = "/var/run";
/// The gateway of the default shared network: not Homebrew's or Lima's 192.168.105.1, so both
/// can run.
pub const SHARED_GATEWAY: &str = "192.168.107.1";
/// The shared network a Shared card uses when it names none.
pub const DEFAULT_SHARED: &str = "default";
/// Users who may connect VMs: every normal account is in `staff`.
pub const SOCKET_GROUP: &str = "staff";

const GATEWAY_ARG: &str = "--vmnet-gateway=";
const DHCP_END_ARG: &str = "--vmnet-dhcp-end=";
const MASK_ARG: &str = "--vmnet-mask=";

/// The settings of an installed shared network, read back from its plist's arguments (empty
/// strings for what is missing).
pub fn parse_shared_plist(name: &str, plist: &str) -> SharedNetworkSpec {
    let arg = |prefix: &str| {
        plist
            .lines()
            .filter_map(|l| {
                let v = l
                    .trim()
                    .strip_prefix("<string>")?
                    .strip_suffix("</string>")?;
                v.strip_prefix(prefix).map(str::to_owned)
            })
            .next()
            .unwrap_or_default()
    };
    SharedNetworkSpec {
        name: name.to_owned(),
        gateway: arg(GATEWAY_ARG),
        mask: arg(MASK_ARG),
        dhcp_end: arg(DHCP_END_ARG),
    }
}

/// The binary launchd runs.
pub fn installed_binary() -> PathBuf {
    Path::new(INSTALL_DIR).join("socket_vmnet")
}

/// One shared (NAT) network: its own subnet behind the Mac, with DHCP. The Mac is `gateway`;
/// guests get addresses from the one after it up to `dhcp_end`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SharedNetworkSpec {
    /// `default`, `lab`: 1–20 lowercase letters, digits and `-` (part of the daemon's label).
    pub name: String,
    /// The Mac's address on the network, e.g. `192.168.107.1`.
    pub gateway: String,
    /// e.g. `255.255.255.0`.
    pub mask: String,
    /// The last address DHCP hands out, e.g. `192.168.107.254`.
    pub dhcp_end: String,
}

impl SharedNetworkSpec {
    /// `default`: 192.168.107.0/24.
    pub fn default_network() -> SharedNetworkSpec {
        SharedNetworkSpec {
            name: DEFAULT_SHARED.into(),
            gateway: SHARED_GATEWAY.into(),
            mask: "255.255.255.0".into(),
            dhcp_end: "192.168.107.254".into(),
        }
    }
}

/// A shared network's name: 1–20 of `a-z`, `0-9`, `-`, starting with a letter or digit.
pub fn valid_shared_name(name: &str) -> bool {
    (1..=20).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !name.starts_with('-')
}

fn ipv4(what: &str, net: &str, text: &str) -> Result<u32> {
    text.trim()
        .parse::<std::net::Ipv4Addr>()
        .map(u32::from)
        .map_err(|_| {
            Error::InvalidConfig(format!(
                "Shared network \"{net}\": the {what} \"{text}\" is not an IPv4 address."
            ))
        })
}

/// The subnet of `spec` as (network address, mask), checked: a private range, a contiguous
/// mask from /8 to /30, the gateway and the DHCP end inside it, the DHCP end after the gateway.
pub fn check_shared(spec: &SharedNetworkSpec) -> Result<(u32, u32)> {
    let n = &spec.name;
    let bad = |why: String| {
        Err(Error::InvalidConfig(format!(
            "Shared network \"{n}\": {why}"
        )))
    };
    if !valid_shared_name(n) {
        return Err(Error::InvalidConfig(format!(
            "\"{n}\" is not a network name: use 1–20 lowercase letters, digits and -."
        )));
    }
    let gw = ipv4("gateway", n, &spec.gateway)?;
    let mask = ipv4("mask", n, &spec.mask)?;
    let end = ipv4("DHCP end", n, &spec.dhcp_end)?;
    let prefix = mask.leading_ones();
    if mask.count_ones() != prefix || !(8..=30).contains(&prefix) {
        return bad(format!(
            "the mask {} is not a subnet mask from /8 to /30.",
            spec.mask
        ));
    }
    let network = gw & mask;
    let broadcast = network | !mask;
    if !std::net::Ipv4Addr::from(gw).is_private() {
        return bad(format!(
            "{} is not a private address (10.x, 172.16–31.x or 192.168.x).",
            spec.gateway
        ));
    }
    if gw == network || gw == broadcast {
        return bad(format!(
            "the gateway {} is the subnet's own or broadcast address.",
            spec.gateway
        ));
    }
    if end & mask != network || end <= gw || end >= broadcast {
        return bad(format!(
            "the DHCP range must end after the gateway and inside its subnet (before {}).",
            std::net::Ipv4Addr::from(broadcast)
        ));
    }
    Ok((network, mask))
}

/// Every shared network checked, names unique, subnets not overlapping.
pub fn check_shared_all(specs: &[SharedNetworkSpec]) -> Result<()> {
    let mut seen: Vec<(&str, u32, u32)> = Vec::new();
    for spec in specs {
        let (net, mask) = check_shared(spec)?;
        for (other, onet, omask) in &seen {
            if *other == spec.name {
                return Err(Error::InvalidConfig(format!(
                    "Two shared networks are called \"{other}\"."
                )));
            }
            // Two subnets overlap when one contains the other's network address.
            let wider = mask & omask;
            if net & wider == onet & wider {
                return Err(Error::InvalidConfig(format!(
                    "Shared networks \"{other}\" and \"{}\" overlap. Give each its own subnet.",
                    spec.name
                )));
            }
        }
        seen.push((&spec.name, net, mask));
    }
    Ok(())
}

/// The networks the user wants: shared networks and the interfaces to bridge to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct VmnetDesired {
    pub shared: Vec<SharedNetworkSpec>,
    pub bridged: Vec<String>,
}

impl VmnetDesired {
    /// The daemons: shared networks by name, then bridged ones sorted and without repeats.
    /// Refuses bad subnets and interface names.
    pub fn networks(&self) -> Result<Vec<DaemonSpec>> {
        check_shared_all(&self.shared)?;
        let mut shared = self.shared.clone();
        shared.sort_by(|a, b| a.name.cmp(&b.name));
        let mut out: Vec<DaemonSpec> = shared.into_iter().map(DaemonSpec::Shared).collect();
        let mut bridged = self.bridged.clone();
        bridged.sort();
        bridged.dedup();
        for iface in bridged {
            if !valid_interface(&iface) {
                return Err(Error::InvalidConfig(format!(
                    "\"{iface}\" is not a network interface name (like en0)."
                )));
            }
            out.push(DaemonSpec::Bridged(iface));
        }
        Ok(out)
    }
}

/// Which network a daemon serves: what its label, plist and socket are named after.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ManagedNetwork {
    /// A shared network, by name.
    Shared(String),
    Bridged(String),
}

impl ManagedNetwork {
    /// `dev.jellybean.vmnet.shared.default` / `dev.jellybean.vmnet.bridged.en0`: the launchd
    /// label, and the plist's and socket's file name.
    pub fn label(&self) -> String {
        match self {
            ManagedNetwork::Shared(n) => format!("{LABEL_PREFIX}shared.{n}"),
            ManagedNetwork::Bridged(i) => format!("{LABEL_PREFIX}bridged.{i}"),
        }
    }

    /// The network a label (or plist / socket file name) belongs to.
    pub fn from_label(label: &str) -> Option<ManagedNetwork> {
        let rest = label.strip_prefix(LABEL_PREFIX)?;
        if let Some(name) = rest.strip_prefix("shared.") {
            return valid_shared_name(name).then(|| ManagedNetwork::Shared(name.to_owned()));
        }
        let iface = rest.strip_prefix("bridged.")?;
        valid_interface(iface).then(|| ManagedNetwork::Bridged(iface.to_owned()))
    }

    pub fn socket(&self) -> PathBuf {
        Path::new(RUN_DIR).join(self.label())
    }

    pub fn plist_path(&self) -> PathBuf {
        Path::new(LAUNCHD_DIR).join(format!("{}.plist", self.label()))
    }
}

/// One daemon to install: a socket_vmnet instance with its settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonSpec {
    Shared(SharedNetworkSpec),
    Bridged(String),
}

impl DaemonSpec {
    pub fn network(&self) -> ManagedNetwork {
        match self {
            DaemonSpec::Shared(s) => ManagedNetwork::Shared(s.name.clone()),
            DaemonSpec::Bridged(i) => ManagedNetwork::Bridged(i.clone()),
        }
    }

    pub fn label(&self) -> String {
        self.network().label()
    }

    /// socket_vmnet's arguments, the binary first.
    pub fn program_arguments(&self) -> Vec<String> {
        let mut args = vec![
            installed_binary().to_string_lossy().into_owned(),
            format!("--socket-group={SOCKET_GROUP}"),
        ];
        match self {
            DaemonSpec::Shared(s) => {
                args.push("--vmnet-mode=shared".into());
                args.push(format!("{GATEWAY_ARG}{}", s.gateway.trim()));
                args.push(format!("{DHCP_END_ARG}{}", s.dhcp_end.trim()));
                args.push(format!("{MASK_ARG}{}", s.mask.trim()));
            }
            DaemonSpec::Bridged(i) => {
                args.push("--vmnet-mode=bridged".into());
                args.push(format!("--vmnet-interface={i}"));
            }
        }
        args.push(self.network().socket().to_string_lossy().into_owned());
        args
    }

    /// The launchd plist: started at boot, restarted when it exits, logging to `/var/log`.
    pub fn plist(&self) -> String {
        let label = self.label();
        let mut args = String::new();
        for a in self.program_arguments() {
            let _ = writeln!(args, "        <string>{}</string>", xml_escape(&a));
        }
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{label}</string>
    <key>ProgramArguments</key>
    <array>
{args}    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>UserName</key>
    <string>root</string>
    <key>StandardOutPath</key>
    <string>/var/log/{label}.log</string>
    <key>StandardErrorPath</key>
    <string>/var/log/{label}.log</string>
</dict>
</plist>
"#
        )
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// `s` as one word for `/bin/sh`: in single quotes, with each `'` written as `'\''`.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The heredoc end marker of a plist; a plist never contains it.
const EOF_MARK: &str = "JELLYBEAN_PLIST_END";

/// The script that makes the installed daemons match `desired`, run as root by `/bin/sh`.
/// `source` is socket_vmnet from Homebrew, copied in so root never runs a file an admin user
/// can replace; `None` keeps the copy already installed (it must exist when a network is
/// wanted). With nothing wanted, it removes everything Jellybean installed.
pub fn apply_script(desired: &VmnetDesired, source: Option<&Path>) -> Result<String> {
    let wanted = desired.networks()?;
    let labels: Vec<String> = wanted.iter().map(DaemonSpec::label).collect();
    let parent = Path::new(INSTALL_DIR)
        .parent()
        .expect("has a parent")
        .to_string_lossy()
        .into_owned();
    let mut s = String::new();
    s.push_str("set -eu\n");
    let _ = writeln!(s, "D={}", sh_quote(INSTALL_DIR));
    let _ = writeln!(s, "B={}", sh_quote(&installed_binary().to_string_lossy()));
    let _ = writeln!(s, "L={}", sh_quote(LAUNCHD_DIR));
    // 1. The binary.
    if !wanted.is_empty() {
        match source {
            Some(src) => {
                let _ = writeln!(
                    s,
                    "install -d -o root -g wheel -m 0755 {} \"$D\"",
                    sh_quote(&parent)
                );
                let _ = writeln!(
                    s,
                    "install -o root -g wheel -m 0755 {} \"$B\"",
                    sh_quote(&src.to_string_lossy())
                );
            }
            None => {
                s.push_str(
                    "[ -x \"$B\" ] || { echo \"socket_vmnet is not installed in $D\" >&2; exit 1; }\n",
                );
            }
        }
    }
    // 2. Daemons that are no longer wanted.
    let _ = writeln!(s, "for f in \"$L\"/{LABEL_PREFIX}*.plist; do");
    s.push_str("  [ -e \"$f\" ] || continue\n");
    s.push_str("  l=$(basename \"$f\" .plist)\n");
    let _ = writeln!(
        s,
        "  case \" {} \" in *\" $l \"*) continue ;; esac",
        labels.join(" ")
    );
    s.push_str("  launchctl bootout \"system/$l\" 2>/dev/null || true\n");
    let _ = writeln!(s, "  rm -f \"$f\" {}/\"$l\"", sh_quote(RUN_DIR));
    s.push_str("done\n");
    // 3. Each wanted daemon, restarted so it runs the binary just copied.
    for net in &wanted {
        let label = net.label();
        let plist = sh_quote(&net.network().plist_path().to_string_lossy());
        let _ = write!(
            s,
            "cat > {plist} <<'{EOF_MARK}'\n{}{EOF_MARK}\n",
            net.plist()
        );
        let _ = writeln!(s, "chown root:wheel {plist}");
        let _ = writeln!(s, "chmod 0644 {plist}");
        let _ = writeln!(s, "launchctl bootout system/{label} 2>/dev/null || true");
        // Right after a bootout launchd may still be tearing the old job down.
        let _ = writeln!(
            s,
            "n=0; until launchctl bootstrap system {plist} 2>/dev/null; do \
             n=$((n+1)); [ $n -lt 10 ] || {{ echo \"launchd did not start {label}\" >&2; exit 1; }}; \
             sleep 0.5; done"
        );
    }
    // 4. Nothing wanted: the binary goes too.
    if wanted.is_empty() {
        s.push_str("rm -rf \"$D\"\n");
        let _ = writeln!(s, "rmdir {} 2>/dev/null || true", sh_quote(&parent));
    }
    Ok(s)
}

/// The script that removes every daemon, socket and the binary Jellybean installed.
pub fn uninstall_script() -> String {
    apply_script(&VmnetDesired::default(), None).expect("nothing to validate")
}

/// The password prompt's text for `desired` (macOS shows it in the administrator dialog).
pub fn prompt(desired: &VmnetDesired) -> String {
    let n = desired.networks().map(|n| n.len()).unwrap_or(0);
    if n == 0 {
        "Jellybean wants to remove its virtual networks.".into()
    } else {
        "Jellybean wants to set up virtual networks for your VMs (Shared and Bridged \
         networking)."
            .into()
    }
}

/// `osascript`'s arguments to run `script` as root after the administrator dialog. The script
/// and the prompt are arguments of the AppleScript, never part of its source.
pub fn osascript_args(script: &str, prompt: &str) -> Vec<String> {
    vec![
        "-e".into(),
        "on run argv".into(),
        "-e".into(),
        "do shell script (item 1 of argv) with prompt (item 2 of argv) with administrator privileges"
            .into(),
        "-e".into(),
        "end run".into(),
        script.into(),
        prompt.into(),
    ]
}

/// osascript's message when the user clicks Cancel in the password dialog.
pub fn is_cancelled(stderr: &str) -> bool {
    stderr.contains("(-128)") || stderr.contains("User canceled")
}

/// Where Homebrew links socket_vmnet: Apple Silicon first, then Intel.
pub const HOMEBREW_BINARIES: [&str; 2] = [
    "/opt/homebrew/opt/socket_vmnet/bin/socket_vmnet",
    "/usr/local/opt/socket_vmnet/bin/socket_vmnet",
];
/// Where `brew` lives: Apple Silicon first, then Intel.
pub const BREW_BINARIES: [&str; 2] = ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"];

/// One of Jellybean's daemons as installed now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ManagedDaemon {
    pub label: String,
    /// The interface of a bridged network; `None` for a shared one.
    pub interface: Option<String>,
    /// The settings of a shared network, read from its plist; `None` for a bridged one.
    pub shared: Option<SharedNetworkSpec>,
    /// The socket on macOS; the unit file on Linux.
    pub socket: PathBuf,
    /// The bridge VMs join (Linux: `jb-<name>`, `jbbr-<if>`); `None` on macOS.
    pub bridge: Option<String>,
    /// Its socket accepts a connection now (macOS); its unit is active (Linux).
    pub running: bool,
}

/// What Preferences → Network shows: the daemons, socket_vmnet, and what can be bridged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct VmnetServiceStatus {
    /// Shared and Bridged can be set up here: macOS (vmnet), or Linux outside the Flatpak.
    pub supported: bool,
    /// Jellybean's daemons: shared networks by name, then bridged ones by interface.
    pub daemons: Vec<ManagedDaemon>,
    /// The version of the copy that runs as root, when it is installed.
    pub installed_version: Option<String>,
    /// socket_vmnet from Homebrew (the file a new install copies), resolved to its real path.
    pub homebrew_binary: Option<PathBuf>,
    pub homebrew_version: Option<String>,
    /// `brew`, to install socket_vmnet with when it is missing.
    pub brew: Option<PathBuf>,
    /// Host interfaces to offer for bridging, bridgeable first.
    pub interfaces: Vec<super::HostInterface>,
    /// What Linux needs (pkexec, dnsmasq, the bridge helper, the network stack); `None` on macOS.
    pub linux: Option<super::linux_net::LinuxNetStatus>,
}

impl VmnetServiceStatus {
    /// What is installed now, as a [`VmnetDesired`] (the starting point for a change).
    pub fn desired(&self) -> VmnetDesired {
        VmnetDesired {
            shared: self
                .daemons
                .iter()
                .filter_map(|d| d.shared.clone())
                .collect(),
            bridged: self
                .daemons
                .iter()
                .filter_map(|d| d.interface.clone())
                .collect(),
        }
    }
}

/// The daemons whose plists are in `launchd_dir`, each checked for a live socket in `run_dir`.
pub fn installed_in(launchd_dir: &Path, run_dir: &Path) -> Vec<ManagedDaemon> {
    let mut nets: Vec<ManagedNetwork> = std::fs::read_dir(launchd_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            ManagedNetwork::from_label(name.strip_suffix(".plist")?)
        })
        .collect();
    nets.sort();
    nets.into_iter()
        .map(|n| {
            let socket = run_dir.join(n.label());
            let (interface, shared) = match &n {
                ManagedNetwork::Shared(name) => {
                    let plist = launchd_dir.join(format!("{}.plist", n.label()));
                    let text = std::fs::read_to_string(plist).unwrap_or_default();
                    (None, Some(parse_shared_plist(name, &text)))
                }
                ManagedNetwork::Bridged(i) => (Some(i.clone()), None),
            };
            ManagedDaemon {
                label: n.label(),
                interface,
                shared,
                bridge: None,
                running: accepts(&socket),
                socket,
            }
        })
        .collect()
}

fn accepts(socket: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::net::UnixStream::connect(socket).is_ok()
    }
    #[cfg(not(unix))]
    {
        let _ = socket;
        false
    }
}

/// `socket_vmnet --version` prints just the version (`1.2.2`).
#[cfg(not(target_os = "linux"))]
fn version_of(binary: &Path) -> Option<String> {
    let out = super::run::run_capture::<&str>(binary, &["--version"]).ok()?;
    let v = out
        .lines()
        .next()?
        .trim()
        .trim_start_matches("socket_vmnet version ");
    (!v.is_empty()).then(|| v.to_owned())
}

#[cfg(not(target_os = "linux"))]
fn first_file(candidates: &[&str]) -> Option<PathBuf> {
    candidates
        .iter()
        .map(Path::new)
        .find(|p| p.is_file())
        .and_then(|p| std::fs::canonicalize(p).ok())
}

/// Reads the state of Jellybean's networks on this Linux host (no root): its units, what
/// the setup needs, and the wired ports.
#[cfg(target_os = "linux")]
pub fn status() -> VmnetServiceStatus {
    let linux = super::linux_net::status();
    VmnetServiceStatus {
        supported: !linux.flatpak,
        daemons: super::linux_net::managed_daemons(Path::new(super::linux_net::UNIT_DIR)),
        installed_version: None,
        homebrew_binary: None,
        homebrew_version: None,
        brew: None,
        interfaces: super::interfaces::detect(),
        linux: Some(linux),
    }
}

/// Reads the state of the service on this Mac. Needs no root; runs a few small programs.
#[cfg(not(target_os = "linux"))]
pub fn status() -> VmnetServiceStatus {
    let supported = cfg!(target_os = "macos");
    let installed = installed_binary();
    let homebrew_binary = first_file(&HOMEBREW_BINARIES);
    VmnetServiceStatus {
        supported,
        daemons: installed_in(Path::new(LAUNCHD_DIR), Path::new(RUN_DIR)),
        installed_version: installed
            .is_file()
            .then(|| version_of(&installed))
            .flatten(),
        homebrew_version: homebrew_binary.as_deref().and_then(version_of),
        homebrew_binary,
        brew: BREW_BINARIES
            .iter()
            .map(PathBuf::from)
            .find(|p| p.is_file()),
        interfaces: if supported {
            super::interfaces::detect()
        } else {
            Vec::new()
        },
        linux: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn net(name: &str, gateway: &str, mask: &str, dhcp_end: &str) -> SharedNetworkSpec {
        SharedNetworkSpec {
            name: name.into(),
            gateway: gateway.into(),
            mask: mask.into(),
            dhcp_end: dhcp_end.into(),
        }
    }

    fn lab() -> SharedNetworkSpec {
        net("lab", "10.20.0.1", "255.255.0.0", "10.20.0.200")
    }

    fn desired(shared: &[SharedNetworkSpec], bridged: &[&str]) -> VmnetDesired {
        VmnetDesired {
            shared: shared.to_vec(),
            bridged: bridged.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    fn default_net() -> SharedNetworkSpec {
        SharedNetworkSpec::default_network()
    }

    #[test]
    fn labels_and_paths() {
        let b = ManagedNetwork::Bridged("en0".into());
        assert_eq!(b.label(), "dev.jellybean.vmnet.bridged.en0");
        assert_eq!(
            b.socket(),
            Path::new("/var/run/dev.jellybean.vmnet.bridged.en0")
        );
        assert_eq!(
            b.plist_path(),
            Path::new("/Library/LaunchDaemons/dev.jellybean.vmnet.bridged.en0.plist")
        );
        let s = ManagedNetwork::Shared("lab".into());
        assert_eq!(s.label(), "dev.jellybean.vmnet.shared.lab");
        for n in [s, b] {
            assert_eq!(ManagedNetwork::from_label(&n.label()), Some(n));
        }
        assert_eq!(
            ManagedNetwork::from_label("dev.jellybean.vmnet.bridged.e;0"),
            None
        );
        assert_eq!(
            ManagedNetwork::from_label("dev.jellybean.vmnet.shared.Bad_Name"),
            None
        );
        assert_eq!(
            ManagedNetwork::from_label("homebrew.mxcl.socket_vmnet"),
            None
        );
    }

    #[test]
    fn shared_names() {
        assert!(valid_shared_name("default"));
        assert!(valid_shared_name("lab-2"));
        assert!(!valid_shared_name(""));
        assert!(!valid_shared_name("-x"));
        assert!(!valid_shared_name("Lab"));
        assert!(!valid_shared_name("a b"));
        assert!(!valid_shared_name("abcdefghijklmnopqrstu"));
    }

    #[test]
    fn subnets_are_checked() {
        assert!(check_shared(&default_net()).is_ok());
        assert!(check_shared(&lab()).is_ok());
        let bad = |spec: SharedNetworkSpec, part: &str| {
            let err = check_shared(&spec).unwrap_err().to_string();
            assert!(err.contains(part), "{err}");
        };
        bad(
            net("x", "192.168.1", "255.255.255.0", "192.168.1.9"),
            "not an IPv4",
        );
        bad(
            net("x", "8.8.8.1", "255.255.255.0", "8.8.8.9"),
            "not a private",
        );
        bad(
            net("x", "192.168.9.1", "255.0.255.0", "192.168.9.9"),
            "subnet mask",
        );
        bad(
            net("x", "192.168.9.1", "255.255.255.255", "192.168.9.9"),
            "subnet mask",
        );
        bad(
            net("x", "192.168.9.0", "255.255.255.0", "192.168.9.9"),
            "own or broadcast",
        );
        bad(
            net("x", "192.168.9.10", "255.255.255.0", "192.168.9.5"),
            "DHCP range",
        );
        bad(
            net("x", "192.168.9.1", "255.255.255.0", "192.168.9.255"),
            "DHCP range",
        );
        bad(
            net("x", "192.168.9.1", "255.255.255.0", "192.168.10.9"),
            "DHCP range",
        );
        bad(
            net("Bad", "192.168.9.1", "255.255.255.0", "192.168.9.9"),
            "not a network name",
        );
    }

    #[test]
    fn networks_must_not_overlap_or_share_a_name() {
        assert!(check_shared_all(&[default_net(), lab()]).is_ok());
        let wide = net("wide", "192.168.0.1", "255.255.0.0", "192.168.0.200");
        let err = check_shared_all(&[default_net(), wide])
            .unwrap_err()
            .to_string();
        assert!(err.contains("overlap"), "{err}");
        let mut twin = lab();
        twin.gateway = "10.30.0.1".into();
        twin.dhcp_end = "10.30.0.9".into();
        let err = check_shared_all(&[lab(), twin]).unwrap_err().to_string();
        assert!(err.contains("Two shared networks"), "{err}");
    }

    #[test]
    fn desired_daemons_are_sorted_unique_and_checked() {
        let got = desired(&[lab(), default_net()], &["en1", "en0", "en1"])
            .networks()
            .unwrap();
        let labels: Vec<_> = got.iter().map(DaemonSpec::label).collect();
        assert_eq!(
            labels,
            [
                "dev.jellybean.vmnet.shared.default",
                "dev.jellybean.vmnet.shared.lab",
                "dev.jellybean.vmnet.bridged.en0",
                "dev.jellybean.vmnet.bridged.en1",
            ]
        );
        assert!(desired(&[], &["en0; rm -rf /"]).networks().is_err());
        assert!(apply_script(&desired(&[], &["$(id)"]), None).is_err());
        let evil = net("x", "10.0.0.1'; id; '", "255.0.0.0", "10.0.0.9");
        assert!(apply_script(&desired(&[evil], &[]), None).is_err());
    }

    #[test]
    fn program_arguments() {
        assert_eq!(
            DaemonSpec::Shared(lab()).program_arguments(),
            [
                "/Library/Application Support/Jellybean/vmnet/socket_vmnet",
                "--socket-group=staff",
                "--vmnet-mode=shared",
                "--vmnet-gateway=10.20.0.1",
                "--vmnet-dhcp-end=10.20.0.200",
                "--vmnet-mask=255.255.0.0",
                "/var/run/dev.jellybean.vmnet.shared.lab",
            ]
        );
        assert_eq!(
            DaemonSpec::Bridged("en0".into()).program_arguments()[2..4],
            ["--vmnet-mode=bridged", "--vmnet-interface=en0"]
        );
    }

    #[test]
    fn plist_is_valid_and_reads_back() {
        let plist = DaemonSpec::Shared(lab()).plist();
        assert!(plist.contains("<string>dev.jellybean.vmnet.shared.lab</string>"));
        assert!(plist.contains("<key>KeepAlive</key>\n    <true/>"));
        assert_eq!(parse_shared_plist("lab", &plist), lab());
        assert_eq!(parse_shared_plist("x", ""), net("x", "", "", ""));
        // plutil is on every Mac; skip elsewhere.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.plist");
        std::fs::write(&path, &plist).unwrap();
        if let Ok(out) = Command::new("/usr/bin/plutil")
            .arg("-lint")
            .arg(&path)
            .output()
        {
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stdout)
            );
        }
    }

    #[test]
    fn sh_quote_survives_the_shell() {
        for s in ["plain", "with space", "it's", "$(id) `id` \"q\" \\ ;&|"] {
            let out = Command::new("/bin/sh")
                .arg("-c")
                .arg(format!("printf %s {}", sh_quote(s)))
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), s);
        }
    }

    #[test]
    fn apply_script_installs_wanted_and_removes_the_rest() {
        let src = Path::new("/opt/homebrew/Cellar/socket_vmnet/1.2.2/bin/socket_vmnet");
        let s = apply_script(&desired(&[default_net()], &["en0"]), Some(src)).unwrap();
        assert!(s.starts_with("set -eu\n"), "{s}");
        assert!(s.contains(
            "install -o root -g wheel -m 0755 '/opt/homebrew/Cellar/socket_vmnet/1.2.2/bin/socket_vmnet' \"$B\""
        ));
        assert!(s.contains(
            "case \" dev.jellybean.vmnet.shared.default dev.jellybean.vmnet.bridged.en0 \" in"
        ));
        for label in [
            "dev.jellybean.vmnet.shared.default",
            "dev.jellybean.vmnet.bridged.en0",
        ] {
            assert!(s.contains(&format!(
                "launchctl bootstrap system '/Library/LaunchDaemons/{label}.plist'"
            )));
        }
        assert!(s.contains("<string>--vmnet-gateway=192.168.107.1</string>"));
        assert!(!s.contains("rm -rf"));
        // Without a source, the installed copy must be there.
        let keep = apply_script(&desired(&[lab()], &[]), None).unwrap();
        assert!(keep.contains("[ -x \"$B\" ]"));
        assert!(!keep.contains("install -o root"));
    }

    #[test]
    fn uninstall_removes_everything() {
        let s = uninstall_script();
        assert!(s.contains("case \"  \" in"), "{s}");
        assert!(s.contains("launchctl bootout \"system/$l\""));
        assert!(s.contains("rm -rf \"$D\""));
        assert!(!s.contains("bootstrap"));
    }

    /// The whole script parses (`sh -n`), with the plists inside it.
    #[test]
    fn scripts_parse() {
        for script in [
            apply_script(
                &desired(&[default_net(), lab()], &["en0", "en1"]),
                Some(Path::new("/x/it's/socket_vmnet")),
            )
            .unwrap(),
            uninstall_script(),
        ] {
            let out = Command::new("/bin/sh")
                .arg("-n")
                .arg("-c")
                .arg(&script)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}\n{script}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    /// Step 2 runs for real in a sandbox folder: only unwanted plists go.
    #[test]
    fn cleanup_loop_keeps_only_wanted() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["shared.default", "shared.lab", "bridged.en0", "bridged.en1"] {
            std::fs::write(dir.path().join(format!("{LABEL_PREFIX}{name}.plist")), "").unwrap();
        }
        std::fs::write(dir.path().join("other.plist"), "").unwrap();
        let script = apply_script(&desired(&[lab()], &["en1"]), None).unwrap();
        let start = script.find("for f in").unwrap();
        let end = script.find("done\n").unwrap() + 5;
        // launchctl is stubbed out; the folders point at the sandbox.
        let sandbox = sh_quote(&dir.path().to_string_lossy());
        let body = format!(
            "set -eu\nlaunchctl() {{ :; }}\nL={sandbox}\n{}",
            script[start..end].replace(&sh_quote(RUN_DIR), &sandbox)
        );
        let out = Command::new("/bin/sh")
            .arg("-c")
            .arg(&body)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let mut left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "dev.jellybean.vmnet.bridged.en1.plist",
                "dev.jellybean.vmnet.shared.lab.plist",
                "other.plist"
            ]
        );
    }

    #[test]
    fn osascript_passes_script_as_an_argument() {
        let args = osascript_args("echo \"hi\"", "Prompt");
        assert_eq!(args[6], "echo \"hi\"");
        assert_eq!(args[7], "Prompt");
        assert!(args[3].contains("with administrator privileges"));
        assert!(is_cancelled("execution error: User canceled. (-128)"));
        assert!(!is_cancelled("execution error: something else (1)"));
    }

    #[test]
    fn installed_daemons_come_from_the_plists() {
        use std::os::unix::net::UnixListener;
        let launchd = tempfile::tempdir().unwrap();
        let run = tempfile::Builder::new()
            .prefix("jbr")
            .tempdir_in("/tmp")
            .unwrap();
        std::fs::write(
            launchd.path().join("dev.jellybean.vmnet.shared.lab.plist"),
            DaemonSpec::Shared(lab()).plist(),
        )
        .unwrap();
        for name in [
            "dev.jellybean.vmnet.bridged.en0.plist",
            "dev.jellybean.vmnet.bridged.bad-name.plist",
            "homebrew.mxcl.socket_vmnet.plist",
        ] {
            std::fs::write(launchd.path().join(name), "").unwrap();
        }
        let _l = UnixListener::bind(run.path().join("dev.jellybean.vmnet.shared.lab")).unwrap();
        let got = installed_in(launchd.path(), run.path());
        assert_eq!(
            got,
            [
                ManagedDaemon {
                    label: "dev.jellybean.vmnet.shared.lab".into(),
                    interface: None,
                    shared: Some(lab()),
                    socket: run.path().join("dev.jellybean.vmnet.shared.lab"),
                    bridge: None,
                    running: true,
                },
                ManagedDaemon {
                    label: "dev.jellybean.vmnet.bridged.en0".into(),
                    interface: Some("en0".into()),
                    shared: None,
                    socket: run.path().join("dev.jellybean.vmnet.bridged.en0"),
                    bridge: None,
                    running: false,
                },
            ]
        );
        let status = VmnetServiceStatus {
            supported: true,
            daemons: got,
            installed_version: None,
            homebrew_binary: None,
            homebrew_version: None,
            brew: None,
            interfaces: vec![],
            linux: None,
        };
        assert_eq!(status.desired(), desired(&[lab()], &["en0"]));
        assert!(installed_in(Path::new("/nonexistent"), run.path()).is_empty());
    }

    #[test]
    fn real_status_runs() {
        let s = status();
        assert_eq!(
            s.supported,
            cfg!(target_os = "macos")
                || (cfg!(target_os = "linux") && !super::super::os::in_flatpak())
        );
        assert_eq!(s.linux.is_some(), cfg!(target_os = "linux"));
        if let Some(v) = &s.homebrew_version {
            assert!(v.chars().next().unwrap().is_ascii_digit(), "{v}");
        }
    }
}
