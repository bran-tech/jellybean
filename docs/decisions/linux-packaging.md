# Decision: how Jellybean ships on Linux

Status: **open: the user decides (M11.6.1)**. M11.6.2 builds what is chosen.

Jellybean on Linux uses the distribution's QEMU, UEFI firmware and swtpm (M11.2). The app
itself is one binary plus WebKitGTK, which every desktop distribution packages. The question is
which package formats the release offers.

## What was measured (Ubuntu 26.04.1, x86_64, Tauri 2.13)

`npm run tauri build -- --bundles deb` works without changes:

| Item | Value |
|---|---|
| `Jellybean_0.1.0_amd64.deb` | 7.1 MB (24 MB installed: the binary, a `.desktop` file, icons) |
| Depends (generated) | `libwebkit2gtk-4.1-0, libgtk-3-0` |
| Release build time | about 4 minutes (cold `target/`) |

Not yet right in that `.deb`: it doesn't pull in QEMU, and its description says "Hypervisor.framework".

## Options

### A. `.deb` (Debian, Ubuntu, Mint, Pop!_OS)

- **Dependencies:** apt installs QEMU and firmware with the app. Planned control fields:
  `Depends: qemu-system-x86, qemu-system-arm, qemu-utils, ovmf, qemu-efi-aarch64`,
  `Recommends: swtpm, swtpm-tools`. Then the setup checklist is green right after install,
  except for the `kvm` group.
- **Size:** small (7 MB). Updates come with a new `.deb`; there is no repository unless we
  host one.
- **Effort:** low. Tauri builds it; we add the dependency lines and a description that fits.

### B. AppImage (any distribution)

- **Dependencies:** none declared. The user installs QEMU with their package manager; the
  checklist shows the command.
- **Size:** large. Tauri bundles WebKitGTK and GTK into the image (typically 70–100 MB), and it
  downloads linuxdeploy from GitHub during the build.
- **Risk:** a bundled WebKitGTK is the most fragile part of Tauri on Linux. Mesa/GPU mismatches
  and blank windows on newer distributions are a known class of problem. It also needs FUSE 2
  (`libfuse2`), which is not installed by default on Ubuntu 22.04 and later.

### C. `.rpm` (Fedora, RHEL, openSUSE)

- Like A, with Fedora names: `qemu-system-x86, qemu-system-aarch64, qemu-img, edk2-ovmf,
  edk2-aarch64`, `Recommends: swtpm`. Tauri builds it (needs `rpm` installed on the build host).
- Untested here: no Fedora machine. It would ship as "best effort" until someone checks it.

### D. Flatpak (rejected)

- QEMU would have to run inside the sandbox (bundled, about 150 MB) or through
  `flatpak-spawn --host`. The first needs `/dev/kvm` and tap devices passed into the sandbox,
  and the second breaks the sandbox model. Either way the networking work in M12 gets much
  harder. Not worth it for now.

## Recommendation

**A now, B second, C when someone can test it.** The `.deb` covers the reference platform,
installs QEMU for the user, and is cheap to keep working. An AppImage reaches everyone else, but
costs size and a WebKitGTK risk. Ship it only if there's demand, and mark it experimental.

Separate question: **CI.** A GitHub Actions job that runs `scripts/check.sh` on `ubuntu-latest`
would catch Linux breakage from macOS-side changes. It runs on every push, so it needs the
user's OK (M11.6.3).
