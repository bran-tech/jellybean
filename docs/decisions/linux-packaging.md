# Decision: how Jellybean ships on Linux

Status: **decided 2026-12-26: `.deb` + Flatpak (QEMU bundled), CircleCI to test and build**.
M11.6.2 (`.deb`), M11.6.3 (Flatpak) and M11.6.4 (CircleCI) carry it out.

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

### D. Flatpak (chosen by the user)

QEMU can either run inside the sandbox or on the host through `flatpak-spawn --host`. Running it
on the host needs `--talk-name=org.freedesktop.Flatpak`, which is a full sandbox escape and is
refused by Flathub. So the Flatpak **bundles** QEMU, as GNOME Boxes does:

- **Runtime:** `org.gnome.Platform` (it has WebKitGTK 4.1, gnutls, nettle, glib, pixman,
  json-glib).
- **Modules built in the manifest:**
  - QEMU with only the `x86_64-softmmu` and `aarch64-softmmu` targets, plus `qemu-img`. Its own
    `install_blobs` brings the edk2 firmware and the `firmware/*.json` descriptors to
    `/app/share/qemu`, which M11.2.2 already reads.
  - libslirp for NAT.
  - libtpms and swtpm.
- **Permissions:** `--device=all` (for `/dev/kvm`), `--share=network`, Wayland with an X11
  fallback, and `--filesystem=home`. Home access is there because ISOs, disk images and
  shared folders are paths that QEMU itself opens; a portal path would not survive into 9p.
- **Where things live:** VMs go to `~/.var/app/<app id>/data/Jellybean/VMs`, unless the library
  is moved in Preferences. The `kvm` group rule is the same as for the `.deb`.
- **Cost:** the QEMU build makes the Flatpak large (roughly 100–150 MB installed) and slow to
  build (tens of minutes). M12's host networking (bridges, tap devices) is harder from inside
  the sandbox; M12's design doc has to cover it.

## Recommendation (before the decision)

**A now, B second, C when someone can test it.** The `.deb` covers the reference platform,
installs QEMU for the user, and is cheap to keep working. An AppImage reaches everyone else, but
costs size and a WebKitGTK risk. Ship it only if there's demand, and mark it experimental.

Separate question: **CI.** The user chose **CircleCI**: a workflow that runs `scripts/check.sh`
on Linux and builds the `.deb` and the Flatpak as artifacts. The agent only commits
`.circleci/config.yml`; it runs once the user pushes.
