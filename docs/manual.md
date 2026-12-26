# Using Jellybean

The user manual. For installing and building, see the [README](../README.md).

## Contents

- [The main window](#the-main-window)
- [Check your host](#check-your-host)
- [Creating a VM](#creating-a-vm)
- [Running a VM](#running-a-vm)
- [Trying it with a small Linux](#trying-it-with-a-small-linux)
- [The console](#the-console)
- [VM settings](#vm-settings)
- [CDs and ISOs](#cds-and-isos)
- [Networking](#networking)
- [Shared folders](#shared-folders)
- [Snapshots](#snapshots)
- [Cloning and deleting](#cloning-and-deleting)
- [Exporting and importing](#exporting-and-importing)
- [Installing Windows](#installing-windows)
- [Native vs emulated](#native-vs-emulated)
- [Preferences](#preferences)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Where VMs are stored](#where-vms-are-stored)
- [Troubleshooting](#troubleshooting)

---

## The main window

![The main window: VM list on the left, the selected VM's page on the right](img/main-window.png)

**Sidebar** — every VM with its OS mark, architecture tag (**ARM** terracotta, **x86** brown), state
and status dot (green running, ochre paused or busy, red crashed).

- **Search** by name, OS (`linux`, `windows`, `bsd`) or architecture (`arm`, `x86`, …); every word
  must match. **Sort** (arrows button) by **Name**, **Last used** or **Status**.
- **Right-click** a VM for Start, Shut Down, Pause/Resume, Open Console, Edit Settings…, Clone…,
  Attach ISO…, Import Disk…, Export…, Show in Finder and Move to Trash…. Actions that don't fit the
  VM's state are greyed out.
- **Keyboard** — **↑**/**↓** select, **Return** starts, **⌫** moves to the Trash.
- Drag the right edge to resize (double-click resets). **⌃⌘S** hides or shows the sidebar; below
  700 px window width it hides by itself.
- At the bottom: **Preferences** and **About this host**.

**Toolbar** — **New VM** (+), **Import** (open box), and for the selected VM **Start** (▷),
**Shut down** (□) and **Settings** (sliders).

**Command palette** (**⌘K**) — type a VM's name to open it, *start debian* or *shut ubu* to run an
action, or *new*, *import*, *prefs*.

**VM page** — a header with the VM's name, state and **Native · HVF** / **Emulated · TCG**, the round
**Start** / **Shut down** button and **Pause**, **Reset**, **Force stop**. Below it, tabs:

| Tab | Shows |
|---|---|
| **Overview** | Specifications (arch, CPU, memory, networks and port forwards, firmware, drives with used space), an **Activity** card with CPU and memory of the last two minutes while it runs, and **Notes** (saved as you type, also while running) |
| **Settings** | See [VM settings](#vm-settings) |
| **Snapshots** | See [Snapshots](#snapshots) |
| **Serial** | The guest's serial console, live |
| **Screen** | The VM's screen, renewed every 5 s; click it to open the [console](#the-console) |
| **Logs** | QEMU's log of each start, warnings and errors marked. **Copy Diagnostics** copies a bug report (versions, `vm.toml`, end of the log) |

If QEMU or its firmware is missing, the main pane shows a **setup checklist** with the command to
run for each item, a **Copy** button and **Check again**.

## Check your host

**About this host** (bottom of the sidebar) shows:

- **QEMU** — version and binary paths (searched in `PATH`, then `/opt/homebrew/bin` and
  `/usr/local/bin` on macOS, `/usr/bin` and `/usr/local/bin` on Linux).
- **ARM / x86_64 guests** — the accelerators available and whether each runs **Native** or
  **Emulated**.
- **UEFI firmware** — the `edk2-*.fd` files (on Linux the distribution's OVMF/AAVMF files, found
  through QEMU's firmware descriptors in `/usr/share/qemu/firmware`). Missing Secure Boot files
  only mean no Secure Boot for that architecture (Homebrew's QEMU has it for x86 only).
- **KVM** (Linux) — whether you may use `/dev/kvm`. If not, the setup checklist shows the fix,
  usually `sudo usermod -aG kvm $USER`, then log out and back in. Without KVM, VMs still run,
  emulated.
- **Optional tools** — `swtpm`, for Windows 11.
- **Resources** — CPUs, memory, free disk space.

To use another QEMU, pick its folder in **Preferences → QEMU**, or set `JELLYBEAN_QEMU_DIR` for one
run: `JELLYBEAN_QEMU_DIR=/path/to/qemu/bin npm run tauri dev`.

## Creating a VM

![The New VM assistant, first step: Virtualize ARM or Emulate x86_64](img/new-vm.png)

**New VM** (+, or ⌘N) opens the assistant. Click a step on the left to go back.

1. **Virtualize or emulate** — Virtualize runs your Mac's architecture at near-native speed;
   Emulate runs the other one, several times slower.
2. **Operating system** — Linux, Windows or Other. This sets suitable cores, memory, devices and
   disk size.
3. **Boot media** — an installer/live ISO, an **existing disk image** (`.qcow2`, `.img`, `.vmdk`,
   `.vdi`, `.vhdx`; copied, the original stays untouched), or nothing. x86 VMs can choose BIOS
   instead of UEFI.
4. **CPU & memory** — up to your Mac's cores and 80 % of its memory.
5. **Storage** — disk size (default 64 GB). The disk only uses the space the guest writes.
6. **Shared folder** (optional) — see [Shared folders](#shared-folders).
7. **Summary** — name, icon, and a **Change** link for each choice. Click **Create**.

When it's done the VM opens and Jellybean offers **Start now**. To add a disk image to an existing
VM later: right-click → **Import Disk…**.

## Running a VM

- **Attach ISO…** (right-click, VM stopped) puts an installer in the CD drive.
- **Start** — round button, ▷, or **Return** in the sidebar. The [console](#the-console) opens.
- **Pause** / **Resume** — freeze and continue.
- **Reset** — hard restart (asks first).
- **Shut down** — presses the guest's power button and waits for the shutdown timeout (60 s by
  default). If the guest doesn't power off, **Force stop** turns red.
- **Force stop** — ends QEMU at once, like pulling the plug (asks first).

While a VM runs only its **Notes** can be changed.

If QEMU exits with an error or is killed, the VM shows **Crashed** with the exit code and the last
log lines; **Open full log** and **Copy** help with the details.

**Quitting with VMs running** asks: **Keep Running** (they continue in the background and Jellybean
reconnects next time), **Shut Down**, or **Cancel**. Set a default in Preferences → Behaviour.

## Trying it with a small Linux

```sh
scripts/fetch-test-images.sh
```

This downloads the Alpine "virt" ISOs (~180 MB) to `~/.cache/jellybean-test/`. Create a Linux VM,
right-click → **Attach ISO…** and pick `alpine-virt-aarch64.iso` (or `-x86_64.iso` for an emulated
VM; press **⇧⌘G** in the file dialog and type the path). Start it: Alpine shows `localhost login:`
after a few seconds. Log in as `root`, no password.

`scripts/e2e.sh` boots both ISOs headless and checks for the `login:` prompt.

## The console

Every VM with a screen has a console window, which opens when the VM starts. To reopen it:
right-click → **Open Console**, or click the **Screen** tab. It reconnects by itself if the guest
resets its display.

| Toolbar button | What it does |
|---|---|
| **Screen** / **Terminal** | Guest screen, or its serial port as an interactive terminal |
| Power | Shut Down, Reset, Force Stop… |
| Pause / Resume | Freeze and continue |
| ⌃⌥⌦ | Send Ctrl+Alt+Del |
| Keyboard | **Type Clipboard** (types the Mac clipboard's text as key presses), and **send keys** the Mac would catch: Ctrl+Alt+Backspace, Ctrl+Alt+F1…F7, Alt+Tab, Alt+F4, Windows key, Print Screen |
| Disc | Choose Disc Image… / Eject, per CD drive |
| Camera | Save a screenshot as PNG |
| Pointer | Capture mouse (release with **⌃⌥**) |
| Fit / 1:1 / Full screen | Scaling, remembered per VM |

- **Fit to window** scales the screen; Linux guests with the VirtIO GPU (the default) also change
  resolution to match the window.
- **Mouse** works without capture (USB tablet). Capture only for guests that need it.
- **Keyboard** — how keys reach the guest is set in **Settings → Display → Keyboard**:
  - **Physical keys** (default): keys go by position and the guest's own layout decides the
    character. Set the guest's layout to match your Mac's (Alpine: `setup-keymap de de`).
  - **Characters**: you get the character you typed on the Mac, even when the guest uses a
    different layout. Jellybean presses the key for it on the guest's layout, with Shift or
    AltGr as that layout needs. Set **Guest keyboard layout** to the layout set inside the
    guest. A character the guest's layout doesn't have goes by key position. Option is the
    guest's Alt for keys that don't type a character (Option+Tab is Alt+Tab). With Ctrl or ⌘
    held, a letter goes as the guest's key for that letter, so shortcuts follow the letter.
    Dead keys (accents typed in two steps) may not work: type the accented letter directly
    or use Physical keys.

  ⌘ is the guest's Super/Windows key in both modes.
- **Type Clipboard** types text where the clipboard can't go (installers, text consoles,
  guests without an agent). Capitals, symbols and accented letters come out right when
  **Guest keyboard layout** matches the layout inside the guest. Characters that layout
  doesn't have are left out, and a message says how many. Up to 10,000 characters.
- **Clipboard** (text only) needs the SPICE agent in the guest, then log out and in again:
  ```sh
  sudo apt install spice-vdagent     # Debian / Ubuntu
  sudo dnf install spice-vdagent     # Fedora
  ```
- **Closing** the console of a running VM asks **Keep Running** or **Shut Down**.

## VM settings

![The Settings tab: sections on the left, the System section on the right](img/vm-settings.png)

Open the VM page's **Settings** tab (or ⌘I, the toolbar's sliders, right-click → Edit Settings…).
The VM must be stopped to change anything except Notes.

| Section | Contains |
|---|---|
| **General** | Name (also renames the folder), OS, icon, notes |
| **System** | Cores, memory, **Acceleration** (Automatic / Hypervisor only / Always emulate), machine type, CPU model |
| **Boot** | UEFI or BIOS (x86), **Secure Boot**, **TPM 2.0** (needs `swtpm`), boot order (drag) |
| **Drives** | Interface and size per drive; Choose ISO / Eject; **New disk…**, **Resize…** (grow only), add or remove drives. Disk changes apply at once |
| **Display** | Display device, **Screen over VNC** (off = headless), and **Keyboard**: Physical keys or Characters, and the guest's keyboard layout |
| **Network** | Up to 8 cards; see [Networking](#networking) |
| **Sharing** | Shared folders and the commands to mount them |
| **Advanced** | The exact QEMU command line, with **Copy** |

Sections with unsaved changes get a red dot. **Save** (⌘S) or **Revert**. Errors (empty name,
duplicate port or MAC, invalid tag) are shown next to the field and block saving.

## CDs and ISOs

- VM stopped: right-click → **Attach ISO…**, or Settings → Drives → **Choose ISO…**.
- VM running: the console's **Disc** button → **Choose Disc Image…** / **Eject**. The guest sees a
  disc change (Linux: `mount /dev/sr0 /mnt`).

Discs are read-only and stay inserted across restarts.

## Networking

![Settings → Network with a NAT card (port forward 2222 → 22) and a Bridged card](img/vm-network.png)

Each card is one network interface in the guest, in list order. New VMs get one NAT card.

| Network | The guest gets | Setup |
|---|---|---|
| **NAT** | Internet and your computer; nothing connects in except port forwards | None |
| **Shared** (macOS: **Shared (vmnet)**) | Its own address on a private network your computer can reach (`192.168.107.x` by default) | Once, in Preferences → Network |
| **Bridged** | An address from your router, like any computer on your LAN | Once per interface, in Preferences → Network. Linux: wired Ethernet only |

### Port forwards (NAT)

Add a forward to a NAT card, e.g. TCP host `2222` → guest `22`, then:

```sh
ssh -p 2222 user@localhost
```

Forwards listen on `127.0.0.1` only. If a host port is taken, the VM won't start and the message
names the port (`lsof -nP -iTCP:2222` shows who has it).

### Shared and Bridged networks

Both are set up once in **Preferences → Network**, with one password prompt per change. They stay
on after a restart until you remove them. Then pick **Shared** or **Bridged** for a card in
Settings → Network, and find the guest's address with `ip addr` in the guest.

Shortcut: a card whose network isn't set up shows **Set up …**, and starting such a VM offers to set
it up. Both use the same password prompt.

#### On macOS

![Preferences → Network: socket_vmnet, a shared network and a bridged interface](img/prefs-network.png)

These go through **socket_vmnet**, a small open-source helper that runs as root. Jellybean sets it
up for you:

1. **Preferences → Network** → **Install socket_vmnet** (runs `brew install socket_vmnet`).
2. **Add shared network** — the first is `default` (gateway `192.168.107.1`, `/24`). Add more for
   separate private networks; subnets must be private and must not overlap.
3. Switch on **Bridged to …** for the Mac interfaces you want.
4. **Apply changes** and enter your password once.

The networks then show **Running**. **Remove all…** takes them away again.

What gets installed (and removed by **Remove all…**): a root-owned socket_vmnet copy in
`/Library/Application Support/Jellybean/vmnet/`, one launch daemon per network in
`/Library/LaunchDaemons/dev.jellybean.vmnet.*.plist`, sockets in `/var/run/dev.jellybean.vmnet.*`
and logs in `/var/log/dev.jellybean.vmnet.*.log`. A socket_vmnet started with `brew services` also
works.

#### On Linux

Shared and Bridged networks are host bridges. Each VM joins one through `qemu-bridge-helper`, which
comes with QEMU.

1. **Preferences → Network** → **This computer** lists what's needed: pkexec (the password prompt),
   dnsmasq (addresses on Shared networks), the bridge helper, and NetworkManager or
   systemd-networkd (for Bridged). If something is missing, the install command is shown; the
   `.deb` installs everything.
2. **Add shared network**: names have at most 12 characters on Linux. Subnets work as on macOS.
3. Switch on **Bridged to Ethernet (…)** for a wired port. Wi‑Fi can't be bridged on Linux; use
   Shared for a laptop on Wi‑Fi.
4. **Apply changes** and enter your password once.

While a port is first bridged, it loses its connection for a few seconds: the new bridge
`jbbr-<port>` takes over with the port's MAC address, and DHCP usually gives it the same address
(with systemd-networkd it can change, as networkd identifies itself by DUID). With systemd-networkd
the bridge always uses DHCP: a static address on the port isn't carried over.

VMs join the bridges through the bridge helper, which only members of the `kvm` group may run
(KVM needs that group too). **This computer** says when you're not in it:
`sudo usermod -aG kvm $USER`, then log out and back in.

What gets installed (and removed by **Remove all…**):

| What | Where |
|---|---|
| One systemd unit per network | `/etc/systemd/system/jellybean-net-shared-<name>.service`, `jellybean-net-bridged-<port>.service` |
| Shared network: bridge `jb-<name>`, dnsmasq and NAT settings | `/etc/jellybean/net/`, leases in `/var/lib/jellybean/net/` |
| Bridged port: NetworkManager connections or networkd files | `jellybean-br-<port>` / `jellybean-port-<port>`, or `/etc/systemd/network/05-jellybean-*` |
| Bridges VMs may join | `/etc/qemu/jellybean.conf`, included from `/etc/qemu/bridge.conf` |
| Bridge helper | made setuid root and runnable by the `kvm` group (Debian/Ubuntu: `dpkg-statoverride`, kept across upgrades). Left as it is by **Remove all…** |
| Firewall | when Docker, firewalld or ufw is on, rules that let the bridges' traffic through |

Status: `systemctl status 'jellybean-net-*'`. The Flatpak can't set these networks up: use the
`.deb`, or NAT.

## Shared folders

Settings → **Sharing** → add a Mac folder, give it a **tag**, optionally **Read-only**. It is shared
with the guest via virtio-9p on the next start. The Sharing tab shows the mount commands; for tag
`share`:

```sh
sudo mkdir -p /mnt/share && sudo mount -t 9p -o trans=virtio,version=9p2000.L,msize=524288 share /mnt/share
```

For every boot, add this to `/etc/fstab`:

```text
share /mnt/share 9p trans=virtio,version=9p2000.L,msize=524288,nofail 0 0
```

Files the guest creates belong to you on the Mac. Linux guests only (Windows has no driver). A
running VM with a mounted share can't take a snapshot.

## Snapshots

In the **Snapshots** tab:

- **Take Snapshot…** — of a running VM, it includes memory (the guest pauses briefly); of a stopped
  VM, disks only.
- **Restore** — a running VM jumps back at once (memory snapshots only). On a stopped VM the disks
  go back, and with memory the next **Start** resumes where it was. Later changes are lost.
- **Delete** — removes the snapshot, not the VM.

Snapshots live inside the qcow2 disk images, so they move with the VM. Raw disks (e.g. an imported
`.img`) block snapshots; the tab explains how to convert them.

## Cloning and deleting

- **Clone…** (right-click, stopped VM):
  - **Full copy** — independent, takes the full disk space.
  - **Linked clone** — instant and small, but reads from the original's disks: don't start, change
    or delete the original afterwards.

  The clone gets a new MAC address.
- **Move to Trash…** (or **⌫**) — the VM's folder goes to the macOS Trash. The dialog warns about
  linked clones that depend on it.

## Exporting and importing

- **Export…** (right-click, stopped VM) — one compressed `<Name>.jellybean.tar.zst` file with
  settings, disks, UEFI and TPM state. Linked clones are exported with full disks.
- **Import Exported VM…** (toolbar **Import**, ⌘O) — unpacks the file into your library. Importing
  a VM you already have makes a copy with a new identity and MAC.
- **Add Existing VM…** (⇧⌘O) — lists a `.jellybean` folder from anywhere (e.g. an external disk)
  without moving it. If the folder goes missing the VM shows **Can't open**; **Remove from
  Jellybean…** forgets it.

## Installing Windows

You need a Windows 11 ISO (ARM64 for Apple Silicon) and, for ARM, the *virtio-win* drivers ISO.

1. `brew install swtpm` (Windows 11 needs a TPM).
2. **New VM** → **Virtualize** → **Windows**.
3. **Boot media**: the Windows ISO, and the virtio-win ISO under **Drivers ISO**.
4. Keep the suggested values (≥ 4 GB memory, ≥ 64 GB disk) and **Create**.

The preset adds a software TPM, Secure Boot on x86 (setup mode, not enforced; ARM has none), and
devices Windows has drivers for. On ARM the network card is VirtIO: install its driver from the
virtio-win CD. If setup insists on internet, **Shift+F10** → `OOBE\BYPASSNRO` (untested in
Jellybean; see [compat.md](compat.md)).

Emulated x86 Windows works but takes hours to install; prefer ARM.

## Native vs emulated

On Apple Silicon, **ARM guests run natively** (near the Mac's speed) and **x86_64 guests are
emulated** (several times slower; desktops feel sluggish). On an x86_64 Linux PC it's the other
way round: x86_64 guests run natively with **KVM**, ARM guests are emulated. Prefer the ARM version of Linux, BSD or
Windows; use x86 for x86-only software and old systems. More emulated cores help parallel work, not
single tasks like booting.

Numbers: [performance.md](performance.md). Tested guests: [compat.md](compat.md).

## Preferences

**⌘,** or **Preferences** in the sidebar. Changes save at once.

| Tab | Settings |
|---|---|
| **General** | Appearance (System / Light / Dark); your own default cores and memory for new VMs |
| **Behaviour** | What quitting does with running VMs; shutdown timeout (5–600 s, default 60); QEMU logs kept per VM (default 5) |
| **Library** | Where VMs are stored; **Move…** moves them all (all VMs must be stopped) |
| **QEMU** | Automatic, or **Choose…** a folder with `qemu-system-*` |
| **Network** | socket_vmnet, shared and bridged networks; see [above](#shared-and-bridged-networks) |

## Keyboard shortcuts

Also in the app: **Help → Keyboard Shortcuts** (⌘/). On Linux, ⌘ is **Ctrl**, ⌥ is **Alt** and
⇧ is **Shift** (⌘K is Ctrl+K); the sidebar is **Ctrl+B** and full screen **F11**.

| Shortcut | Action |
|---|---|
| ⌘K | Command palette |
| ⌘N | New VM |
| ⌘O / ⇧⌘O | Import an exported VM / Add an existing VM folder |
| ⌘, | Preferences |
| ⌃⌘S | Show or hide the sidebar |
| ⌘R / ⇧⌘R | Start / Shut down the selected VM |
| ⌥⌘P / ⌥⌘R | Pause / Resume |
| ⇧⌘E | Open its console |
| ⌘I | Its settings |
| ⌘S | Save settings |
| ↑ ↓, ↩, ⌫ | In the VM list: select, start, move to the Trash |
| ⌃⌥ | Release a captured mouse |
| ⌃⌘F | Full screen |

**Tab** moves between controls, arrow keys within tabs and menus, **Esc** closes dialogs.

## Where VMs are stored

Each VM is a folder in `~/Library/Application Support/Jellybean/VMs/` on macOS,
`~/.local/share/Jellybean/VMs/` on Linux (or the folder set in Preferences → Library):

```
My Debian.jellybean/
├── vm.toml          # configuration (readable TOML)
├── disks/           # disk images (qcow2)
├── efi/vars.qcow2   # UEFI variables
├── logs/            # one QEMU log per start
├── tpm/             # software TPM state
└── run/             # sockets and pid while running; last serial log and screen after
```

The folder name follows the VM's name. Paths inside are relative, so you can move or back up a
folder as a whole. A `vm.toml` that can't be read shows as **Can't open** (hover for the reason).

## Troubleshooting

| Problem | Fix |
|---|---|
| Setup checklist instead of the VM list | Run the command shown, then **Check again**. QEMU elsewhere: Preferences → QEMU → Choose… |
| VM doesn't start or crashes | Read the error or crash panel and the **Logs** tab. For a bug report: **Copy Diagnostics** |
| "The … network is not set up" / "does not answer" | Preferences → Network: switch it on, or **Check again**. Or use NAT for that card |
| Password dialog cancelled | Nothing changed; click **Apply changes** again |
| Linux: "qemu-bridge-helper is not set up" | A QEMU upgrade replaced the helper (outside Debian/Ubuntu). Preferences → Network → **Apply changes** sets it up again |
| Linux: no password dialog appears | pkexec needs a polkit agent, which desktop sessions have. Over SSH or on a server there is none |
| Linux: a Shared guest gets no address | `systemctl status jellybean-net-shared-default` shows dnsmasq's error; another DHCP server on the same subnet is a common cause |
| "This VM has a TPM, but swtpm was not found" | `brew install swtpm` (Linux: `sudo apt install swtpm swtpm-tools`) |
| Linux: "Emulated" although the CPU has VT-x/AMD-V | The checklist's KVM row says why; usually `sudo usermod -aG kvm $USER`, then log in again |
| Linux: blank or white window | Start it with `WEBKIT_DISABLE_DMABUF_RENDERER=1 jellybean` (a WebKitGTK/GPU driver issue) |
| x86 guest is very slow | Expected under emulation; use the ARM version of the OS |
| VM shows "Can't open" | Hover for the reason; for an external VM, connect its disk or remove it |
| Mouse stuck in the console | Press **⌃⌥** |
