# Jellybean architecture

This is how the pieces fit together. For using the app, see the [manual](manual.md); for
the plan and decisions, see [PLAN.md](../PLAN.md) and [docs/decisions](decisions/).

## Overview

```
┌──────────────── Jellybean.app (one process) ────────────────┐
│  WebView: Vue 3 UI (ui/)                                    │
│    views · components · Pinia stores                        │
│         │  invoke(command)        ▲  events                 │
│         ▼                         │                         │
│  Tauri shell (src-tauri/): IPC commands, menus, windows     │
│         │                                                   │
│  jellybean-core (crates/jellybean-core): no GUI             │
│    library · config · qemu args · runner · host · snapshots │
│         │ QMP (jellybean-qmp)                               │
└─────────┼───────────────────────────────────────────────────┘
          │ unix sockets, pid files, log files in each bundle
   ┌──────┴───────┐   ┌──────────────┐
   │ qemu-system-*│ … │ qemu-system-*│   one process per running VM
   │  (+ swtpm)   │   │              │   (Homebrew QEMU, own process group)
   └──────────────┘   └──────────────┘
```

QEMU always runs as a separate program, started with an argument vector. A shell string is never
used. Jellybean does not link QEMU, and it does not ship QEMU: see
[qemu-distribution.md](decisions/qemu-distribution.md).

## Crates

| Crate | Path | What it holds |
|---|---|---|
| `jellybean-core` | `crates/jellybean-core` | Everything testable without a window. `config` (the `VmConfig` model, `vm.toml`, presets, validation), `library` (bundles: create, clone, rename, delete, export/import archives, move the library), `qemu` (config + host facts → QEMU argument vector; pure functions), `runner` (supervisor, run states, pid lock, logs, serial tail, ports, stats, swtpm, CD media), `host` (finding QEMU, version, accelerators, firmware, CPU and memory, swtpm; vmnet sockets, bridgeable interfaces and the managed socket_vmnet daemons in `vmnet_service`, see `docs/decisions/vmnet-service.md`; Linux ports in `links` and the bridges in `linux_net`, see `docs/decisions/linux-networking.md`), `disk` (`qemu-img`), `snapshot`, `prefs`, `paths`, `diagnostics` |
| `jellybean-qmp` | `crates/jellybean-qmp` | Async QMP client on a unix socket: greeting and capabilities, commands with ids, a broadcast of events, typed helpers (`query-status`, `stop`, `cont`, `system_powerdown`, …) |
| `jellybean` | `src-tauri` | The Tauri app. IPC commands grouped by area (`commands`, `vms`, `prefs`, `network`, `snapshots`, `runner`, `serial`, `terminal`, `windows`), the native menu bar (`menu`), quitting with running VMs (`quit`), shared state (`state`) |

The UI is in `ui/`, written in Vue 3 with the Options API, Pinia stores and TypeScript:
- `views/`: home, VM page.
- `components/`:
  - `shell` (sidebar, toolbar, palette, setup checklist);
  - `detail` (VM page tabs);
  - `settings` (settings tabs);
  - `wizard` (New VM);
  - `console` (screen and terminal);
  - `prefs`;
  - `ui` (the design-system components);
  - `art`.
- `stores/`: `vms`, `wizard`, `settings`, `console`, `snapshots`, `stats`, `ops`, `prefs`,
  `toasts`, `layout`, `app`.
- `theme/tokens.css`: the Bran.Tech design tokens.

## IPC

- **Commands.** The UI calls Rust through Tauri commands. `tauri-specta` turns the Rust signatures
  and types into `ui/src/bindings.ts`, so both sides share one typed API. Regenerate it with
  `UPDATE_BINDINGS=1 cargo test -p jellybean bindings`; a debug run of the app also does it.
  Errors reach the UI as an `ErrorPayload` `{ kind, message }`. `ui/src/notify.ts` turns them into
  toasts.
- **Events.** Rust pushes changes to the UI:

  | Event | When |
  |---|---|
  | `VmStateChanged` | run state, and how the VM runs |
  | `VmStats` | CPU/memory every 2 s |
  | `VmSerial` | serial text |
  | `VmTerminal` | interactive serial |
  | `VmThumbnail` | last screen |
  | `VmMedia` | CD tray |
  | `OpProgress` | long copies: clone, export, import, library move |
  | `LibraryChanged`, `PreferencesChanged` | sent so every window updates |
  | `MenuAction` | a menu-bar click, sent to the window that should handle it |
  | `ShowVmSettings` | a console window asks the main window to show a VM's Settings tab |

  The `vms` store subscribes once in `App` and keeps per-VM state for every view.

## Process model

- **Supervisor** (`runner::supervisor`). Each start goes through these steps:
  1. Take the bundle's pid lock: `run/qemu.pid` (one QEMU per bundle).
  2. Pick the accelerator: HVF when the guest arch matches the host, otherwise TCG.
  3. Reserve the console ports, and start `swtpm` if the VM has a TPM.
  4. Build the arguments, then spawn `qemu-system-<arch>` in its own process group. Its stdout and
     stderr go to `logs/qemu-<timestamp>.log`.
  5. Connect QMP on `run/qmp.sock`. QMP events and replies drive the run state (`starting →
     running ⇄ paused → stopping → stopped`, or `crashed` with the log's last lines).
- **Adoption.** VMs keep running when the app quits; the default can be changed on quit. On the
  next launch the app finds live pid files, checks that the process really is QEMU, and reconnects
  QMP. The screen ports come back from `run/console.json`.
- **Console.**
  - **Screen:** QEMU serves VNC with a WebSocket on 127.0.0.1, using a random password per boot
    that is set over QMP. Each VM's console window runs noVNC against it.
  - **Serial:** QEMU writes `run/serial.log`, which the app tails. The interactive Terminal tab is
    a bridge to `run/serial.sock`.
- **Snapshots.** While a VM runs, they are QMP `snapshot-save/load/delete` jobs and include
  memory. While it is stopped, `qemu-img snapshot` runs on each qcow2 image.
- **Networking.** Each card in `vm.toml`'s `[[networks]]` becomes one `-netdev`/`-device` pair
  (`net0`, `net1`, …): user-mode NAT with its forwards, or `-netdev stream` on a socket_vmnet unix
  socket (macOS), or `-netdev bridge` on a host bridge through `qemu-bridge-helper` (Linux;
  `vmnet::HostNet`). The socket_vmnet daemons run as root under launchd, outside the app.
  Preferences → Network installs them through one `osascript … with administrator privileges`
  call, whose script is built and tested in `host::vmnet_service`. On Linux the same commands
  run one `pkexec /bin/sh -c` script from `host::linux_net` (systemd units, dnsmasq, nftables,
  NetworkManager or networkd; `docs/decisions/linux-networking.md`), and `host::links` reads the
  ports from `ip -j`. QEMU itself never runs as root.
- **Long operations** (clone, export, import, library move) run on background tasks and report
  through `OpProgress`.

## Platforms

macOS (Apple Silicon or Intel) and Linux (x86_64) share all code; the differences are small and
sit behind `cfg!(target_os)` or `isMac()` in the UI:

| | macOS | Linux |
|---|---|---|
| Native accelerator | `hvf` | `kvm`: counted only when `/dev/kvm` opens read-write (`host::accel::kvm_status`) |
| QEMU search | `PATH`, `/opt/homebrew/bin`, `/usr/local/bin` | `PATH`, `/usr/bin`, `/usr/local/bin`; the Flatpak's `/app/bin` |
| UEFI firmware | `edk2-*.fd` by name in `<prefix>/share/qemu` | the same, then QEMU's firmware descriptors (`host::firmware`; `/usr/share/qemu/firmware/*.json`) |
| Install hints | `brew install …` | apt / dnf / pacman from `os-release` (`host::os::linux_family`); none in a Flatpak |
| Networks | NAT, Shared and Bridged (socket_vmnet) | NAT; Shared and Bridged (Ethernet) as host bridges through `qemu-bridge-helper`, set up with pkexec; none in the Flatpak |
| Menus and keys | the app menu, ⌘ shortcuts | no macOS-only items, Ctrl/Alt/Shift labels, Ctrl+B, F11 (`menu::entries`, `platform.ts`) |
| Show in Finder / File Manager | `open -R` | D-Bus `FileManager1.ShowItems`, falling back to `xdg-open` |
| Packages | `.dmg` | `.deb` (depends on the distro's QEMU), Flatpak with its own QEMU (`packaging/flatpak`) |

Emulated ARM guests use `-cpu neoverse-n1` on any host (`qemu::TCG_ARM_CPU`): `max` stalls edk2
under TCG.

## Files

- **App data:** `~/Library/Application Support/Jellybean/`, holding `preferences.toml` and the
  default library `VMs/`. On Linux (XDG): the library in `~/.local/share/Jellybean/VMs/`
  (`$XDG_DATA_HOME`), preferences in `~/.config/Jellybean/preferences.toml` (`$XDG_CONFIG_HOME`).
- **System-wide (only when Shared/Bridged networks are on):** `/Library/Application Support/Jellybean/vmnet/socket_vmnet`,
  `/Library/LaunchDaemons/dev.jellybean.vmnet.*.plist`, sockets `/var/run/dev.jellybean.vmnet.*`.
  On Linux: `/etc/systemd/system/jellybean-net-*.service`, `/etc/jellybean/net/`,
  `/var/lib/jellybean/net/`, `/etc/qemu/jellybean.conf`, and for a bridged port NetworkManager's
  `jellybean-*` connections or `/etc/systemd/network/05-jellybean-*`.
- **A VM** is a bundle folder `<name>.jellybean/`:
  - `vm.toml`: configuration, schema-versioned and migrated on load; drive paths are relative.
  - `disks/`
  - `efi/vars.qcow2`
  - `tpm/`
  - `logs/`
  - `run/`: pid, sockets and console ports while the VM runs; the last serial log and thumbnail
    after it stops.
- **Exports** are one `.jellybean.tar.zst` file: the bundle without `run/` and `logs/`. A linked
  clone's disks are flattened into it. Import unpacks it as a new VM.

## Testing

`scripts/check.sh` runs these; tests that need real QEMU and ISOs are `#[ignore]`d:
- `cargo fmt`, `clippy -D warnings` and `cargo test`. These include golden QEMU command lines
  (`insta`), and real-QEMU tests that need QEMU on the machine.
- ESLint/Prettier, `vue-tsc`, Vitest with axe checks, and Playwright in WebKit against a fake
  backend (`e2e/`).

The ignored tests:
- boot Alpine to the login prompt (`boot_alpine`);
- benchmarks (`bench_*`);
- the guest compatibility matrix (`compat`).

Run them with `--ignored` after `scripts/fetch-test-images.sh`. Images live in
`~/.cache/jellybean-test`.

## Building and releasing

- `scripts/build-dmg.sh`: release app and DMG, signed ad hoc.
- `scripts/sign-notarize.sh`: Developer ID signing and notarisation (not used yet).
- `npm run screenshots`: the images in the README and manual.

The version lives in `Cargo.toml` (`[workspace.package]`), with `package.json` kept equal.
