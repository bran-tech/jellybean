# Decision: Shared and Bridged networking on Linux (M12)

Status: **decided 2026-12-26: S1 (Jellybean's own bridges) + B1 (host bridge, Ethernet only) + Q1
(`qemu-bridge-helper`) + P1 (`pkexec /bin/sh -c`)**. Nothing is changed on the agent's machine
for real (no sudo, no apt): real checks are left for the review.

M10 gave macOS Shared and Bridged cards, managed in **Preferences → Network** with one
administrator prompt (`docs/decisions/vmnet-service.md`). M11 left Linux with NAT only (QEMU's
user-mode network, slirp). This doc picks how Linux gets the same two modes, with the same
promise: one password prompt per change, no Terminal step, and the setup survives a reboot.

## What the host gives us (measured on Ubuntu 26.04.1)

| Item | Found |
|---|---|
| `qemu-bridge-helper` | `/usr/lib/qemu/qemu-bridge-helper` (package `qemu-system-common`), **not setuid** (`-rwxr-xr-x root:root`). Fedora ships it setuid in `/usr/libexec`; Arch doesn't |
| `/etc/qemu/bridge.conf` | absent (the helper then allows no bridge) |
| `ip`, `nft`, `iptables` (nft backend), `systemctl`, `networkctl` | present |
| `dnsmasq` | absent (Ubuntu: `dnsmasq-base`, which NetworkManager and libvirt both pull in on desktops) |
| `pkexec` | absent: on Ubuntu 26.04 it's its own package, installed by default only on desktops |
| Network stack | systemd-networkd through netplan (cloud-init); NetworkManager on a desktop install |
| Docker | installed. It sets the `FORWARD` chain to DROP and loads `br_netfilter` |

## Options

### Shared: a private network behind the host

| | Approach | For | Against |
|---|---|---|---|
| **S1** | **Jellybean's own bridge** (`jb-<name>`, e.g. `jb-default` = 192.168.107.1/24) with dnsmasq for DHCP and DNS and an nftables NAT table, all started by one systemd unit per network | Same model as macOS (one unit per shared network, settings in the unit, no state file); works with networkd, NetworkManager, or neither; several networks with the subnets from M10.fix.2 | Needs `dnsmasq`; must enable `net.ipv4.ip_forward`; must get past other firewalls (below) |
| S2 | Reuse libvirt's `virbr0` when it exists | No setup besides `bridge.conf`; libvirt already handles firewalls | Only when libvirt is installed and its `default` network is running; one fixed subnet; Jellybean doesn't control it |
| S3 | passt instead of slirp | Faster NAT, no root | Still NAT per VM: guests can't reach each other or be reached by the host, so it isn't "Shared". Possible later as a better NAT, not part of M12 |

### Bridged: the guest joins the LAN

| | Approach | For | Against |
|---|---|---|---|
| **B1** | **A host bridge with the Ethernet port enslaved** (`jbbr-<if>`), made through the network stack that owns the port: a NetworkManager bridge connection, or systemd-networkd `.netdev`/`.network` files | Normal Linux setup; host and guests see each other; persistent by the stack's own rules; VMs attach with `qemu-bridge-helper`, no prompt per start | The host's IP address moves to the bridge: connectivity drops for a few seconds when it's applied or removed. Other stacks (ifupdown, connman, a plain `ip` script) aren't supported: the port is shown with "managed by …, not supported" |
| B2 | macvtap on the Ethernet port | No change to the host's own connection | One macvtap device per card per start, made as root, so **a prompt at every VM start** (or a privileged helper of our own); the host can't reach its own guests over macvtap; QEMU needs the `/dev/tapN` fd passed in |
| B3 | Taps made once and owned by the user (`ip tuntap add … user`), added to a bridge | No setuid helper | Still needs the B1 bridge; a fixed pool of taps limits how many cards can run at once |

### Wi‑Fi (the question the plan asks)

A Wi‑Fi station can't be a port of a Linux bridge: the access point only accepts frames from the
MAC address that authenticated, so guests' frames are dropped. macvtap over Wi‑Fi fails the same
way. Workarounds (proxy ARP, 4addr/WDS mode) depend on the access point and break DHCP. **Answer:
Bridged is offered for Ethernet only.** Wi‑Fi interfaces are listed but disabled, with "Wi‑Fi
can't be bridged on Linux, use Shared". (`/sys/class/net/<if>/wireless` or `phy80211` tells them apart.)

### How QEMU joins a bridge

| | Approach | Notes |
|---|---|---|
| **Q1** | `-netdev bridge,id=netN,br=<bridge>,helper=<path>` | QEMU runs `qemu-bridge-helper`, which makes a tap, adds it to the bridge and passes the fd back. It needs root (setuid) and only joins bridges listed in `/etc/qemu/bridge.conf` |
| Q2 | `-netdev tap,ifname=…,script=no` | Needs a tap owned by the user (B3) |

For Q1 the helper has to be setuid. On Debian/Ubuntu Jellybean sets that with
`dpkg-statoverride --update --add root kvm 4750 <helper>`: it **survives package upgrades** and
only users in the `kvm` group (whom KVM already needs, M11.2.3) can run it. On Fedora the helper is
already setuid, so nothing changes. On other distributions it's `chown root:kvm` + `chmod 4750`,
which an upgrade of QEMU undoes: status shows "the bridge helper lost its setuid bit, Repair".

`/etc/qemu/bridge.conf` gets one line, `include /etc/qemu/jellybean.conf`, added only if it's
missing. Jellybean owns `jellybean.conf` (`allow jb-default`, `allow jbbr-enp3s0`, …) and rewrites
it at every apply. Lines other software added to `bridge.conf` are left alone.

## The privileged step

| | Approach | Notes |
|---|---|---|
| **P1** | **`pkexec /bin/sh -c <script> jellybean-net`**: the script is built in `jellybean-core` (pure, tested) and passed as an argument, never written to a file, the same as on macOS | One polkit dialog per apply. Its text is polkit's generic "run /bin/sh as the super user", since a custom message needs a policy file |
| P2 | P1 plus a polkit action shipped in the `.deb` (`/usr/share/polkit-1/actions/dev.jellybean.network.policy`) and a fixed root-owned helper `/usr/lib/jellybean/net-apply`, which reads a validated plan on stdin | A clear message ("Jellybean wants to change the network setup") and root never runs a script the app wrote. Only for the `.deb`, so a build run from source still needs P1 |

With no `pkexec` (a server, or a desktop without a polkit agent), the Apply button is disabled and
names the package to install. That's the only case left with a Terminal step. The exit codes
are typed: 126 (dialog dismissed) is **cancelled**, 127 (not authorised) is **not allowed**, and
anything else is a failure that carries the script's stderr.

## Recommended layout (S1 + B1 + Q1 + P1)

| What | Path |
|---|---|
| Shared network unit | `/etc/systemd/system/jellybean-net-shared-<name>.service`. `ExecStartPre`: `ip link add jb-<name> type bridge`, address, up, `nft -f` its table. `ExecStart`: `dnsmasq --keep-in-foreground --conf-file=…`. `ExecStopPost`: `nft delete table`, `ip link del`. `WantedBy=multi-user.target`, `Restart=on-failure` |
| dnsmasq config | `/etc/jellybean/net/shared-<name>.conf`: `interface=jb-<name>`, `bind-interfaces`, `dhcp-range=<gw+1>,<dhcp_end>,<mask>`, leases in `/var/lib/jellybean/net/` |
| NAT | nft table `ip jellybean_<name>`: masquerade `<subnet>` not going out through `jb-<name>`; forward accept to and from `jb-<name>` |
| Forwarding | the unit's `ExecStartPre=sysctl -w net.ipv4.ip_forward=1` (libvirt and Docker set the same). Not turned off again at removal: other software may rely on it |
| Bridged, NetworkManager | connections `jellybean-br-<if>` (type bridge, DHCP, the port's MAC) and `jellybean-port-<if>` (port of it), both with `autoconnect-priority 100` so they win over the port's own connection at boot. The original connection isn't changed. Uninstall deletes both and runs `nmcli device connect <if>` |
| Bridged, systemd-networkd | `/etc/systemd/network/05-jellybean-br-<if>.netdev` (with the port's MAC, so the DHCP lease stays), `05-jellybean-port-<if>.network` (`Bridge=`), `05-jellybean-br-<if>.network` (DHCP). They sort before netplan's `10-netplan-*` and win; `networkctl reload` + `reconfigure`. A static address on the port isn't carried over: the bridge uses DHCP |
| Bridged marker | `/etc/systemd/system/jellybean-net-bridged-<if>.service`, a oneshot unit holding the port, the stack and Docker's rules. Status and removal find bridged networks by it. While it exists, an apply leaves the port alone, so applying again doesn't drop the connection |
| Helper permission | `dpkg-statoverride` (Debian) or chown/chmod (others); `/etc/qemu/jellybean.conf` |

Bridge names: Linux interface names are at most 15 bytes, so `jb-` + a shared name of up to 12
characters (names over 12 are refused on Linux), and `jbbr-` + the last 10 characters of the port's name
(`enx0050b6aabbcc` → `jbbr-50b6aabbcc`; two ports that end up with one bridge name are refused).
Every unit starts with a `# jellybean-shared name=… gateway=… mask=… dhcp_end=…` or
`# jellybean-bridged port=… stack=…` line, so status and removal need no other state file.

Apply writes each file through a temp file and replaces it only when its text changed. A unit is
restarted only when one of its files changed (else just started), because restarting a shared
network makes its bridge again and cuts off the VMs on it.

Status needs no root: units come from `/etc/systemd/system/jellybean-net-*.service` (the network's
settings are read back from its dnsmasq config), `systemctl is-active`, `ip -j link`/`ip -j addr`
for bridges and ports, the helper's mode and owner, and `bridge.conf`.

## Firewalls in the way

An `accept` in our own nftables table doesn't override a `drop` in another table. Apply checks for
these firewalls and adds narrow rules for each, which **Remove all** takes away again:

- **Docker** (FORWARD policy DROP, and `br_netfilter` sends bridged frames through iptables):
  `iptables -I DOCKER-USER -i <bridge> -j ACCEPT` and `-o <bridge> -j ACCEPT` (the shared
  network's own nft table still drops what the LAN starts), put back by the unit's `ExecStartPre`
  because Docker rebuilds its chains when it restarts.
- **firewalld**: put the bridges in the `trusted` zone (`firewall-cmd --permanent --zone=trusted --add-interface=…`).
- **ufw**: `ufw route allow in on <bridge>` and `out on <bridge>`.

## Uninstall and security

- **Remove all** stops and deletes the units, NetworkManager connections or networkd files, nft
  tables, `jellybean.conf` and the `include` line, the sysctl file and the firewall rules. The
  setuid change on the helper stays unless the user ticks "also undo the bridge helper permission",
  because other tools (libvirt user sessions) may rely on it.
- Users who can run the helper (`kvm` group) can connect a VM to the allowed bridges. That's the
  same as `staff` on macOS.
- dnsmasq runs as its own `dnsmasq`/`nobody` user (its default), bound to the bridge only.
- Every value in the root script is a fixed path, a validated name, an IPv4 address checked by
  `check_shared`, or shell-quoted. Argument vectors throughout; QEMU itself stays unprivileged.
- A Bridged apply can take the host's connection away for a few seconds. The dialog says so before the password prompt.

## Not possible in the Flatpak

The sandbox can't run `pkexec` on the host (`flatpak-spawn --host` was refused in M11.6), and the
bundled QEMU's helper isn't setuid. The Flatpak stays NAT only and says so in Preferences → Network.

## Decisions (user, 2026-12-26)

| Question | Choice |
|---|---|
| Bridged | **B1**: host bridge through NetworkManager or systemd-networkd, Ethernet only |
| Shared | **S1** only (libvirt's `virbr0` isn't offered) |
| Privileged step | **P1** `pkexec /bin/sh -c`; P2 (polkit policy and helper) is a possible later improvement |
| Testing | Nothing real on the agent's machine: unit tests on recorded output and generated files; real runs at the review |
