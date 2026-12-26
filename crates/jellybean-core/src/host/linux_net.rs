//! Shared and Bridged networking on Linux: what to install so they work without Terminal
//! commands (`docs/decisions/linux-networking.md`). Everything here is pure: it builds the
//! systemd units, dnsmasq and nftables files, NetworkManager / systemd-networkd settings, the
//! `qemu-bridge-helper` ACL, and the one script that runs as root through `pkexec`.
//!
//! - A shared network `<name>` is a bridge `jb-<name>` with the host as its gateway, dnsmasq
//!   for DHCP and DNS, and an nftables table that masquerades its subnet. One systemd unit,
//!   `jellybean-net-shared-<name>.service`, makes all of it at boot and takes it down at stop.
//! - A bridged network on port `<if>` is a bridge `jbbr-<if>` the port joins, made by the
//!   network stack that owns the port (NetworkManager or systemd-networkd), plus a small unit
//!   `jellybean-net-bridged-<if>.service` that lets its traffic past Docker's firewall.
//! - VMs join either bridge with `-netdev bridge` (`qemu-bridge-helper`, setuid, allowed
//!   bridges listed in `/etc/qemu/jellybean.conf`).
//!
//! Each unit starts with `# jellybean-…` lines: status reads a network's settings back from
//! them, and the root script finds what to remove by them, so there is no other state file.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;

use super::links::{valid_mac, valid_port_name, Link, LinkKind, BRIDGED_PREFIX, SHARED_PREFIX};
use super::vmnet_service::{check_shared_all, sh_quote, SharedNetworkSpec, VmnetDesired};
use crate::{Error, Result};

/// Where the units go.
pub const UNIT_DIR: &str = "/etc/systemd/system";
/// The prefix of every unit Jellybean installs.
pub const UNIT_PREFIX: &str = "jellybean-net-";
/// dnsmasq and nftables files of the shared networks.
pub const CONF_DIR: &str = "/etc/jellybean/net";
/// systemd-networkd files of the bridged networks (sorted before netplan's `10-netplan-*`).
pub const NETWORKD_DIR: &str = "/etc/systemd/network";
const NETWORKD_PREFIX: &str = "05-jellybean-";
/// NetworkManager connection names: `jellybean-br-<if>` and `jellybean-port-<if>`.
const NM_PREFIX: &str = "jellybean-";
/// qemu-bridge-helper's ACL, and the file of Jellybean's own `allow` lines it includes.
pub const BRIDGE_CONF: &str = "/etc/qemu/bridge.conf";
pub const JELLYBEAN_BRIDGE_CONF: &str = "/etc/qemu/jellybean.conf";
/// Linux interface names are at most 15 bytes: `jb-` leaves 12 for a shared network's name.
pub const MAX_SHARED_NAME_LINUX: usize = 15 - SHARED_PREFIX.len();
/// The group that may run the bridge helper (KVM needs it anyway).
pub const HELPER_GROUP: &str = "kvm";

/// The network stack that owns the host's wired ports; Bridged needs one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum NetStack {
    NetworkManager,
    Networkd,
}

impl NetStack {
    fn tag(self) -> &'static str {
        match self {
            NetStack::NetworkManager => "nm",
            NetStack::Networkd => "networkd",
        }
    }

    fn from_tag(tag: &str) -> Option<NetStack> {
        match tag {
            "nm" => Some(NetStack::NetworkManager),
            "networkd" => Some(NetStack::Networkd),
            _ => None,
        }
    }
}

/// Firewalls that drop forwarded traffic unless told about Jellybean's bridges.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Firewalls {
    /// Docker: FORWARD policy DROP, and `br_netfilter` filters bridged frames too.
    pub docker: bool,
    pub firewalld: bool,
    pub ufw: bool,
}

/// What the plan needs to know about this host (from status, read without root).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinuxHost {
    /// Who owns the wired ports; `None`: Bridged can't be set up.
    pub stack: Option<NetStack>,
    pub firewalls: Firewalls,
    /// `qemu-bridge-helper`, made setuid if it isn't.
    pub helper: PathBuf,
    pub links: Vec<Link>,
}

/// `jb-<name>`: a shared network's bridge.
pub fn shared_bridge(name: &str) -> String {
    format!("{SHARED_PREFIX}{name}")
}

/// `jbbr-<if>`: a bridged network's bridge. A port name over 10 bytes keeps its last 10
/// (`enx0050b6aabbcc` → `jbbr-b6aabbcc`… the MAC part, which is what tells USB adapters apart).
pub fn bridged_bridge(port: &str) -> String {
    let room = 15 - BRIDGED_PREFIX.len();
    let tail = &port[port.len().saturating_sub(room)..];
    format!("{BRIDGED_PREFIX}{tail}")
}

/// The unit of a shared network or a bridged port.
pub fn shared_unit(name: &str) -> String {
    format!("{UNIT_PREFIX}shared-{name}.service")
}

pub fn bridged_unit(port: &str) -> String {
    format!("{UNIT_PREFIX}bridged-{port}.service")
}

/// nftables names can't hold `-`; shared names have no `_`, so this can't collide.
fn nft_table(name: &str) -> String {
    format!("jellybean_{}", name.replace('-', "_"))
}

fn conf_path(name: &str, ext: &str) -> String {
    format!("{CONF_DIR}/shared-{name}.{ext}")
}

/// The shared networks and bridged ports checked for Linux: the macOS rules
/// ([`check_shared_all`]), names short enough for an interface, real wired ports, and bridge
/// names that don't clash.
pub fn check_desired(
    desired: &VmnetDesired,
    host: &LinuxHost,
) -> Result<(Vec<SharedNetworkSpec>, Vec<String>)> {
    check_shared_all(&desired.shared)?;
    for s in &desired.shared {
        if s.name.len() > MAX_SHARED_NAME_LINUX {
            return Err(Error::InvalidConfig(format!(
                "Shared network \"{}\": on Linux a name has at most {MAX_SHARED_NAME_LINUX} characters.",
                s.name
            )));
        }
    }
    let mut shared = desired.shared.clone();
    shared.sort_by(|a, b| a.name.cmp(&b.name));
    let mut bridged = desired.bridged.clone();
    bridged.sort();
    bridged.dedup();
    let mut bridges: Vec<String> = Vec::new();
    for port in &bridged {
        if !valid_port_name(port) {
            return Err(Error::InvalidConfig(format!(
                "\"{port}\" is not a network interface name (like enp3s0)."
            )));
        }
        match host.links.iter().find(|l| &l.name == port) {
            Some(l) if l.kind == LinkKind::Wifi => {
                return Err(Error::InvalidConfig(format!(
                    "{port} is Wi-Fi, which can't be bridged on Linux. Use a Shared network."
                )))
            }
            Some(l) if l.kind == LinkKind::Ethernet => {}
            Some(_) => {
                return Err(Error::InvalidConfig(format!(
                    "{port} is not a wired Ethernet port, so it can't be bridged."
                )))
            }
            None => {
                return Err(Error::InvalidConfig(format!(
                    "There is no network port called {port} on this computer."
                )))
            }
        }
        let b = bridged_bridge(port);
        if bridges.contains(&b) {
            return Err(Error::InvalidConfig(format!(
                "Two ports would share the bridge name {b}: bridge only one of them."
            )));
        }
        bridges.push(b);
    }
    if !bridged.is_empty() && host.stack.is_none() {
        return Err(Error::InvalidConfig(
            "Bridged networking needs NetworkManager or systemd-networkd to manage the \
             wired port, and neither is running."
                .into(),
        ));
    }
    Ok((shared, bridged))
}

fn prefix_len(mask: &str) -> u32 {
    mask.parse::<std::net::Ipv4Addr>()
        .map(|m| u32::from(m).leading_ones())
        .unwrap_or(24)
}

fn first_dhcp(spec: &SharedNetworkSpec) -> String {
    let gw: u32 = spec
        .gateway
        .parse::<std::net::Ipv4Addr>()
        .map(u32::from)
        .unwrap_or(0);
    std::net::Ipv4Addr::from(gw + 1).to_string()
}

/// Docker's `DOCKER-USER` rules for a bridge, as iptables arguments after `-I`/`-D`.
fn docker_rules(bridge: &str) -> [String; 2] {
    [
        format!("DOCKER-USER -i {bridge} -j ACCEPT"),
        format!("DOCKER-USER -o {bridge} -j ACCEPT"),
    ]
}

/// The `ExecStartPre`/`ExecStopPost` lines letting a bridge past Docker (put back at every
/// start: Docker builds its chains again when it starts). `-`: Docker may not be running.
fn docker_exec_lines(bridge: &str, out: &mut String) {
    for r in docker_rules(bridge) {
        let _ = writeln!(out, "ExecStartPre=-iptables -D {r}");
        let _ = writeln!(out, "ExecStartPre=-iptables -I {r}");
    }
}

fn docker_stop_lines(bridge: &str, out: &mut String) {
    for r in docker_rules(bridge) {
        let _ = writeln!(out, "ExecStopPost=-iptables -D {r}");
    }
}

/// The unit of a shared network: bridge, address, NAT table and forwarding at start; dnsmasq
/// in the foreground (systemd restarts it); everything taken down at stop.
pub fn shared_unit_text(spec: &SharedNetworkSpec, firewalls: Firewalls) -> String {
    let n = &spec.name;
    let br = shared_bridge(n);
    let table = nft_table(n);
    let prefix = prefix_len(&spec.mask);
    let mut s = String::new();
    let _ = writeln!(
        s,
        "# jellybean-shared name={n} gateway={} mask={} dhcp_end={}",
        spec.gateway, spec.mask, spec.dhcp_end
    );
    let _ = writeln!(s, "# jellybean-bridge={br}");
    s.push_str("# Made by Jellybean (Preferences → Network). Changes here are overwritten.\n");
    let _ = writeln!(s, "[Unit]\nDescription=Jellybean shared network {n}");
    s.push_str("After=network.target docker.service firewalld.service\n");
    s.push_str("\n[Service]\nType=simple\nStateDirectory=jellybean/net\n");
    let _ = writeln!(s, "ExecStartPre=-ip link del {br}");
    let _ = writeln!(s, "ExecStartPre=ip link add {br} type bridge stp_state 0");
    let _ = writeln!(
        s,
        "ExecStartPre=ip addr add {}/{prefix} dev {br}",
        spec.gateway
    );
    let _ = writeln!(s, "ExecStartPre=ip link set {br} up");
    let _ = writeln!(s, "ExecStartPre=-nft delete table ip {table}");
    let _ = writeln!(s, "ExecStartPre=nft -f {}", conf_path(n, "nft"));
    s.push_str("ExecStartPre=sysctl -q -w net.ipv4.ip_forward=1\n");
    if firewalls.docker {
        docker_exec_lines(&br, &mut s);
    }
    let _ = writeln!(
        s,
        "ExecStart=dnsmasq --keep-in-foreground --conf-file={}",
        conf_path(n, "conf")
    );
    let _ = writeln!(s, "ExecStopPost=-nft delete table ip {table}");
    let _ = writeln!(s, "ExecStopPost=-ip link del {br}");
    if firewalls.docker {
        docker_stop_lines(&br, &mut s);
    }
    s.push_str("Restart=on-failure\nRestartSec=2\n\n[Install]\nWantedBy=multi-user.target\n");
    s
}

/// dnsmasq for one shared network: DHCP and DNS on its bridge only.
pub fn dnsmasq_conf(spec: &SharedNetworkSpec) -> String {
    let n = &spec.name;
    format!(
        "# Made by Jellybean. Shared network {n}.\n\
         interface={br}\n\
         bind-interfaces\n\
         except-interface=lo\n\
         listen-address={gw}\n\
         dhcp-range={first},{end},{mask},12h\n\
         dhcp-option=option:router,{gw}\n\
         dhcp-authoritative\n\
         dhcp-leasefile=/var/lib/jellybean/net/{n}.leases\n\
         pid-file=\n",
        br = shared_bridge(n),
        gw = spec.gateway,
        first = first_dhcp(spec),
        end = spec.dhcp_end,
        mask = spec.mask,
    )
}

/// The NAT table of one shared network: masquerade what leaves its subnet; forward what the
/// guests start and the replies, but nothing the LAN starts (like vmnet's shared mode).
pub fn nft_ruleset(spec: &SharedNetworkSpec) -> String {
    let br = shared_bridge(&spec.name);
    let subnet = format!(
        "{}/{}",
        super::vmnet_service::check_shared(spec)
            .map(|(net, _)| std::net::Ipv4Addr::from(net).to_string())
            .unwrap_or_default(),
        prefix_len(&spec.mask)
    );
    format!(
        "table ip {table} {{\n\
         \tchain postrouting {{\n\
         \t\ttype nat hook postrouting priority srcnat; policy accept;\n\
         \t\tip saddr {subnet} ip daddr != {subnet} masquerade\n\
         \t}}\n\
         \tchain forward {{\n\
         \t\ttype filter hook forward priority filter; policy accept;\n\
         \t\tiifname \"{br}\" accept\n\
         \t\toifname \"{br}\" ct state established,related accept\n\
         \t\toifname \"{br}\" drop\n\
         \t}}\n\
         }}\n",
        table = nft_table(&spec.name),
    )
}

/// The small unit of a bridged port: records the port, stack and bridge, and keeps Docker's
/// firewall from dropping the bridge's frames.
pub fn bridged_unit_text(port: &str, stack: NetStack, firewalls: Firewalls) -> String {
    let br = bridged_bridge(port);
    let mut s = String::new();
    let _ = writeln!(s, "# jellybean-bridged port={port} stack={}", stack.tag());
    let _ = writeln!(s, "# jellybean-bridge={br}");
    s.push_str("# Made by Jellybean (Preferences → Network). Changes here are overwritten.\n");
    let _ = writeln!(s, "[Unit]\nDescription=Jellybean bridged network on {port}");
    s.push_str("After=network.target docker.service\n");
    s.push_str("\n[Service]\nType=oneshot\nRemainAfterExit=yes\n");
    if firewalls.docker {
        docker_exec_lines(&br, &mut s);
    }
    s.push_str("ExecStart=true\n");
    if firewalls.docker {
        docker_stop_lines(&br, &mut s);
    }
    s.push_str("\n[Install]\nWantedBy=multi-user.target\n");
    s
}

/// systemd-networkd files for a bridged port, `(file name, text)`: the bridge (with the
/// port's MAC, so the host keeps its DHCP lease), the port joining it, and DHCP on the bridge.
pub fn networkd_files(port: &str, mac: Option<&str>) -> Vec<(String, String)> {
    let br = bridged_bridge(port);
    let mac_line = mac
        .filter(|m| valid_mac(m))
        .map(|m| format!("MACAddress={m}\n"))
        .unwrap_or_default();
    let head = "# Made by Jellybean (Preferences → Network).\n";
    vec![
        (
            format!("{NETWORKD_PREFIX}br-{port}.netdev"),
            format!("{head}[NetDev]\nName={br}\nKind=bridge\n{mac_line}\n[Bridge]\nSTP=no\n"),
        ),
        (
            format!("{NETWORKD_PREFIX}port-{port}.network"),
            format!("{head}[Match]\nName={port}\n\n[Network]\nBridge={br}\n"),
        ),
        (
            format!("{NETWORKD_PREFIX}br-{port}.network"),
            format!(
                "{head}[Match]\nName={br}\n\n[Network]\nDHCP=yes\nIPv6AcceptRA=yes\n\n[Link]\nRequiredForOnline=routable\n"
            ),
        ),
    ]
}

/// `nmcli` argument lists that make a bridged port's two connections. The port connection
/// outranks the port's own (`autoconnect-priority`), so NetworkManager picks it at boot; the
/// original connection is left as it was, ready for when the bridge is removed.
pub fn nm_add_commands(port: &str, mac: Option<&str>) -> Vec<Vec<String>> {
    let br = bridged_bridge(port);
    let mut bridge: Vec<String> = [
        "connection",
        "add",
        "type",
        "bridge",
        "con-name",
        &format!("{NM_PREFIX}br-{port}"),
        "ifname",
        &br,
        "bridge.stp",
        "no",
        "ipv4.method",
        "auto",
        "ipv6.method",
        "auto",
        "connection.autoconnect",
        "yes",
        "connection.autoconnect-priority",
        "100",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if let Some(m) = mac.filter(|m| valid_mac(m)) {
        bridge.push("bridge.mac-address".into());
        bridge.push(m.into());
    }
    let port_conn: Vec<String> = [
        "connection",
        "add",
        "type",
        "ethernet",
        "con-name",
        &format!("{NM_PREFIX}port-{port}"),
        "ifname",
        port,
        "connection.master",
        &br,
        "connection.slave-type",
        "bridge",
        "connection.autoconnect",
        "yes",
        "connection.autoconnect-priority",
        "100",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let up = vec![
        "connection".into(),
        "up".into(),
        format!("{NM_PREFIX}port-{port}"),
    ];
    vec![bridge, port_conn, up]
}

/// The end marker of the files written with here-documents; none of them contains it.
const EOF_MARK: &str = "JELLYBEAN_FILE_END";

fn write_file(s: &mut String, path: &str, mode: &str, text: &str) {
    let q = sh_quote(path);
    let _ = write!(s, "cat > {q} <<'{EOF_MARK}'\n{text}{EOF_MARK}\n");
    let _ = writeln!(s, "chown root:root {q}; chmod {mode} {q}");
}

/// Like [`write_file`], but leaves the file alone when it already holds `text`, and sets the
/// shell variable `flag` when it changed (so only that network's unit is restarted).
fn put_file(s: &mut String, path: &str, mode: &str, text: &str, flag: &str) {
    let q = sh_quote(path);
    let _ = write!(
        s,
        "if jb_put {q} {mode} <<'{EOF_MARK}'\n{text}{EOF_MARK}\nthen {flag}=1; fi\n"
    );
}

/// `jb_put <path> <mode>`: stdin into `<path>` unless it holds that already; true when it
/// changed. The new text goes to a temp file first, so a half-written file is never used.
const PUT_FUNCTION: &str = r#"jb_put() {
  t="$1.jbnew"; cat > "$t"; chown root:root "$t"; chmod "$2" "$t"
  if [ -e "$1" ] && cmp -s "$t" "$1"; then rm -f "$t"; return 1; fi
  mv -f "$t" "$1"
}
"#;

fn argv_line(program: &str, args: &[String]) -> String {
    let mut line = program.to_owned();
    for a in args {
        line.push(' ');
        line.push_str(&sh_quote(a));
    }
    line
}

/// Shell functions the script calls on every network it removes, by its unit file: stop the
/// unit, then delete its files, firewall entries and (for a bridged port) the bridge.
const REMOVE_FUNCTIONS: &str = r#"jb_field() { sed -n "s/^# jellybean-[a-z]* .*$1=\([^ ]*\).*/\1/p" "$2" | head -n 1; }
jb_fw_remove() {
  if command -v firewall-cmd >/dev/null 2>&1 && firewall-cmd --state >/dev/null 2>&1; then
    firewall-cmd --permanent --zone=trusted --remove-interface="$1" >/dev/null 2>&1 || true
    JB_FW_RELOAD=1
  fi
  if command -v ufw >/dev/null 2>&1; then
    ufw delete allow in on "$1" >/dev/null 2>&1 || true
    ufw route delete allow in on "$1" >/dev/null 2>&1 || true
    ufw route delete allow out on "$1" >/dev/null 2>&1 || true
  fi
}
jb_remove() {
  f="$1"; u=$(basename "$f")
  b=$(sed -n 's/^# jellybean-bridge=//p' "$f" | head -n 1)
  systemctl disable --now "$u" >/dev/null 2>&1 || true
  case "$u" in
    jellybean-net-shared-*)
      n=$(jb_field name "$f")
      rm -f "/etc/jellybean/net/shared-$n.conf" "/etc/jellybean/net/shared-$n.nft" "/var/lib/jellybean/net/$n.leases" ;;
    jellybean-net-bridged-*)
      p=$(jb_field port "$f")
      case "$(jb_field stack "$f")" in
        nm)
          nmcli connection delete "jellybean-port-$p" >/dev/null 2>&1 || true
          nmcli connection delete "jellybean-br-$p" >/dev/null 2>&1 || true
          nmcli device connect "$p" >/dev/null 2>&1 || true ;;
        networkd)
          rm -f "/etc/systemd/network/05-jellybean-br-$p.netdev" "/etc/systemd/network/05-jellybean-port-$p.network" "/etc/systemd/network/05-jellybean-br-$p.network"
          [ -n "$b" ] && ip link del "$b" >/dev/null 2>&1 || true
          JB_NETWORKD_RELOAD="$JB_NETWORKD_RELOAD $p" ;;
      esac ;;
  esac
  [ -n "$b" ] && jb_fw_remove "$b"
  rm -f "$f"
}
"#;

/// The helper made setuid root, runnable by the `kvm` group: through `dpkg-statoverride` on
/// Debian (kept across upgrades), else chown/chmod. Left alone when it's setuid already.
fn helper_fix(helper: &Path) -> String {
    let h = sh_quote(&helper.to_string_lossy());
    format!(
        "H={h}\n\
         if [ ! -u \"$H\" ]; then\n\
         \x20 G={HELPER_GROUP}; M=4750; getent group \"$G\" >/dev/null || {{ G=root; M=4755; }}\n\
         \x20 if command -v dpkg-statoverride >/dev/null 2>&1 && dpkg -S \"$H\" >/dev/null 2>&1; then\n\
         \x20   dpkg-statoverride --list \"$H\" >/dev/null 2>&1 && dpkg-statoverride --remove \"$H\" >/dev/null\n\
         \x20   dpkg-statoverride --update --add root \"$G\" \"$M\" \"$H\"\n\
         \x20 else\n\
         \x20   chown root:\"$G\" \"$H\"; chmod \"$M\" \"$H\"\n\
         \x20 fi\n\
         fi\n"
    )
}

/// Undo [`helper_fix`]: only Jellybean's own override (owner root, group kvm, 4750).
fn helper_undo(helper: &Path) -> String {
    let h = sh_quote(&helper.to_string_lossy());
    format!(
        "H={h}\n\
         if command -v dpkg-statoverride >/dev/null 2>&1 && dpkg-statoverride --list \"$H\" 2>/dev/null | grep -q '^root {HELPER_GROUP} 4750 '; then\n\
         \x20 dpkg-statoverride --remove \"$H\"; chown root:root \"$H\"; chmod 0755 \"$H\"\n\
         elif [ \"$(stat -c %U:%G:%a \"$H\" 2>/dev/null)\" = root:{HELPER_GROUP}:4750 ]; then\n\
         \x20 chown root:root \"$H\"; chmod 0755 \"$H\"\n\
         fi\n"
    )
}

/// The script that makes this host's networks match `desired`, run as root by `/bin/sh`
/// (through `pkexec`). Networks no longer wanted are removed first; with nothing wanted it
/// removes everything Jellybean installed (and, with `undo_helper`, the helper's setuid bit).
/// A bridged port that is already set up is left untouched, so re-applying doesn't drop the
/// host's connection.
pub fn apply_script(desired: &VmnetDesired, host: &LinuxHost, undo_helper: bool) -> Result<String> {
    let (shared, bridged) = check_desired(desired, host)?;
    let mut keep: Vec<String> = shared.iter().map(|s| shared_unit(&s.name)).collect();
    keep.extend(bridged.iter().map(|p| bridged_unit(p)));
    let nothing = keep.is_empty();
    let mut s = String::from("set -eu\nJB_FW_RELOAD=; JB_NETWORKD_RELOAD=\n");
    s.push_str(REMOVE_FUNCTIONS);
    s.push_str(PUT_FUNCTION);
    // One "files changed" flag per kept unit: J0, J1, … in `keep` order.
    let flag = |unit: &str| format!("J{}", keep.iter().position(|u| u == unit).unwrap_or(0));
    for i in 0..keep.len() {
        let _ = writeln!(s, "J{i}=");
    }
    // 1. Networks that are no longer wanted.
    let _ = writeln!(s, "for f in {UNIT_DIR}/{UNIT_PREFIX}*.service; do");
    s.push_str("  [ -e \"$f\" ] || continue\n");
    let _ = writeln!(
        s,
        "  case \" {} \" in *\" $(basename \"$f\") \"*) continue ;; esac",
        keep.join(" ")
    );
    s.push_str("  jb_remove \"$f\"\ndone\n");
    s.push_str(
        "if [ -n \"$JB_NETWORKD_RELOAD\" ]; then networkctl reload; for p in $JB_NETWORKD_RELOAD; do networkctl reconfigure \"$p\" || true; done; fi\n",
    );
    // 2. The bridge helper and its ACL.
    if nothing {
        let _ = writeln!(s, "rm -f {}", sh_quote(JELLYBEAN_BRIDGE_CONF));
        let _ = writeln!(
            s,
            "[ -f {c} ] && sed -i '\\|^include {JELLYBEAN_BRIDGE_CONF}$|d' {c}",
            c = sh_quote(BRIDGE_CONF)
        );
        let _ = writeln!(
            s,
            "[ -f {c} ] && [ ! -s {c} ] && rm -f {c}",
            c = sh_quote(BRIDGE_CONF)
        );
        let _ = writeln!(s, "rm -rf {}", sh_quote(CONF_DIR));
        s.push_str("rmdir /etc/jellybean 2>/dev/null || true\n");
        if undo_helper {
            s.push_str(&helper_undo(&host.helper));
        }
    } else {
        s.push_str(&helper_fix(&host.helper));
        let mut allow = String::from("# Made by Jellybean (Preferences → Network).\n");
        for sp in &shared {
            let _ = writeln!(allow, "allow {}", shared_bridge(&sp.name));
        }
        for p in &bridged {
            let _ = writeln!(allow, "allow {}", bridged_bridge(p));
        }
        s.push_str("install -d -m 0755 /etc/qemu\n");
        write_file(&mut s, JELLYBEAN_BRIDGE_CONF, "0644", &allow);
        let c = sh_quote(BRIDGE_CONF);
        let _ = writeln!(
            s,
            "[ -e {c} ] || {{ : > {c}; chmod 0644 {c}; }}\n\
             grep -qxF 'include {JELLYBEAN_BRIDGE_CONF}' {c} || echo 'include {JELLYBEAN_BRIDGE_CONF}' >> {c}"
        );
    }
    // 3. Shared networks: their files, each flagging its unit for a restart when it changed.
    if !shared.is_empty() {
        let _ = writeln!(s, "install -d -m 0755 {}", sh_quote(CONF_DIR));
    }
    for sp in &shared {
        let unit = shared_unit(&sp.name);
        let f = flag(&unit);
        put_file(
            &mut s,
            &conf_path(&sp.name, "conf"),
            "0644",
            &dnsmasq_conf(sp),
            &f,
        );
        put_file(
            &mut s,
            &conf_path(&sp.name, "nft"),
            "0644",
            &nft_ruleset(sp),
            &f,
        );
        put_file(
            &mut s,
            &format!("{UNIT_DIR}/{unit}"),
            "0644",
            &shared_unit_text(sp, host.firewalls),
            &f,
        );
    }
    // 4. Bridged ports: the stack's settings, only when the port isn't bridged yet.
    let mut networkd_ports: Vec<&str> = Vec::new();
    for p in &bridged {
        let stack = host.stack.expect("checked");
        let mac = host
            .links
            .iter()
            .find(|l| &l.name == p)
            .and_then(|l| l.mac.as_deref());
        let unit = format!("{UNIT_DIR}/{}", bridged_unit(p));
        let _ = writeln!(s, "if [ ! -e {} ]; then", sh_quote(&unit));
        match stack {
            NetStack::NetworkManager => {
                // Leftovers of an apply that stopped half-way: NetworkManager allows two
                // connections with one name, so they go before adding.
                for c in ["port", "br"] {
                    let _ = writeln!(
                        s,
                        "  nmcli connection delete {} >/dev/null 2>&1 || true",
                        sh_quote(&format!("{NM_PREFIX}{c}-{p}"))
                    );
                }
                for cmd in nm_add_commands(p, mac) {
                    let _ = writeln!(s, "  {}", argv_line("nmcli", &cmd));
                }
            }
            NetStack::Networkd => {
                let _ = writeln!(s, "  install -d -m 0755 {NETWORKD_DIR}");
                for (name, text) in networkd_files(p, mac) {
                    let mut inner = String::new();
                    write_file(&mut inner, &format!("{NETWORKD_DIR}/{name}"), "0644", &text);
                    s.push_str(&inner);
                }
                networkd_ports.push(p);
            }
        }
        s.push_str("fi\n");
        put_file(
            &mut s,
            &unit,
            "0644",
            &bridged_unit_text(p, stack, host.firewalls),
            &flag(&bridged_unit(p)),
        );
    }
    if !networkd_ports.is_empty() {
        s.push_str("networkctl reload\n");
        for p in &networkd_ports {
            let _ = writeln!(s, "networkctl reconfigure {} || true", sh_quote(p));
        }
    }
    // 5. Firewalls other than Docker's (Docker's rules are in the units).
    let bridges: Vec<String> = shared
        .iter()
        .map(|sp| shared_bridge(&sp.name))
        .chain(bridged.iter().map(|p| bridged_bridge(p)))
        .collect();
    for b in &bridges {
        if host.firewalls.firewalld {
            let _ = writeln!(
                s,
                "firewall-cmd --permanent --zone=trusted --add-interface={b} >/dev/null; JB_FW_RELOAD=1"
            );
        }
        if host.firewalls.ufw {
            let _ = writeln!(
                s,
                "ufw allow in on {b} >/dev/null; ufw route allow in on {b} >/dev/null; ufw route allow out on {b} >/dev/null"
            );
        }
    }
    s.push_str("if [ -n \"$JB_FW_RELOAD\" ]; then firewall-cmd --reload >/dev/null; fi\n");
    // 6. Units: loaded and enabled for boot. Restarted only when their files changed: a
    // shared network's restart makes its bridge again, which cuts off the VMs on it.
    s.push_str("systemctl daemon-reload\n");
    for (i, u) in keep.iter().enumerate() {
        let _ = writeln!(s, "systemctl enable {u} >/dev/null 2>&1");
        let _ = writeln!(
            s,
            "if [ -n \"$J{i}\" ]; then systemctl restart {u}; else systemctl start {u}; fi"
        );
    }
    Ok(s)
}

/// The script that removes every network Jellybean installed on this host.
pub fn uninstall_script(helper: &Path, undo_helper: bool) -> String {
    let host = LinuxHost {
        stack: None,
        firewalls: Firewalls::default(),
        helper: helper.to_owned(),
        links: Vec::new(),
    };
    apply_script(&VmnetDesired::default(), &host, undo_helper).expect("nothing to validate")
}

/// A network installed on this host, read back from its unit file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstalledNet {
    Shared(SharedNetworkSpec),
    Bridged {
        port: String,
        stack: Option<NetStack>,
    },
}

/// Reads a unit's `# jellybean-…` header; `None` for a file that isn't one of Jellybean's.
pub fn parse_unit(text: &str) -> Option<InstalledNet> {
    let head = text.lines().next()?;
    let field = |key: &str| {
        head.split_whitespace()
            .find_map(|w| w.strip_prefix(key)?.strip_prefix('='))
            .map(str::to_owned)
    };
    if head.starts_with("# jellybean-shared ") {
        return Some(InstalledNet::Shared(SharedNetworkSpec {
            name: field("name")?,
            gateway: field("gateway").unwrap_or_default(),
            mask: field("mask").unwrap_or_default(),
            dhcp_end: field("dhcp_end").unwrap_or_default(),
        }));
    }
    if head.starts_with("# jellybean-bridged ") {
        return Some(InstalledNet::Bridged {
            port: field("port")?,
            stack: field("stack").as_deref().and_then(NetStack::from_tag),
        });
    }
    None
}

/// Jellybean's networks on this host as [`super::vmnet_service::ManagedDaemon`]s (the shape
/// Preferences → Network shows on both systems): label = unit name, `running` = the unit
/// is active, `socket` = the unit file.
pub fn managed_daemons(unit_dir: &Path) -> Vec<super::vmnet_service::ManagedDaemon> {
    let installed = installed_in(unit_dir);
    let units: Vec<String> = installed.iter().map(|(u, _)| u.clone()).collect();
    let active = active_units(&units);
    installed
        .into_iter()
        .zip(active)
        .map(|((unit, net), running)| {
            let (interface, shared, bridge) = match net {
                InstalledNet::Shared(spec) => {
                    let b = shared_bridge(&spec.name);
                    (None, Some(spec), b)
                }
                InstalledNet::Bridged { port, .. } => {
                    let b = bridged_bridge(&port);
                    (Some(port), None, b)
                }
            };
            super::vmnet_service::ManagedDaemon {
                socket: unit_dir.join(&unit),
                label: unit,
                interface,
                shared,
                bridge: Some(bridge),
                running,
            }
        })
        .collect()
}

/// The networks whose units are in `unit_dir`, shared first, by name.
pub fn installed_in(unit_dir: &Path) -> Vec<(String, InstalledNet)> {
    let mut out: Vec<(String, InstalledNet)> = std::fs::read_dir(unit_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !(name.starts_with(UNIT_PREFIX) && name.ends_with(".service")) {
                return None;
            }
            let net = parse_unit(&std::fs::read_to_string(e.path()).ok()?)?;
            Some((name, net))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// What Preferences → Network needs to know on Linux, read without root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct LinuxNetStatus {
    /// Inside the Flatpak: Shared and Bridged can't be set up from the sandbox.
    pub flatpak: bool,
    /// `pkexec`, for the one password prompt; `None`: it must be installed first.
    pub pkexec: Option<PathBuf>,
    /// dnsmasq, which shared networks need.
    pub dnsmasq: Option<PathBuf>,
    /// `qemu-bridge-helper`, which every VM uses to join a bridge.
    pub helper: Option<PathBuf>,
    /// The helper is setuid root (else the next apply makes it so).
    pub helper_setuid: bool,
    /// This process may run the helper once it's set up: it's in the [`HELPER_GROUP`], or the
    /// helper is already runnable by everyone (Fedora ships it 4755). VMs can't join a bridge
    /// otherwise; joining the group takes a new login.
    pub helper_runnable: bool,
    /// Who owns the wired ports (Bridged needs one).
    pub stack: Option<NetStack>,
    pub firewalls: Firewalls,
    /// The bridges qemu-bridge-helper lets VMs join (`allow` lines in `bridge.conf` and the
    /// files it includes).
    pub allowed_bridges: Vec<String>,
    /// The commands that install what's missing, for this distribution (`sudo apt install …`).
    pub install_hint: Option<String>,
}

impl LinuxNetStatus {
    /// The [`LinuxHost`] an apply needs, with this host's interfaces.
    pub fn host(&self, links: Vec<Link>) -> Result<LinuxHost> {
        let helper = self.helper.clone().ok_or_else(|| {
            Error::NotFound(
                "qemu-bridge-helper was not found. It comes with QEMU (Debian and Ubuntu: \
                 qemu-system-common)."
                    .into(),
            )
        })?;
        Ok(LinuxHost {
            stack: self.stack,
            firewalls: self.firewalls,
            helper,
            links,
        })
    }
}

const PKEXEC: [&str; 2] = ["/usr/bin/pkexec", "/bin/pkexec"];
const DNSMASQ: [&str; 3] = ["/usr/sbin/dnsmasq", "/usr/bin/dnsmasq", "/sbin/dnsmasq"];
const SYSTEMCTL: [&str; 2] = ["/usr/bin/systemctl", "/bin/systemctl"];

fn first(paths: &[&str]) -> Option<PathBuf> {
    paths.iter().map(PathBuf::from).find(|p| p.is_file())
}

/// `systemctl is-active a b c`: one line per unit, `active` or not.
pub fn active_units(units: &[String]) -> Vec<bool> {
    let Some(systemctl) = first(&SYSTEMCTL) else {
        return vec![false; units.len()];
    };
    if units.is_empty() {
        return Vec::new();
    }
    // is-active exits non-zero when any unit isn't active, so stdout is read either way.
    let out = std::process::Command::new(systemctl)
        .arg("is-active")
        .args(units)
        .output();
    let text = out
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    parse_is_active(&text, units.len())
}

/// `systemctl is-active` output → one bool per unit asked about.
pub fn parse_is_active(text: &str, n: usize) -> Vec<bool> {
    let mut v: Vec<bool> = text.lines().map(|l| l.trim() == "active").collect();
    v.resize(n, false);
    v
}

/// The stack that owns the wired ports: NetworkManager when it runs, else systemd-networkd.
pub fn pick_stack(networkmanager: bool, networkd: bool) -> Option<NetStack> {
    if networkmanager {
        Some(NetStack::NetworkManager)
    } else if networkd {
        Some(NetStack::Networkd)
    } else {
        None
    }
}

/// `ENABLED=yes` in `/etc/ufw/ufw.conf` (readable by everyone).
pub fn ufw_enabled(conf: &str) -> bool {
    conf.lines()
        .any(|l| l.trim().trim_matches('"') == "ENABLED=yes" || l.trim() == "ENABLED=\"yes\"")
}

/// The bridges an ACL file allows, following `include` lines (one level deep is all QEMU's
/// files ever use; a loop is cut by `depth`).
pub fn allowed_bridges(
    path: &Path,
    read: &dyn Fn(&Path) -> Option<String>,
    depth: u8,
) -> Vec<String> {
    let Some(text) = read(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        match (words.next(), words.next()) {
            (Some("allow"), Some(b)) => out.push(b.to_owned()),
            (Some("include"), Some(f)) if depth > 0 => {
                out.extend(allowed_bridges(Path::new(f), read, depth - 1))
            }
            _ => {}
        }
    }
    out
}

/// The packages missing for Shared/Bridged, as one install command for this distribution.
pub fn install_hint(
    family: Option<super::LinuxFamily>,
    pkexec: bool,
    dnsmasq: bool,
    helper: bool,
) -> Option<String> {
    use super::LinuxFamily::*;
    let mut pkgs: Vec<&str> = Vec::new();
    match family {
        Some(Debian) => {
            if !pkexec {
                pkgs.push("pkexec");
            }
            if !dnsmasq {
                pkgs.push("dnsmasq-base");
            }
            if !helper {
                pkgs.push("qemu-system-common");
            }
        }
        Some(Fedora) | Some(Arch) | None => {
            if !pkexec {
                pkgs.push("polkit");
            }
            if !dnsmasq {
                pkgs.push("dnsmasq");
            }
            if !helper {
                pkgs.push(if family == Some(Fedora) {
                    "qemu-common"
                } else {
                    "qemu-base"
                });
            }
        }
    }
    if pkgs.is_empty() {
        return None;
    }
    let list = pkgs.join(" ");
    Some(match family {
        Some(Debian) => format!("sudo apt install {list}"),
        Some(Fedora) => format!("sudo dnf install {list}"),
        Some(Arch) => format!("sudo pacman -S {list}"),
        None => format!("Install: {list}"),
    })
}

/// The names in `id -nG` output.
pub fn parse_groups(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

/// Whether this process can run the helper: everyone can when it's setuid and world-executable;
/// else only members of [`HELPER_GROUP`] (Jellybean's 4750 root:kvm), or root.
pub fn helper_runnable(world_exec_setuid: bool, groups: &[String], root: bool) -> bool {
    root || world_exec_setuid || groups.iter().any(|g| g == HELPER_GROUP)
}

fn world_exec_setuid(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path)
            .map(|m| m.uid() == 0 && m.mode() & 0o4001 == 0o4001)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

fn is_setuid_root(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path)
            .map(|m| m.uid() == 0 && m.mode() & 0o4000 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

/// Reads this host's state. Runs `systemctl is-active` once; everything else is files.
pub fn status() -> LinuxNetStatus {
    let pkexec = first(&PKEXEC);
    let dnsmasq = first(&DNSMASQ);
    let helper = super::binaries::find_bridge_helper(&super::binaries::BRIDGE_HELPER_DIRS);
    let services: Vec<String> = ["NetworkManager", "systemd-networkd", "docker", "firewalld"]
        .iter()
        .map(|s| format!("{s}.service"))
        .collect();
    let active = active_units(&services);
    let family = super::os::linux_family();
    let id = |args: &[&str]| {
        first(&["/usr/bin/id", "/bin/id"])
            .and_then(|id| super::run::run_capture(&id, args).ok())
            .unwrap_or_default()
    };
    let groups = parse_groups(&id(&["-nG"]));
    let root = id(&["-u"]).trim() == "0";
    LinuxNetStatus {
        helper_runnable: helper_runnable(
            helper.as_deref().is_some_and(world_exec_setuid),
            &groups,
            root,
        ),
        flatpak: super::os::in_flatpak(),
        install_hint: install_hint(
            family,
            pkexec.is_some(),
            dnsmasq.is_some(),
            helper.is_some(),
        ),
        helper_setuid: helper.as_deref().is_some_and(is_setuid_root),
        stack: pick_stack(active[0], active[1]),
        firewalls: Firewalls {
            docker: active[2],
            firewalld: active[3],
            ufw: std::fs::read_to_string("/etc/ufw/ufw.conf")
                .map(|c| ufw_enabled(&c))
                .unwrap_or(false),
        },
        allowed_bridges: {
            let mut b = allowed_bridges(
                Path::new(BRIDGE_CONF),
                &|p| std::fs::read_to_string(p).ok(),
                2,
            );
            b.sort();
            b.dedup();
            b
        },
        pkexec,
        dnsmasq,
        helper,
    }
}

/// pkexec's arguments: `/bin/sh -c <script> jellybean-net`. The script is one argument (no
/// file anybody could swap); `jellybean-net` is `$0`, shown in errors.
pub fn pkexec_args(script: &str) -> Vec<String> {
    vec![
        "/bin/sh".into(),
        "-c".into(),
        script.into(),
        "jellybean-net".into(),
    ]
}

/// How a pkexec run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PkexecOutcome {
    Done,
    /// The user closed the password dialog: nothing changed.
    Cancelled,
    /// polkit said no (wrong password three times, not an administrator, or no agent to ask).
    NotAuthorized(String),
    /// The script failed; its stderr.
    Failed(String),
}

/// Reads pkexec's exit code and stderr. pkexec itself exits 126 when the dialog is
/// dismissed and 127 when not authorised, and says so on stderr ("Error executing command as
/// another user: …"); a script that fails with 126/127 (`not found`) says something else.
pub fn pkexec_outcome(code: Option<i32>, stderr: &str) -> PkexecOutcome {
    let from_pkexec = stderr.contains("Error executing command as another user");
    match code {
        Some(0) => PkexecOutcome::Done,
        Some(126) if from_pkexec || stderr.trim().is_empty() => PkexecOutcome::Cancelled,
        Some(127) if from_pkexec => {
            let why = if stderr.contains("No authentication agent") {
                "No password dialog is available (no polkit authentication agent is running). \
                 Log in to a desktop session and try again."
            } else {
                "The password was not accepted, or this account may not change the network setup."
            };
            PkexecOutcome::NotAuthorized(why.into())
        }
        _ => PkexecOutcome::Failed(stderr.trim().to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, gw: &str, mask: &str, end: &str) -> SharedNetworkSpec {
        SharedNetworkSpec {
            name: name.into(),
            gateway: gw.into(),
            mask: mask.into(),
            dhcp_end: end.into(),
        }
    }

    fn eth(name: &str, mac: &str) -> Link {
        Link {
            name: name.into(),
            kind: LinkKind::Ethernet,
            up: true,
            master: None,
            ipv4: None,
            mac: Some(mac.into()),
        }
    }

    fn host(stack: Option<NetStack>, docker: bool) -> LinuxHost {
        let mut wifi = eth("wlp2s0", "fc:b2:14:e1:89:68");
        wifi.kind = LinkKind::Wifi;
        LinuxHost {
            stack,
            firewalls: Firewalls {
                docker,
                ..Firewalls::default()
            },
            helper: "/usr/lib/qemu/qemu-bridge-helper".into(),
            links: vec![
                eth("enp3s0", "bc:24:11:74:a5:db"),
                eth("enx0050b6aabbcc", "00:50:b6:aa:bb:cc"),
                eth("enx1150b6aabbcc", "11:50:b6:aa:bb:cc"),
                wifi,
            ],
        }
    }

    fn desired(shared: Vec<SharedNetworkSpec>, bridged: &[&str]) -> VmnetDesired {
        VmnetDesired {
            shared,
            bridged: bridged.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn default_net() -> SharedNetworkSpec {
        SharedNetworkSpec::default_network()
    }

    #[test]
    fn bridge_names_fit_in_15_bytes() {
        assert_eq!(shared_bridge("default"), "jb-default");
        assert_eq!(bridged_bridge("enp3s0"), "jbbr-enp3s0");
        assert_eq!(bridged_bridge("enx0050b6aabbcc"), "jbbr-50b6aabbcc");
        assert!(bridged_bridge("enx0050b6aabbcc").len() <= 15);
        assert_eq!(nft_table("my-lab"), "jellybean_my_lab");
    }

    #[test]
    fn shared_unit_golden() {
        let got = shared_unit_text(
            &default_net(),
            Firewalls {
                docker: true,
                ..Default::default()
            },
        );
        assert_eq!(
            got,
            "# jellybean-shared name=default gateway=192.168.107.1 mask=255.255.255.0 dhcp_end=192.168.107.254
# jellybean-bridge=jb-default
# Made by Jellybean (Preferences → Network). Changes here are overwritten.
[Unit]
Description=Jellybean shared network default
After=network.target docker.service firewalld.service

[Service]
Type=simple
StateDirectory=jellybean/net
ExecStartPre=-ip link del jb-default
ExecStartPre=ip link add jb-default type bridge stp_state 0
ExecStartPre=ip addr add 192.168.107.1/24 dev jb-default
ExecStartPre=ip link set jb-default up
ExecStartPre=-nft delete table ip jellybean_default
ExecStartPre=nft -f /etc/jellybean/net/shared-default.nft
ExecStartPre=sysctl -q -w net.ipv4.ip_forward=1
ExecStartPre=-iptables -D DOCKER-USER -i jb-default -j ACCEPT
ExecStartPre=-iptables -I DOCKER-USER -i jb-default -j ACCEPT
ExecStartPre=-iptables -D DOCKER-USER -o jb-default -j ACCEPT
ExecStartPre=-iptables -I DOCKER-USER -o jb-default -j ACCEPT
ExecStart=dnsmasq --keep-in-foreground --conf-file=/etc/jellybean/net/shared-default.conf
ExecStopPost=-nft delete table ip jellybean_default
ExecStopPost=-ip link del jb-default
ExecStopPost=-iptables -D DOCKER-USER -i jb-default -j ACCEPT
ExecStopPost=-iptables -D DOCKER-USER -o jb-default -j ACCEPT
Restart=on-failure
RestartSec=2

[Install]
WantedBy=multi-user.target
"
        );
        assert!(!shared_unit_text(&default_net(), Firewalls::default()).contains("iptables"));
    }

    #[test]
    fn dnsmasq_and_nft_golden() {
        let lab = spec("lab", "10.20.0.1", "255.255.0.0", "10.20.0.200");
        assert_eq!(
            dnsmasq_conf(&lab),
            "# Made by Jellybean. Shared network lab.
interface=jb-lab
bind-interfaces
except-interface=lo
listen-address=10.20.0.1
dhcp-range=10.20.0.2,10.20.0.200,255.255.0.0,12h
dhcp-option=option:router,10.20.0.1
dhcp-authoritative
dhcp-leasefile=/var/lib/jellybean/net/lab.leases
pid-file=
"
        );
        assert_eq!(
            nft_ruleset(&lab),
            "table ip jellybean_lab {
\tchain postrouting {
\t\ttype nat hook postrouting priority srcnat; policy accept;
\t\tip saddr 10.20.0.0/16 ip daddr != 10.20.0.0/16 masquerade
\t}
\tchain forward {
\t\ttype filter hook forward priority filter; policy accept;
\t\tiifname \"jb-lab\" accept
\t\toifname \"jb-lab\" ct state established,related accept
\t\toifname \"jb-lab\" drop
\t}
}
"
        );
    }

    #[test]
    fn networkd_and_nm_settings() {
        let files = networkd_files("enp3s0", Some("bc:24:11:74:a5:db"));
        let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "05-jellybean-br-enp3s0.netdev",
                "05-jellybean-port-enp3s0.network",
                "05-jellybean-br-enp3s0.network"
            ]
        );
        assert!(files[0]
            .1
            .contains("Name=jbbr-enp3s0\nKind=bridge\nMACAddress=bc:24:11:74:a5:db\n"));
        assert!(files[1]
            .1
            .contains("[Match]\nName=enp3s0\n\n[Network]\nBridge=jbbr-enp3s0\n"));
        assert!(files[2]
            .1
            .contains("Name=jbbr-enp3s0\n\n[Network]\nDHCP=yes"));
        // A bad MAC is left out, not written into the file.
        assert!(!networkd_files("enp3s0", Some("x\ny"))[0]
            .1
            .contains("MACAddress"));

        let nm = nm_add_commands("enp3s0", Some("bc:24:11:74:a5:db"));
        assert_eq!(nm.len(), 3);
        assert_eq!(
            &nm[0][..6],
            [
                "connection",
                "add",
                "type",
                "bridge",
                "con-name",
                "jellybean-br-enp3s0"
            ]
        );
        assert!(nm[0].ends_with(&["bridge.mac-address".into(), "bc:24:11:74:a5:db".into()]));
        assert!(nm[1]
            .windows(2)
            .any(|w| w == ["connection.master", "jbbr-enp3s0"]));
        assert_eq!(nm[2], ["connection", "up", "jellybean-port-enp3s0"]);
    }

    #[test]
    fn checks_names_ports_and_the_stack() {
        let h = host(Some(NetStack::Networkd), false);
        let long = spec("a-long-name-13", "10.9.0.1", "255.255.255.0", "10.9.0.20");
        let err = |d: VmnetDesired, h: &LinuxHost| check_desired(&d, h).unwrap_err().to_string();
        assert!(err(desired(vec![long], &[]), &h).contains("at most 12"));
        assert!(err(desired(vec![], &["wlp2s0"]), &h).contains("Wi-Fi"));
        assert!(err(desired(vec![], &["eth9"]), &h).contains("no network port"));
        assert!(err(desired(vec![], &["en;x"]), &h).contains("not a network interface"));
        assert!(
            err(desired(vec![], &["enx0050b6aabbcc", "enx1150b6aabbcc"]), &h)
                .contains("share the bridge name")
        );
        assert!(err(desired(vec![], &["enp3s0"]), &host(None, false))
            .contains("NetworkManager or systemd-networkd"));
        // Shared alone needs no stack; ports are sorted and deduplicated.
        let (s, b) =
            check_desired(&desired(vec![default_net()], &["enp3s0", "enp3s0"]), &h).unwrap();
        assert_eq!((s.len(), b), (1, vec!["enp3s0".to_string()]));
        assert!(check_desired(&desired(vec![default_net()], &[]), &host(None, false)).is_ok());
    }

    #[test]
    fn apply_script_shape() {
        let s = apply_script(
            &desired(vec![default_net()], &["enp3s0"]),
            &host(Some(NetStack::NetworkManager), true),
            false,
        )
        .unwrap();
        // Unwanted networks go first, keeping the two wanted units.
        assert!(s.contains(
            "case \" jellybean-net-shared-default.service jellybean-net-bridged-enp3s0.service \" in"
        ));
        let pos = |needle: &str| s.find(needle).unwrap_or_else(|| panic!("missing {needle}"));
        assert!(
            pos("jb_remove \"$f\"")
                < pos("dpkg-statoverride --update --add root \"$G\" \"$M\" \"$H\"")
        );
        assert!(s.contains("allow jb-default\nallow jbbr-enp3s0\n"));
        assert!(s.contains(
            "grep -qxF 'include /etc/qemu/jellybean.conf' '/etc/qemu/bridge.conf' || echo"
        ));
        assert!(s.contains(
            "if jb_put '/etc/jellybean/net/shared-default.nft' 0644 <<'JELLYBEAN_FILE_END'\n"
        ));
        assert!(s.contains("JELLYBEAN_FILE_END\nthen J0=1; fi\n"));
        // The port is only bridged when its unit doesn't exist yet.
        assert!(s.contains(
            "if [ ! -e '/etc/systemd/system/jellybean-net-bridged-enp3s0.service' ]; then\n  \
             nmcli connection delete 'jellybean-port-enp3s0' >/dev/null 2>&1 || true\n  \
             nmcli connection delete 'jellybean-br-enp3s0' >/dev/null 2>&1 || true\n  \
             nmcli 'connection' 'add' 'type' 'bridge'"
        ));
        assert!(s.contains("nmcli 'connection' 'up' 'jellybean-port-enp3s0'"));
        assert!(pos("nmcli 'connection' 'up'") < pos("systemctl daemon-reload"));
        assert!(s.ends_with(
            "systemctl daemon-reload\nsystemctl enable jellybean-net-shared-default.service >/dev/null 2>&1\n\
             if [ -n \"$J0\" ]; then systemctl restart jellybean-net-shared-default.service; \
             else systemctl start jellybean-net-shared-default.service; fi\n\
             systemctl enable jellybean-net-bridged-enp3s0.service >/dev/null 2>&1\n\
             if [ -n \"$J1\" ]; then systemctl restart jellybean-net-bridged-enp3s0.service; \
             else systemctl start jellybean-net-bridged-enp3s0.service; fi\n"
        ));
        assert!(!s.contains("firewall-cmd --permanent --zone=trusted --add-interface"));

        let mut h = host(Some(NetStack::Networkd), false);
        h.firewalls.firewalld = true;
        h.firewalls.ufw = true;
        let s = apply_script(&desired(vec![], &["enp3s0"]), &h, false).unwrap();
        assert!(s.contains("cat > '/etc/systemd/network/05-jellybean-port-enp3s0.network'"));
        assert!(s.contains("if jb_put '/etc/systemd/system/jellybean-net-bridged-enp3s0.service'"));
        assert!(s.contains("networkctl reload\nnetworkctl reconfigure 'enp3s0' || true\n"));
        assert!(s.contains("firewall-cmd --permanent --zone=trusted --add-interface=jbbr-enp3s0"));
        assert!(s.contains("ufw route allow in on jbbr-enp3s0"));
        assert!(
            !s.contains("cat > '/etc/jellybean/net/shared-"),
            "no shared files"
        );
    }

    #[test]
    fn uninstall_removes_everything() {
        let s = uninstall_script(Path::new("/usr/lib/qemu/qemu-bridge-helper"), false);
        assert!(s.contains("case \"  \" in"), "nothing kept");
        assert!(s.contains("rm -f '/etc/qemu/jellybean.conf'"));
        assert!(
            s.contains("sed -i '\\|^include /etc/qemu/jellybean.conf$|d' '/etc/qemu/bridge.conf'")
        );
        assert!(s.contains("rm -rf '/etc/jellybean/net'"));
        assert!(!s.contains("dpkg-statoverride --update"));
        assert!(!s.contains("dpkg-statoverride --remove \"$H\"; chown"));
        assert!(!s.contains("systemctl restart"));
        let undo = uninstall_script(Path::new("/usr/lib/qemu/qemu-bridge-helper"), true);
        assert!(undo.contains("grep -q '^root kvm 4750 '"));
    }

    #[test]
    fn scripts_are_valid_shell() {
        let h = host(Some(NetStack::NetworkManager), true);
        let scripts = [
            apply_script(&desired(vec![default_net()], &["enp3s0"]), &h, false).unwrap(),
            apply_script(
                &desired(vec![], &["enp3s0"]),
                &host(Some(NetStack::Networkd), true),
                false,
            )
            .unwrap(),
            uninstall_script(Path::new("/usr/lib/qemu/qemu-bridge-helper"), true),
        ];
        for s in scripts {
            let out = std::process::Command::new("/bin/sh")
                .args(["-n", "-c", &s])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}\n{s}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    /// The removal functions run for real on files in a temp dir: they find each unit's
    /// network from its header (the parts that need root fail quietly and are skipped).
    #[test]
    fn jb_field_reads_unit_headers() {
        let dir = tempfile::tempdir().unwrap();
        let unit = dir.path().join("jellybean-net-shared-lab.service");
        std::fs::write(
            &unit,
            shared_unit_text(
                &spec("lab", "10.20.0.1", "255.255.0.0", "10.20.0.200"),
                Firewalls::default(),
            ),
        )
        .unwrap();
        let script = format!(
            "{REMOVE_FUNCTIONS}jb_field name {f}; jb_field gateway {f}; sed -n 's/^# jellybean-bridge=//p' {f}",
            f = sh_quote(&unit.to_string_lossy())
        );
        let out = std::process::Command::new("/bin/sh")
            .args(["-c", &script])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "lab\n10.20.0.1\njb-lab\n"
        );
    }

    /// `jb_put` for real in a temp dir (as this user: chown to root fails, so a stand-in
    /// `chown` on PATH): a new or changed file flags its unit, the same text doesn't.
    #[test]
    fn put_only_flags_real_changes() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let chown = bin.join("chown");
        std::fs::write(&chown, "#!/bin/sh\nexit 0\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&chown, std::fs::Permissions::from_mode(0o755)).unwrap();
        let file = dir.path().join("x.conf").to_string_lossy().into_owned();
        let run = |text: &str| {
            let mut script = String::from(PUT_FUNCTION);
            script.push_str("J0=\n");
            put_file(&mut script, &file, "0644", text, "J0");
            script.push_str("echo \"[$J0]\"\n");
            let out = std::process::Command::new("/bin/sh")
                .args(["-eu", "-c", &script])
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        };
        assert_eq!(run("a\n"), "[1]", "new file");
        assert_eq!(run("a\n"), "[]", "same text");
        assert_eq!(run("b\n"), "[1]", "changed");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "b\n");
        assert!(!std::path::Path::new(&format!("{file}.jbnew")).exists());
    }

    #[test]
    fn reads_installed_units_back() {
        let dir = tempfile::tempdir().unwrap();
        let lab = spec("lab", "10.20.0.1", "255.255.0.0", "10.20.0.200");
        std::fs::write(
            dir.path().join(shared_unit("lab")),
            shared_unit_text(&lab, Firewalls::default()),
        )
        .unwrap();
        std::fs::write(
            dir.path().join(bridged_unit("enp3s0")),
            bridged_unit_text("enp3s0", NetStack::Networkd, Firewalls::default()),
        )
        .unwrap();
        std::fs::write(dir.path().join("jellybean-net-junk.service"), "[Unit]\n").unwrap();
        std::fs::write(
            dir.path().join("other.service"),
            "# jellybean-shared name=x\n",
        )
        .unwrap();
        assert_eq!(
            installed_in(dir.path()),
            [
                (
                    "jellybean-net-bridged-enp3s0.service".to_string(),
                    InstalledNet::Bridged {
                        port: "enp3s0".into(),
                        stack: Some(NetStack::Networkd)
                    }
                ),
                (
                    "jellybean-net-shared-lab.service".to_string(),
                    InstalledNet::Shared(lab)
                ),
            ]
        );
    }

    #[test]
    fn pkexec_outcomes() {
        use PkexecOutcome::*;
        assert_eq!(pkexec_outcome(Some(0), ""), Done);
        assert_eq!(
            pkexec_outcome(
                Some(126),
                "Error executing command as another user: Request dismissed\n"
            ),
            Cancelled
        );
        assert!(matches!(
            pkexec_outcome(Some(127), "Error executing command as another user: Not authorized\n\nThis incident has been reported.\n"),
            NotAuthorized(m) if m.contains("not accepted")
        ));
        assert!(matches!(
            pkexec_outcome(Some(127), "Error executing command as another user: No authentication agent found.\n"),
            NotAuthorized(m) if m.contains("polkit")
        ));
        // The script's own 127 (a command not found) is a failure with its message.
        assert_eq!(
            pkexec_outcome(Some(127), "jellybean-net: 3: nmcli: not found\n"),
            Failed("jellybean-net: 3: nmcli: not found".into())
        );
        assert!(matches!(pkexec_outcome(None, ""), Failed(_)));
        assert_eq!(
            pkexec_args("x")[..2],
            ["/bin/sh".to_string(), "-c".to_string()]
        );
    }

    #[test]
    fn helper_group() {
        assert_eq!(
            parse_groups("teo adm sudo kvm\n"),
            ["teo", "adm", "sudo", "kvm"]
        );
        assert!(helper_runnable(false, &parse_groups("teo kvm"), false));
        assert!(!helper_runnable(false, &parse_groups("teo sudo"), false));
        assert!(helper_runnable(true, &[], false), "Fedora's 4755 helper");
        assert!(helper_runnable(false, &[], true));
    }

    #[test]
    fn status_helpers() {
        assert_eq!(
            parse_is_active("active\ninactive\nactive\n", 4),
            [true, false, true, false]
        );
        assert_eq!(pick_stack(true, true), Some(NetStack::NetworkManager));
        assert_eq!(pick_stack(false, true), Some(NetStack::Networkd));
        assert_eq!(pick_stack(false, false), None);
        assert!(ufw_enabled("# comment\nENABLED=yes\nLOGLEVEL=low\n"));
        assert!(!ufw_enabled("ENABLED=no\n"));
        let files = |p: &Path| match p.to_str()? {
            "/etc/qemu/bridge.conf" => {
                Some("allow virbr0\ninclude /etc/qemu/jellybean.conf\n".to_string())
            }
            "/etc/qemu/jellybean.conf" => Some(
                "# x\nallow jb-default\nallow jbbr-enp3s0\ninclude /etc/qemu/bridge.conf\n"
                    .to_string(),
            ),
            _ => None,
        };
        assert_eq!(
            allowed_bridges(Path::new(BRIDGE_CONF), &files, 2),
            ["virbr0", "jb-default", "jbbr-enp3s0", "virbr0"],
            "a loop stops at the depth"
        );
        use crate::host::LinuxFamily;
        assert_eq!(
            install_hint(Some(LinuxFamily::Debian), false, false, true).as_deref(),
            Some("sudo apt install pkexec dnsmasq-base")
        );
        assert_eq!(
            install_hint(Some(LinuxFamily::Fedora), true, false, true).as_deref(),
            Some("sudo dnf install dnsmasq")
        );
        assert_eq!(
            install_hint(Some(LinuxFamily::Arch), true, true, true),
            None
        );
    }

    /// On this host, status runs without root and finds the helper QEMU ships.
    #[cfg(target_os = "linux")]
    #[test]
    fn real_status_runs() {
        let st = status();
        if let Some(h) = &st.helper {
            assert!(h.ends_with("qemu-bridge-helper"));
        }
    }
}
