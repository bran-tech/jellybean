# Changelog

All notable changes to Jellybean. Versions follow [Semantic Versioning](https://semver.org).

## Unreleased

### Linux

- **Jellybean builds and runs its tests on Linux** (x86_64, Ubuntu 26.04 reference). x86_64
  guests run natively with KVM, ARM guests are emulated. QEMU, firmware and swtpm come from the
  distribution (or with the Flatpak).
- **Host detection:** UEFI firmware through QEMU's firmware descriptors (Ubuntu's OVMF/AAVMF,
  Secure Boot included); KVM counts only when `/dev/kvm` opens, and the setup checklist tells a
  missing `kvm` group from an unloaded module or virtualisation turned off; install commands
  for apt, dnf and pacman; the OS and CPU name on About this host and in diagnostics.
- **Desktop:** Ctrl/Alt/Shift shortcut labels, Ctrl+B for the sidebar and F11 for full screen,
  no macOS-only menu items; "Show in File Manager" selects the VM's folder; preferences in
  `~/.config/Jellybean`, VMs in `~/.local/share/Jellybean/VMs`.
- **Networking:** NAT with port forwards, and **Shared and Bridged networks** set up in
  Preferences → Network with one password prompt (pkexec). A shared network is a bridge
  `jb-<name>` with dnsmasq and nftables NAT; a bridged one puts a wired port on a bridge
  `jbbr-<port>` through NetworkManager or systemd-networkd, keeping its MAC address (Wi‑Fi can't be
  bridged on Linux). Both are systemd units that come back after a reboot. VMs join through
  `qemu-bridge-helper` (`-netdev bridge`), made setuid for the `kvm` group. Docker, firewalld and ufw
  get rules for the bridges. Starting a VM whose network isn't set up offers to set it up. The
  Flatpak stays NAT only. The `.deb` recommends `dnsmasq-base` and `pkexec`.
- **Packages:** a `.deb` that depends on the QEMU, firmware and swtpm packages; a Flatpak
  manifest with its own QEMU and swtpm (`packaging/flatpak`); a CircleCI workflow that tests
  and builds both.
- Emulated ARM guests use `-cpu neoverse-n1` by default (`max` stalled in the firmware under TCG).
- The serial terminal connects to VMs with long socket paths (also on macOS).

### Keyboard

- **Keyboard layouts.** Settings → Display → Keyboard: **Keys typed** is *Physical keys* (by
  position; the guest's layout decides, as before) or *Characters* (you get the character typed
  on the Mac when the guest's layout has it: the console presses that layout's key with the
  Shift or AltGr it needs, from QEMU's keymap). Option is Alt for non-character keys.
  **Guest keyboard layout** picks one of QEMU's 34 keymaps (also passed as `-k`). Stored as `keyboard_layout` / `keyboard_input` under `[display]`;
  older VMs get `en-us` and Physical keys.
- **Type Clipboard** in the console's Send keys menu types the Mac clipboard's text as key
  presses on the guest keyboard layout, with Shift and AltGr as needed. Characters the layout
  lacks are left out, and a message says how many. For installers and guests without a
  clipboard agent.

### Networking

- **Several network cards per VM** (up to 8), each with its own network, model, MAC address and
  port forwards. `vm.toml` schema 2 (`[[networks]]`); older VMs are upgraded when they load.
- **Shared and Bridged networks without Terminal.** Preferences → Network installs socket_vmnet
  (via Homebrew) and Jellybean's own launch daemons after one macOS password dialog. Bridged
  networks are offered per Mac interface (Wi-Fi, Ethernet…). They stay on after a restart, and
  **Remove all…** uninstalls them.
- Starting a VM whose network isn't set up offers to set it up, then starts the VM. Settings →
  Network has the same **Set up …** button and a menu of the Mac's interfaces.
- **Several shared networks**, each with its own subnet: name, gateway, mask and DHCP range end, set
  in Preferences → Network. A Shared card picks one (`default` unless set).
- Preferences → Network explains NAT, Shared and Bridged behind a **?** icon.
- Mode names: **NAT**, **Shared (vmnet)**, **Bridged**. "No network" is now a VM without cards.

### Look

- The jellybeans art above Preferences is 20 % smaller. The VM page header is 10 % lower and no
  longer repeats the state under the name (the terminal line shows it).

## 0.1.0 — 2026-12-23

First release. macOS only (Apple Silicon DMG; Intel Macs build from source), with QEMU from
Homebrew.

### Virtual machines

- ARM (AArch64) guests run natively with Hypervisor.framework. x86_64 guests run emulated (TCG),
  or natively on an Intel Mac.
- **New VM assistant**: virtualize or emulate, OS presets (Linux, Windows 11, other), boot ISO or an
  existing disk image, cores and memory, disk size, optional shared folder, summary.
- **Settings tab** with General, System, Boot, Drives, Display, Network, Sharing and Advanced
  (including a read-only preview of the QEMU command line). It marks unsaved changes and saves
  with ⌘S.
- **Start, pause, resume, shut down, reset and force stop.** VMs keep running when the app quits,
  and Jellybean reconnects to them on the next launch.
- **Clone** (full or linked), **Move to Trash**, **Export** / **Import** as one
  `.jellybean.tar.zst` file, and **Add Existing VM** from any folder.
- **Snapshots** while the VM is running (with memory) or stopped.

### Console and devices

- **Console window per VM:**
  - the screen through a built-in VNC client, with mouse, keyboard and clipboard;
  - an interactive serial terminal;
  - send keys, screenshots, scaling and full screen.
- **CD/DVD:** swap ISOs while the VM runs, and eject.
- **Networking:**
  - shared NAT with port forwarding;
  - no network;
  - experimental vmnet shared/bridged through socket_vmnet.
- **Shared folders** (virtio-9p, optionally read-only).
- **TPM 2.0** (swtpm) and **Secure Boot** for Windows 11. Windows 11 on ARM and x86 presets.
- Live CPU and memory graphs.

### App

- **Main window:**
  - sidebar with search, sort and keyboard navigation;
  - VM page with Overview, Settings, Snapshots, Serial, Screen and Logs;
  - Bran.Tech design.
- **Native menu bar**, **⌘K command palette** and a keyboard shortcuts list.
- **Preferences:** theme, new-VM defaults, what quitting does, shutdown timeout, logs kept,
  library location (with a move), and the QEMU folder.
- **First-run setup checklist** for QEMU, UEFI firmware and swtpm.
- **Logs tab** with warnings marked, and **Copy Diagnostics** for bug reports.
- **Accessibility:** keyboard access everywhere, with axe checks in the tests.

### Known limitations

- The app is signed ad hoc, not with a Developer ID. The first launch needs **Open Anyway** in
  System Settings.
- There are no Linux or Windows builds yet.
- A Windows 11 install has not been tested end to end yet: there was no Windows ISO to test with.
- vmnet modes have not been verified end to end.
