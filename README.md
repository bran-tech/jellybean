# Jellybean

A desktop virtual machine manager for macOS and Linux, built on [QEMU](https://www.qemu.org/).
It runs **ARM (AArch64)** and **x86_64** guests side by side. Guests of your CPU's architecture
run at near-native speed (Apple's Hypervisor framework on a Mac, KVM on a Linux PC); the others
run under emulation.

![The Jellybean main window](docs/img/main-window.png)

> **Status:** version 0.1.0 for macOS; Linux support is in progress (M11). See
> [`PLAN.md`](PLAN.md) for milestones.

**📖 [User manual](docs/manual.md)**: creating and running VMs, the console, networking, shared
folders, snapshots, Windows, shortcuts, troubleshooting.

## Features

- A setup assistant for Linux, Windows and other guests, from an ISO or an existing disk image
- A console window with clipboard sharing, dynamic resolution and CD swapping
- NAT with port forwards, and Shared or Bridged networks (up to 8 cards per VM)
- Shared folders (virtio-9p), snapshots with memory state, full and linked clones
- Export and import as one compressed file
- Windows 11 support (software TPM, Secure Boot on x86)

## Requirements

- macOS 13 or later (Apple Silicon recommended)
- QEMU 8.2 or later: `brew install qemu`
- Optional, for Windows 11: `brew install swtpm`

On Linux (x86_64; Ubuntu 26.04 is the reference): WebKitGTK 4.1, QEMU 8.2 or later with its UEFI
firmware (OVMF, AAVMF) and, for Windows 11, swtpm. Shared and Bridged networks also need pkexec
(polkit) and dnsmasq, and Bridged needs NetworkManager or systemd-networkd on a wired port. The
`.deb` pulls them all in. KVM needs your user in the `kvm` group.

## Install

1. `brew install qemu`
2. Open `Jellybean_<version>_<arch>.dmg` and drag **Jellybean** to **Applications**. There is no
   download page yet. Build the DMG yourself (see [below](#build-from-source)).
3. The app is not signed with a Developer ID, so on the first launch of a downloaded copy, macOS
   blocks it. Click **Done** (macOS 13–14: **Cancel**), then go to **System Settings → Privacy &
   Security** and click **Open Anyway**. You only do this once.
4. If something is missing, Jellybean shows a setup checklist with the commands. Then click **Create
   your first VM**. See [Trying it with a small Linux](docs/manual.md#trying-it-with-a-small-linux).

To uninstall, drag the app to the Trash. Your VMs are in
`~/Library/Application Support/Jellybean/VMs`. Delete that folder too if you no longer need them.

### Install on Linux

> 🚧 Planned for M11: the packages build, but haven't been tried on a desktop yet.

There is no download page yet. Build the `.deb` ([below](#building-on-linux)), then:

```sh
sudo apt install ./target/release/bundle/deb/Jellybean_0.1.0_amd64.deb
sudo usermod -aG kvm $USER    # then log out and back in, for KVM
```

Start **Jellybean** from the applications menu. VMs go to `~/.local/share/Jellybean/VMs`. To
uninstall: `sudo apt remove jellybean`.

The Flatpak brings its own QEMU, firmware and swtpm. Build it with `flatpak-builder` (see the
header of `packaging/flatpak/dev.jellybean.app.yml`).

## Build from source

Prerequisites: Rust 1.95+ (with `rustfmt`, `clippy`), Node.js 22.12+ and npm, Xcode Command Line
Tools, and QEMU.

```sh
npm install           # dependencies
npm run tauri dev     # run in development mode
scripts/check.sh      # all formatters, linters and tests
scripts/build-dmg.sh  # release app + DMG in target/release/bundle/
```

### Building on Linux

Prerequisites on Ubuntu 26.04 (other distributions: the same libraries under their names), plus
Rust and Node.js as above:

```sh
# build
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libxdo-dev libssl-dev librsvg2-dev
# run: QEMU, UEFI firmware, software TPM
sudo apt install qemu-system-x86 qemu-system-arm qemu-utils ovmf qemu-efi-aarch64 swtpm swtpm-tools
# KVM access (then log out and back in)
sudo usermod -aG kvm $USER
```

`scripts/check.sh` stops early and names the missing package if the build libraries aren't there.
Its Playwright step needs WebKit's libraries once: `sudo npx playwright install-deps webkit`.
`npm run tauri build -- --bundles deb` builds the `.deb` in `target/release/bundle/deb/`. CI
(`.circleci/config.yml`) runs `scripts/check.sh` and builds the `.deb` and the Flatpak.

### Signing (macOS)

The DMG is signed ad hoc. With an Apple Developer ID, `scripts/sign-notarize.sh` builds a signed and
notarised one instead (see the script's header for setup). The version comes from `Cargo.toml` and
must match `package.json`.

| Command | What it does |
|---|---|
| `npm run lint` / `npm run typecheck` | ESLint + Prettier / `vue-tsc` |
| `npm run format` / `npm run format:rust` | Format UI / Rust code |
| `npm test` / `cargo test --workspace` | UI tests (Vitest) / Rust tests |
| `npm run e2e` | End-to-end UI tests in WebKit (first run `npx playwright install webkit`) |
| `npm run screenshots` | Regenerate the screenshots in `docs/img/` |
| `UPDATE_BINDINGS=1 cargo test -p jellybean bindings` | Regenerate `ui/src/bindings.ts` after IPC changes |

Layout: `crates/jellybean-core` (VM model, host detection), `crates/jellybean-qmp` (QMP client),
`src-tauri` (app and IPC commands), `ui` (Vue 3 front end), `e2e` (end-to-end tests).
More in [`docs/architecture.md`](docs/architecture.md).
