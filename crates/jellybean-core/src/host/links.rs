//! Linux network interfaces, from `ip -j -d link` and `ip -j addr`: which ports Bridged
//! networking can use (wired Ethernet only, see `docs/decisions/linux-networking.md`).

use std::path::Path;

use serde::Deserialize;

use super::interfaces::HostInterface;
use super::run::run_capture;
use crate::{Error, Result};

/// Prefix of the bridges Jellybean makes for Bridged cards (`jbbr-<if>`).
pub const BRIDGED_PREFIX: &str = "jbbr-";
/// Prefix of the bridges Jellybean makes for shared networks (`jb-<name>`).
pub const SHARED_PREFIX: &str = "jb-";

/// What an interface is, as far as bridging cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    /// A physical wired port (has a parent bus: PCI, USB, virtio…).
    Ethernet,
    /// A physical Wi‑Fi station.
    Wifi,
    /// A software bridge (Jellybean's, Docker's, libvirt's…).
    Bridge,
    /// Loopback, veth, tun/tap, VLANs, VPNs and the rest: never offered.
    Other,
}

/// One interface on this host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub name: String,
    pub kind: LinkKind,
    /// Operational state is UP: a cable is in, or the bridge has a running port.
    pub up: bool,
    /// The bridge it is a port of, e.g. `jbbr-enp3s0`.
    pub master: Option<String>,
    /// Its first global IPv4 address.
    pub ipv4: Option<String>,
    /// Its MAC address (a Jellybean bridge takes its port's, so the host's DHCP lease stays).
    pub mac: Option<String>,
}

#[derive(Deserialize)]
struct RawLink {
    ifname: String,
    #[serde(default)]
    operstate: String,
    #[serde(default)]
    link_type: String,
    #[serde(default)]
    master: Option<String>,
    #[serde(default)]
    address: Option<String>,
    #[serde(default)]
    parentbus: Option<String>,
    #[serde(default)]
    linkinfo: Option<RawLinkInfo>,
    #[serde(default)]
    addr_info: Vec<RawAddr>,
}

#[derive(Deserialize)]
struct RawLinkInfo {
    #[serde(default)]
    info_kind: Option<String>,
}

#[derive(Deserialize)]
struct RawAddr {
    #[serde(default)]
    family: String,
    #[serde(default)]
    local: Option<String>,
    #[serde(default)]
    scope: String,
}

fn parse_json(what: &str, text: &str) -> Result<Vec<RawLink>> {
    serde_json::from_str(text)
        .map_err(|e| Error::Qemu(format!("Couldn't read the output of `ip -j {what}`: {e}")))
}

/// Joins `ip -j -d link` (kind, bus, master) and `ip -j addr` (addresses). `is_wireless`
/// tells Wi‑Fi from Ethernet (`/sys/class/net/<if>/wireless` on a real host).
pub fn parse_links(
    link_json: &str,
    addr_json: &str,
    is_wireless: impl Fn(&str) -> bool,
) -> Result<Vec<Link>> {
    let addrs = parse_json("addr", addr_json)?;
    let ipv4_of = |name: &str| {
        addrs
            .iter()
            .find(|a| a.ifname == name)?
            .addr_info
            .iter()
            .find(|a| a.family == "inet" && a.scope == "global")?
            .local
            .clone()
    };
    Ok(parse_json("-d link", link_json)?
        .into_iter()
        .map(|l| {
            let kind_of_info = l.linkinfo.as_ref().and_then(|i| i.info_kind.as_deref());
            let kind = match kind_of_info {
                Some("bridge") => LinkKind::Bridge,
                // Any other linkinfo kind (veth, vlan, tun, wireguard…) is software.
                Some(_) => LinkKind::Other,
                None if l.link_type == "ether" && l.parentbus.is_some() => {
                    if is_wireless(&l.ifname) {
                        LinkKind::Wifi
                    } else {
                        LinkKind::Ethernet
                    }
                }
                None => LinkKind::Other,
            };
            Link {
                ipv4: ipv4_of(&l.ifname),
                up: l.operstate == "UP",
                master: l.master,
                mac: l.address.filter(|a| valid_mac(a)),
                kind,
                name: l.ifname,
            }
        })
        .collect())
}

/// `aa:bb:cc:dd:ee:ff` (lowercase hex, as `ip` prints it).
pub fn valid_mac(mac: &str) -> bool {
    mac.len() == 17
        && mac.split(':').count() == 6
        && mac.split(':').all(|p| {
            p.len() == 2
                && p.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

/// A name the root script may use for a port: what Linux allows, minus anything a shell or
/// a config file could read as syntax (`ifname` ≤ 15 bytes of `[A-Za-z0-9_.-]`, not `-…`).
pub fn valid_port_name(name: &str) -> bool {
    (1..=15).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        && !name.starts_with(['-', '.'])
}

/// The ports to offer for Bridged, wired first. Ethernet ports can be bridged when a cable
/// is in (or when they're already a port of Jellybean's bridge, which then holds the address);
/// Wi‑Fi is listed but never bridgeable. Ports of another bridge (Docker, libvirt, a bridge
/// the user made) are left out: they're already taken.
pub fn bridge_candidates(links: &[Link]) -> Vec<HostInterface> {
    let mut out: Vec<HostInterface> = Vec::new();
    for l in links {
        if !valid_port_name(&l.name) {
            continue;
        }
        let ours = l
            .master
            .as_deref()
            .filter(|m| m.starts_with(BRIDGED_PREFIX));
        if l.master.is_some() && ours.is_none() {
            continue;
        }
        let ipv4 = match ours {
            Some(m) => links
                .iter()
                .find(|b| b.name == m)
                .and_then(|b| b.ipv4.clone()),
            None => l.ipv4.clone(),
        };
        let (name, bridgeable, note) = match l.kind {
            LinkKind::Ethernet if l.up || ours.is_some() => {
                (format!("Ethernet ({})", l.name), true, None)
            }
            LinkKind::Ethernet => (
                format!("Ethernet ({})", l.name),
                false,
                Some("not connected".to_owned()),
            ),
            LinkKind::Wifi => (
                format!("Wi-Fi ({})", l.name),
                false,
                Some("Wi-Fi can't be bridged on Linux; use Shared".to_owned()),
            ),
            LinkKind::Bridge | LinkKind::Other => continue,
        };
        out.push(HostInterface {
            device: l.name.clone(),
            name,
            ipv4,
            bridgeable,
            note,
        });
    }
    // Bridgeable first, then the rest; the kernel's order inside each group.
    out.sort_by_key(|i| !i.bridgeable);
    out
}

/// Reads this host's interfaces. Empty when `ip` is missing or fails.
pub fn detect_links() -> Vec<Link> {
    let ip = ["/usr/sbin/ip", "/usr/bin/ip", "/sbin/ip", "/bin/ip"]
        .iter()
        .map(Path::new)
        .find(|p| p.is_file());
    let Some(ip) = ip else { return Vec::new() };
    let (Ok(link), Ok(addr)) = (
        run_capture(ip, &["-j", "-d", "link", "show"]),
        run_capture(ip, &["-j", "addr", "show"]),
    ) else {
        return Vec::new();
    };
    parse_links(&link, &addr, |name| {
        let dev = Path::new("/sys/class/net").join(name);
        dev.join("wireless").exists() || dev.join("phy80211").exists()
    })
    .unwrap_or_default()
}

/// The Linux list for Preferences → Network and the card editor.
pub fn detect() -> Vec<HostInterface> {
    bridge_candidates(&detect_links())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trimmed `ip -j -d link` from a laptop with Jellybean's bridge on the wired port,
    /// Docker, Wi‑Fi, a VPN and an unplugged USB adapter (fields as `ip` prints them).
    const LINK: &str = r#"[
{"ifindex":1,"ifname":"lo","flags":["LOOPBACK","UP","LOWER_UP"],"operstate":"UNKNOWN","link_type":"loopback","address":"00:00:00:00:00:00"},
{"ifindex":2,"ifname":"enp3s0","flags":["BROADCAST","MULTICAST","UP","LOWER_UP"],"master":"jbbr-enp3s0","operstate":"UP","link_type":"ether","address":"bc:24:11:74:a5:db","linkinfo":{"info_slave_kind":"bridge","info_slave_data":{"state":"forwarding"}},"parentbus":"pci","parentdev":"0000:03:00.0"},
{"ifindex":3,"ifname":"wlp2s0","flags":["BROADCAST","MULTICAST","UP","LOWER_UP"],"operstate":"UP","link_type":"ether","address":"fc:b2:14:e1:89:68","parentbus":"pci","parentdev":"0000:02:00.0"},
{"ifindex":4,"ifname":"docker0","flags":["NO-CARRIER","BROADCAST","MULTICAST","UP"],"operstate":"DOWN","link_type":"ether","address":"02:cc:87:c1:87:5e","linkinfo":{"info_kind":"bridge","info_data":{"stp_state":0}}},
{"ifindex":5,"ifname":"jbbr-enp3s0","flags":["BROADCAST","MULTICAST","UP","LOWER_UP"],"operstate":"UP","link_type":"ether","address":"bc:24:11:74:a5:db","linkinfo":{"info_kind":"bridge","info_data":{"stp_state":0}}},
{"ifindex":6,"ifname":"wg0","flags":["POINTOPOINT","NOARP","UP","LOWER_UP"],"operstate":"UNKNOWN","link_type":"none","linkinfo":{"info_kind":"wireguard"}},
{"ifindex":7,"ifname":"enx0050b6aabbcc","flags":["NO-CARRIER","BROADCAST","MULTICAST","UP"],"operstate":"DOWN","link_type":"ether","address":"00:50:b6:aa:bb:cc","parentbus":"usb","parentdev":"2-1:1.0"},
{"ifindex":8,"ifname":"veth1a2b","flags":["BROADCAST","MULTICAST","UP","LOWER_UP"],"master":"docker0","operstate":"UP","link_type":"ether","linkinfo":{"info_kind":"veth","info_slave_kind":"bridge"}},
{"ifindex":9,"ifname":"eno1","flags":["BROADCAST","MULTICAST","UP","LOWER_UP"],"master":"br0","operstate":"UP","link_type":"ether","parentbus":"pci"}
]"#;

    const ADDR: &str = r#"[
{"ifindex":1,"ifname":"lo","addr_info":[{"family":"inet","local":"127.0.0.1","prefixlen":8,"scope":"host"}]},
{"ifindex":3,"ifname":"wlp2s0","addr_info":[{"family":"inet6","local":"fe80::1","prefixlen":64,"scope":"link"},{"family":"inet","local":"192.168.1.40","prefixlen":24,"scope":"global","dynamic":true}]},
{"ifindex":4,"ifname":"docker0","addr_info":[{"family":"inet","local":"172.17.0.1","prefixlen":16,"scope":"global"}]},
{"ifindex":5,"ifname":"jbbr-enp3s0","addr_info":[{"family":"inet","local":"10.1.1.130","prefixlen":24,"scope":"global","dynamic":true}]}
]"#;

    fn links() -> Vec<Link> {
        parse_links(LINK, ADDR, |n| n.starts_with("wl")).unwrap()
    }

    #[test]
    fn classifies_links() {
        let got: Vec<_> = links()
            .into_iter()
            .map(|l| (l.name, l.kind, l.up))
            .collect();
        use LinkKind::*;
        assert_eq!(
            got,
            [
                ("lo".into(), Other, false),
                ("enp3s0".into(), Ethernet, true),
                ("wlp2s0".into(), Wifi, true),
                ("docker0".into(), Bridge, false),
                ("jbbr-enp3s0".into(), Bridge, true),
                ("wg0".into(), Other, false),
                ("enx0050b6aabbcc".into(), Ethernet, false),
                ("veth1a2b".into(), Other, true),
                ("eno1".into(), Ethernet, true),
            ] as [(String, LinkKind, bool); 9]
        );
        let l = links();
        assert_eq!(l[1].master.as_deref(), Some("jbbr-enp3s0"));
        assert_eq!(l[2].ipv4.as_deref(), Some("192.168.1.40"));
        assert_eq!(l[0].ipv4, None, "host-scope addresses are skipped");
        assert_eq!(l[1].mac.as_deref(), Some("bc:24:11:74:a5:db"));
        assert_eq!(l[5].mac, None, "wg0 has none");
    }

    #[test]
    fn offers_wired_ports_and_explains_the_rest() {
        assert_eq!(
            bridge_candidates(&links()),
            [
                // Already bridged by Jellybean: the address is on the bridge.
                HostInterface {
                    device: "enp3s0".into(),
                    name: "Ethernet (enp3s0)".into(),
                    ipv4: Some("10.1.1.130".into()),
                    bridgeable: true,
                    note: None,
                },
                HostInterface {
                    device: "wlp2s0".into(),
                    name: "Wi-Fi (wlp2s0)".into(),
                    ipv4: Some("192.168.1.40".into()),
                    bridgeable: false,
                    note: Some("Wi-Fi can't be bridged on Linux; use Shared".into()),
                },
                HostInterface {
                    device: "enx0050b6aabbcc".into(),
                    name: "Ethernet (enx0050b6aabbcc)".into(),
                    ipv4: None,
                    bridgeable: false,
                    note: Some("not connected".into()),
                },
                // eno1 is a port of someone else's br0: left out.
            ]
        );
    }

    #[test]
    fn port_names() {
        for ok in ["eth0", "enp3s0", "enx0050b6aabbcc", "eth0.100", "my_nic-1"] {
            assert!(valid_port_name(ok), "{ok}");
        }
        for bad in [
            "",
            "-x",
            ".x",
            "a b",
            "eth0;rm",
            "enx0050b6aabbccd",
            "a/b",
            "a$b",
        ] {
            assert!(!valid_port_name(bad), "{bad}");
        }
    }

    #[test]
    fn bad_json_is_an_error() {
        assert!(parse_links("not json", "[]", |_| false).is_err());
    }

    /// Whatever this host has, detection runs and offers only valid, physical names.
    #[test]
    fn real_detection_runs() {
        for i in detect() {
            assert!(valid_port_name(&i.device), "{i:?}");
        }
    }
}
