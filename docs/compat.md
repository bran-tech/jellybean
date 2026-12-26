# Compatibility

Which guest systems install and run in Jellybean, on which architecture and
accelerator, and what had to change to get there. Everything below was tested on an
**Apple M5 Max (macOS 27) with QEMU 11.2.0 from Homebrew** on 2026-12-23.

Each VM was made from the preset the New VM wizard uses for its OS, with 4 cores, and
started by Jellybean's own supervisor (the same code path as the Start button).

## Matrix

| Guest | Arch | Accelerator | Status | Install | Boot to login | Notes |
|---|---|---|---|---|---|---|
| Debian 13.8 (netinst) | ARM (aarch64) | hvf | ✅ works | 1 min 45 s | 16 s | standard system + SSH; network up |
| Ubuntu Server 26.04.1 | ARM (aarch64) | hvf | ✅ works | 4 min | 15 s | network up |
| Debian 13.8 (netinst) | x86_64 | TCG (emulated) | ✅ works | 11 min 40 s | 23 s | standard system + SSH; network up |
| Ubuntu Desktop 26.04.1 | x86_64 | TCG (emulated) | ✅ works, slowly | 85 min | 34 s (login screen ~80 s) | give it 4 GB+ memory; network up |
| FreeBSD 15.2 | ARM (aarch64) | hvf | ✅ works | 3 min | 60 s | install with the offline pkgbase repository; network up; console on serial and screen |
| FreeDOS 1.4 | x86 (BIOS) | TCG (emulated) | ⚠️ works with settings | 2 min (plain DOS) | 15 s | needs the `pc` machine with IDE drives, see below |
| Windows 11 (ARM) | ARM (aarch64) | hvf | ❔ not tested | | | needs a Windows ISO, see below |
| Windows 11 (x86) | x86_64 | TCG (emulated) | ❔ not tested | | | needs a Windows ISO, see below |

Install times include downloading packages from the distribution's mirrors over the
VM's user-mode network. "Boot to login" is from QEMU start to the login prompt on the
serial console.

### Linux host

Ubuntu 26.04.1 on an Intel Core i7-6700HQ, Ubuntu's QEMU 10.2.1, TCG (the test user was not in
the `kvm` group yet; KVM runs are part of the M11 review). From the boot tests in
`crates/jellybean-core/tests/`:

| Guest | Arch | Accelerator | Status | Boot to login | Notes |
|---|---|---|---|---|---|
| Alpine 3.25.1 (virt ISO) | x86_64 | TCG | ✅ works | 30 s | create, clone (full and linked), boot; shared folders |
| Alpine 3.25.1 (virt ISO) | ARM (aarch64) | TCG | ✅ works | 36–38 s | needs `-cpu neoverse-n1`: `max` stalls in edk2 ([performance.md](performance.md#linux-host-x86_64)) |

## Fixes made while testing

- **Ejecting the installer ISO renamed the network card (ARM).** An ARM VM's CD drive
  is a USB drive while it holds a disc, and becomes a SCSI CD drive when empty (USB
  storage needs a medium). The SCSI controller that came with it was a new PCI device,
  so after the install, with the ISO ejected, the network card moved to another PCI
  slot. Linux named it differently (`enp0s5` → `enp0s6`), and Debian's network setup,
  written for the old name, left it down. The SCSI controller is now always there when
  the VM has a USB CD drive, so the devices keep their places.
- **IDE drives for DOS and other old systems.** FreeDOS's CD driver halts on the q35
  machine's AHCI (SATA) controller ("Invalid Opcode"). Drives can now use **IDE (legacy)**
  on the x86 `pc` machine type; the settings refuse IDE on other machines.
- **Faster x86 emulation.** "Best available" CPU for emulated x86 VMs is now a lean
  x86-64-v2 model; see [performance.md](performance.md).

## Per guest

### Debian 13 (ARM and x86)

Works with the Linux preset as is. Notes:

- On ARM the installer DVD is a USB drive, so the installer sees it as a disk
  (`/dev/sda`) next to the VM's disk (`/dev/vda`). When it asks where to install the
  boot loader or which disk to partition, pick **`/dev/vda`**. (Choosing `/dev/sda`
  fails with "Can't read partition table from /dev/sda".)
- The graphical installer works on both; the x86 one is slow under emulation, the
  text "Install" entry is quicker.

### Ubuntu Server 26.04 (ARM)

Works with the Linux preset as is. The installer and the installed system use both the
screen and the serial console.

### Ubuntu Desktop 26.04 (x86, emulated)

Works with the Linux preset in **Emulate x86_64** mode, but slowly: the live desktop takes a
few minutes to appear, and the install took 85 minutes. More than half of that was the
installer's "downloading and installing security updates" step. The installed system boots
to the graphical login screen in about 80 seconds.

- **Raise the memory to 4 GB or more** (System tab). The Linux preset's 2 GB is meant for
  servers and is too little for the live desktop plus the installer. The test used 6 GB and
  4 cores.
- The live session is on the screen; the installer is graphical. The serial console gets a
  login too, which helps to watch the install (`/var/log/installer/`).

### FreeBSD 15.2 (ARM)

Works with the **Other** preset as is (NVMe disk `nda0`, VirtIO network `vtnet0`).

- The installer starts on the serial console *and* the screen; use either.
- FreeBSD 15's disc1 has no `base.txz`/`kernel.txz` sets any more: it installs from
  the packages on the disc ("pkgbase"). The interactive installer offers this; a
  scripted install (`bsdinstall script`) needs
  `BSDINSTALL_PKG_REPOS_DIR=/usr/freebsd-packages/repos` and no `DISTRIBUTIONS` line,
  or it tries to download from the internet before the network is set up.

### FreeDOS 1.4 (x86, BIOS)

Use the **Other** preset in **Emulate x86_64** mode, then in Settings:

1. **System → Machine**: `pc — older PC (i440FX)`.
2. **Boot → Firmware**: BIOS (SeaBIOS).
3. **Drives**: set the disk and the CD drive to **IDE (legacy)**.

Then boot the `FD14LGCY.iso` from the FreeDOS 1.4 "LegacyCD" download. The installer
partitions the disk, restarts by itself, formats it and installs; afterwards the VM
boots from the disk to `C:\>`. With the default q35 machine (AHCI), the CD driver stops
with "Invalid Opcode" right after the kernel starts.

### Windows 11

Not tested here: there was no Windows ISO on the test machine, and Microsoft's
downloads cannot be fetched by a script. What is in place for it:

- **TPM 2.0**: a software TPM (`swtpm`) per VM, on by default in the Windows presets
  (`brew install swtpm`).
- **Secure Boot**: on by default for x86 Windows (Homebrew's QEMU has Secure Boot
  firmware for x86 only, without enrolled keys: setup mode). ARM Windows VMs run
  without Secure Boot, because QEMU has no ARM firmware for it.
- **Devices**: ARM gets an NVMe disk, a USB CD drive and a `ramfb` screen; x86 gets
  SATA (AHCI) and an `e1000e` network card. All have drivers built into Windows.
- **Drivers ISO**: the wizard can add the `virtio-win` ISO as a second CD drive (for
  the VirtIO network card on ARM, and for VirtIO disks).

See the manual, [Installing Windows](manual.md#installing-windows), for the steps.

## Reproducing

```sh
scripts/fetch-compat-images.sh            # ~12 GB of installer ISOs, checksums verified
cargo test --release -p jellybean-core --test compat -- --ignored --nocapture debian_arm64
cargo test --release -p jellybean-core --test compat -- --ignored --nocapture ubuntu_server_arm64
cargo test --release -p jellybean-core --test compat -- --ignored --nocapture debian_amd64
cargo test --release -p jellybean-core --test compat -- --ignored --nocapture ubuntu_desktop_amd64
```

Debian and Ubuntu install unattended: the test types the kernel command line at GRUB's
prompt (over QMP `send-key`) and serves a preseed / autoinstall file over HTTP to the
guest. FreeBSD and FreeDOS were installed by hand through the test's `drive` mode
(`JELLYBEAN_COMPAT_GUEST=freebsd-arm64` or `freedos`), which takes keyboard and serial
input from a command file and saves screenshots. The VMs are kept in
`~/.cache/jellybean-test/compat-vms/` and the screenshots, serial logs and timings in
`~/.cache/jellybean-test/compat-results/`.
