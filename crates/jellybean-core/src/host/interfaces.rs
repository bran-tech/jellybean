//! The Mac's network interfaces a vmnet "bridged" network can join, with the names System
//! Settings shows (Wi‑Fi, Ethernet, Thunderbolt…). See `docs/decisions/vmnet-service.md`.

#[cfg(not(target_os = "linux"))]
use std::path::Path;

use serde::Serialize;
use specta::Type;

#[cfg(not(target_os = "linux"))]
use super::run::run_capture;

/// A host interface that can be bridged to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct HostInterface {
    /// The BSD name, e.g. `en0`.
    pub device: String,
    /// The hardware port name, e.g. `Wi-Fi`; the device name when macOS has none.
    pub name: String,
    /// Its IPv4 address now, if it has one.
    pub ipv4: Option<String>,
    /// It can be bridged now: in vmnet's shared-interface list on macOS; a wired port with a
    /// cable in on Linux.
    pub bridgeable: bool,
    /// Why it can't be bridged (`not connected`, Wi‑Fi on Linux); `None` when it can.
    pub note: Option<String>,
}

/// Device → hardware port name, from `networksetup -listallhardwareports`.
pub fn parse_hardware_ports(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut port: Option<&str> = None;
    for line in text.lines() {
        if let Some(name) = line.strip_prefix("Hardware Port: ") {
            port = Some(name.trim());
        } else if let (Some(dev), Some(name)) = (line.strip_prefix("Device: "), port.take()) {
            out.push((dev.trim().to_owned(), name.to_owned()));
        }
    }
    out
}

/// The first IPv4 address of one interface, from `ifconfig <device>`.
pub fn parse_ipv4(ifconfig: &str) -> Option<String> {
    ifconfig.lines().find_map(|l| {
        let rest = l.trim().strip_prefix("inet ")?;
        rest.split_whitespace().next().map(str::to_owned)
    })
}

/// Joins vmnet's list with the hardware port names. Bridgeable interfaces come first, in
/// vmnet's order; then the other wired and Wi‑Fi ports (`en…`), so the user sees why a
/// cable they expect is missing ("not connected").
pub fn combine(
    bridgeable: &[String],
    ports: &[(String, String)],
    ipv4: impl Fn(&str) -> Option<String>,
) -> Vec<HostInterface> {
    let name_of = |dev: &str| {
        ports
            .iter()
            .find(|(d, _)| d == dev)
            .map_or_else(|| dev.to_owned(), |(_, n)| n.clone())
    };
    let mut out: Vec<HostInterface> = bridgeable
        .iter()
        .filter(|d| super::vmnet::valid_interface(d))
        .map(|d| HostInterface {
            device: d.clone(),
            name: name_of(d),
            ipv4: ipv4(d),
            bridgeable: true,
            note: None,
        })
        .collect();
    for (dev, name) in ports {
        // Thunderbolt ports are bridge0's members, not networks of their own.
        let wired_or_wifi = dev.starts_with("en") && !name.starts_with("Thunderbolt");
        if wired_or_wifi
            && super::vmnet::valid_interface(dev)
            && !out.iter().any(|i| &i.device == dev)
        {
            out.push(HostInterface {
                device: dev.clone(),
                name: name.clone(),
                ipv4: None,
                bridgeable: false,
                note: Some(NOT_CONNECTED.to_owned()),
            });
        }
    }
    out
}

const NOT_CONNECTED: &str = "not connected";

/// The interfaces to offer for bridged networking, best first: vmnet's on macOS, wired
/// ports on Linux ([`super::links`]).
#[cfg(target_os = "linux")]
pub fn detect() -> Vec<HostInterface> {
    super::links::detect()
}

/// The interfaces to offer for bridged networking, best first: vmnet's on macOS, wired
/// ports on Linux ([`super::links`]).
#[cfg(not(target_os = "linux"))]
pub fn detect() -> Vec<HostInterface> {
    let ports = run_capture(
        Path::new("/usr/sbin/networksetup"),
        &["-listallhardwareports"],
    )
    .map(|t| parse_hardware_ports(&t))
    .unwrap_or_default();
    combine(&vmnet_bridgeable(), &ports, |dev| {
        run_capture(Path::new("/sbin/ifconfig"), &[dev])
            .ok()
            .and_then(|t| parse_ipv4(&t))
    })
}

/// `vmnet_copy_shared_interface_list()`: the interfaces vmnet can bridge to now. It needs no
/// root and no entitlement (checked on macOS 27).
#[cfg(target_os = "macos")]
pub fn vmnet_bridgeable() -> Vec<String> {
    use std::ffi::{c_char, c_void, CStr};

    type XpcObject = *mut c_void;
    #[link(name = "vmnet", kind = "framework")]
    extern "C" {
        fn vmnet_copy_shared_interface_list() -> XpcObject;
    }
    extern "C" {
        fn xpc_array_get_count(array: XpcObject) -> usize;
        fn xpc_array_get_string(array: XpcObject, index: usize) -> *const c_char;
        fn xpc_release(object: XpcObject);
    }
    // SAFETY: the list is an XPC array of strings that we own (the "copy" rule) and release
    // once; each string pointer is valid until then and copied out before.
    unsafe {
        let list = vmnet_copy_shared_interface_list();
        if list.is_null() {
            return Vec::new();
        }
        let out = (0..xpc_array_get_count(list))
            .filter_map(|i| {
                let s = xpc_array_get_string(list, i);
                (!s.is_null()).then(|| CStr::from_ptr(s).to_string_lossy().into_owned())
            })
            .collect();
        xpc_release(list);
        out
    }
}

#[cfg(not(target_os = "macos"))]
pub fn vmnet_bridgeable() -> Vec<String> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORTS: &str = "\nHardware Port: Ethernet Adapter (en3)\nDevice: en3\nEthernet Address: 2a:37:bb:49:8b:30\n\n\
Hardware Port: Thunderbolt Bridge\nDevice: bridge0\nEthernet Address: 36:cc:7b:e8:c7:80\n\n\
Hardware Port: Wi-Fi\nDevice: en0\nEthernet Address: fc:b2:14:e1:89:68\n\n\
Hardware Port: Thunderbolt 1\nDevice: en1\nEthernet Address: 36:cc:7b:e8:c7:80\n\n\
VLAN Configurations\n===================\n";

    const IFCONFIG: &str =
        "en0: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500\n\
\tether fc:b2:14:e1:89:68\n\tinet6 fe80::85:f1a7:8b5a:ecf2%en0 prefixlen 64 secured scopeid 0xf\n\
\tinet 10.1.1.120 netmask 0xffffff00 broadcast 10.1.1.255\n\tstatus: active\n";

    #[test]
    fn parses_hardware_ports() {
        assert_eq!(
            parse_hardware_ports(PORTS),
            [
                ("en3".into(), "Ethernet Adapter (en3)".into()),
                ("bridge0".into(), "Thunderbolt Bridge".into()),
                ("en0".into(), "Wi-Fi".into()),
                ("en1".into(), "Thunderbolt 1".into()),
            ] as [(String, String); 4]
        );
    }

    #[test]
    fn parses_the_ipv4_address() {
        assert_eq!(parse_ipv4(IFCONFIG).as_deref(), Some("10.1.1.120"));
        assert_eq!(
            parse_ipv4("en3: flags=8863<UP>\n\tstatus: inactive\n"),
            None
        );
    }

    #[test]
    fn bridgeable_first_then_other_ports() {
        let ports = parse_hardware_ports(PORTS);
        let got = combine(&["en0".into(), "en9".into()], &ports, |d| {
            (d == "en0").then(|| "10.1.1.120".into())
        });
        assert_eq!(
            got,
            [
                HostInterface {
                    device: "en0".into(),
                    name: "Wi-Fi".into(),
                    ipv4: Some("10.1.1.120".into()),
                    bridgeable: true,
                    note: None,
                },
                // Not a hardware port macOS lists: named by its device.
                HostInterface {
                    device: "en9".into(),
                    name: "en9".into(),
                    ipv4: None,
                    bridgeable: true,
                    note: None,
                },
                // Not connected; Thunderbolt and bridge0 are left out.
                HostInterface {
                    device: "en3".into(),
                    name: "Ethernet Adapter (en3)".into(),
                    ipv4: None,
                    bridgeable: false,
                    note: Some("not connected".into()),
                },
            ]
        );
    }

    #[test]
    fn odd_names_from_vmnet_are_dropped() {
        assert!(combine(&["en0;x".into()], &[], |_| None).is_empty());
    }

    /// The real list on this Mac: whatever it holds, every name is a valid interface name.
    #[cfg(target_os = "macos")]
    #[test]
    fn real_detection_runs() {
        for i in detect() {
            assert!(super::super::vmnet::valid_interface(&i.device), "{i:?}");
        }
    }
}
