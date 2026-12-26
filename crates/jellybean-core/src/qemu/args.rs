//! The QEMU argument vector for one VM.
//!
//! Paths inside the bundle (`run/qmp.sock`, `disks/…`) are emitted **relative**: QEMU
//! must be started with the bundle folder as its working directory. This keeps the
//! QMP socket path short (unix socket paths are limited to ~104 bytes on macOS) and
//! the command line readable in the "Show QEMU command line" view.

use std::path::Path;

use super::AccelChoice;
use crate::config::{
    Drive, DriveInterface, DriveKind, Firmware, NetworkConfig, NetworkMode, Protocol,
    DEFAULT_KEYBOARD_LAYOUT,
};
use crate::host::vmnet::HostNet;
use crate::host::{Accel, FirmwareInfo, FirmwareRole};
use crate::library::EFI_VARS_FILE;
use crate::runner::ConsolePorts;
use crate::{Arch, Error, Result, VmConfig};

/// QMP socket, relative to the bundle.
pub const QMP_SOCKET: &str = "run/qmp.sock";
/// QEMU writes its pid here, relative to the bundle.
pub const PIDFILE: &str = "run/qemu.pid";
/// Guest serial output, relative to the bundle (truncated on every start).
pub const SERIAL_LOG: &str = "run/serial.log";
/// The guest's first serial port, for typing into it; relative to the bundle.
pub const SERIAL_SOCKET: &str = "run/serial.sock";

/// Host facts the command line depends on.
#[derive(Debug, Clone)]
pub struct LaunchContext<'a> {
    /// The VM's bundle folder; QEMU runs with this as its working directory.
    pub bundle_dir: &'a Path,
    /// From [`pick_accel`](super::pick_accel).
    pub accel: AccelChoice,
    /// The edk2 firmware of the QEMU installation that will run the VM.
    pub firmware: &'a FirmwareInfo,
    /// The user's "advanced" QEMU arguments, in shell syntax (`-device foo,bar=1 -s`).
    /// They are split with shell quoting rules and appended last, never run by a shell.
    pub extra_args: &'a str,
    /// Where to serve the screen (VNC and its WebSocket). `None` serves no screen,
    /// whatever `[display] vnc` says: the VM runs headless.
    pub console: Option<ConsolePorts>,
    /// Where each Shared or Bridged card connects, by index (from
    /// [`vmnet::endpoints_for`](crate::host::vmnet::endpoints_for)): socket_vmnet's socket on
    /// macOS, a host bridge on Linux. `None` for a NAT card; missing entries count as `None`.
    pub host_nets: &'a [Option<HostNet>],
}

/// Builds the arguments (without the binary) to start `vm`.
pub fn build_args(vm: &VmConfig, ctx: &LaunchContext) -> Result<Vec<String>> {
    let mut a = Args::default();
    common(&mut a, vm);
    a.opt("-accel", ctx.accel.qemu_arg());
    match vm.arch {
        Arch::X86_64 => x86_64_machine(&mut a, vm, ctx)?,
        Arch::Aarch64 => aarch64_machine(&mut a, vm, ctx)?,
    }
    tpm(&mut a, vm, ctx.accel.accel);
    let mut buses = Buses::new(vm);
    drives(&mut a, vm, &mut buses)?;
    display(&mut a, vm, ctx, &mut buses);
    network(&mut a, vm, ctx)?;
    shared_dirs(&mut a, vm);
    a.0.extend(split_extra_args(ctx.extra_args)?);
    Ok(a.0)
}

/// An argument vector with small helpers.
#[derive(Debug, Default)]
struct Args(Vec<String>);

impl Args {
    /// Adds a flag without a value, e.g. `-nodefaults`.
    fn flag(&mut self, flag: &str) {
        self.0.push(flag.to_owned());
    }

    /// Adds a flag and its value as two arguments.
    fn opt(&mut self, flag: &str, value: impl Into<String>) {
        self.0.push(flag.to_owned());
        self.0.push(value.into());
    }
}

fn common(a: &mut Args, vm: &VmConfig) {
    a.opt("-name", escape_opt(&vm.name));
    a.opt("-uuid", vm.id.to_string());
    a.flag("-nodefaults");
    a.flag("-no-user-config");
    a.opt("-smp", vm.system.cores.to_string());
    a.opt("-m", format!("{}M", vm.system.memory_mib));
    a.opt("-qmp", format!("unix:{QMP_SOCKET},server=on,wait=off"));
    a.opt("-pidfile", PIDFILE);
    a.opt("-display", "none");
    // The first serial port is a unix socket the app connects to for an interactive
    // terminal. QEMU also logs everything it outputs to a file (truncated on start), so
    // the console can be read and streamed even when nobody is connected.
    a.opt(
        "-chardev",
        format!(
            "socket,id=serial0,path={SERIAL_SOCKET},server=on,wait=off,\
             logfile={SERIAL_LOG},logappend=off"
        ),
    );
    a.opt("-serial", "chardev:serial0");
}

/// The x86 CPU emulated for "best available" under TCG: the x86-64-v2 level (what
/// Windows 11 and current distributions require) on top of `qemu64`, plus PrefetchW.
/// It boots Alpine about 15 % faster than `max`, whose extra features (AVX and up) TCG
/// emulates slowly; see `docs/performance.md`.
pub const TCG_X86_CPU: &str = "qemu64,+ssse3,+sse4.1,+sse4.2,+popcnt,+3dnowprefetch";

/// The CPU for emulated (TCG) ARM guests: an ARMv8.2 Neoverse N1 (LSE atomics, which
/// Windows 11 needs). Under TCG on an x86 host, `max` never got past edk2's banner in
/// 120 s with Ubuntu's AAVMF (also with `pauth-impdef=on`, SVE and SME off), while
/// `neoverse-n1` boots Alpine to its login prompt in about 36 s; see `docs/performance.md`.
pub const TCG_ARM_CPU: &str = "neoverse-n1";

/// The `-cpu` model. `host` (or empty) means "the best available": the host CPU on a
/// hypervisor; under TCG [`TCG_X86_CPU`] for x86 guests and [`TCG_ARM_CPU`] for ARM ones.
/// `max` asks for every feature: `host` on a hypervisor, `max` for x86 under TCG. On ARM
/// `max` and `host` are one choice (the settings offer only "Best available"), so both
/// give [`TCG_ARM_CPU`] under TCG.
fn cpu_model(vm: &VmConfig, ctx: &LaunchContext) -> String {
    match vm.system.cpu_model.trim() {
        "" | "host" | "max" if ctx.accel.native => "host".to_owned(),
        "" | "host" if vm.arch == Arch::X86_64 => TCG_X86_CPU.to_owned(),
        "" | "host" | "max" if vm.arch == Arch::Aarch64 => TCG_ARM_CPU.to_owned(),
        "max" => "max".to_owned(),
        other => other.to_owned(),
    }
}

/// The machine type from the config, or `default` when it is empty.
fn machine_type<'v>(vm: &'v VmConfig, default: &'v str) -> &'v str {
    match vm.system.machine.trim() {
        "" => default,
        m => m,
    }
}

fn x86_64_machine(a: &mut Args, vm: &VmConfig, ctx: &LaunchContext) -> Result<()> {
    let machine = machine_type(vm, "q35");
    let secure = secure_boot(vm)?;
    // The Secure Boot build keeps its variables safe in SMM: the machine needs SMM
    // and the variable flash may only be written from it.
    if secure {
        a.opt("-machine", format!("{machine},smm=on"));
    } else {
        a.opt("-machine", machine);
    }
    a.opt("-cpu", cpu_model(vm, ctx));
    match vm.system.firmware {
        Firmware::Uefi => {
            uefi_pflash(a, vm, ctx)?;
            if secure {
                a.opt("-global", "driver=cfi.pflash01,property=secure,value=on");
                // S3 sleep is unsupported with the SMM variable store.
                if machine.starts_with("q35") {
                    a.opt("-global", "ICH9-LPC.disable_s3=1");
                }
            }
            Ok(())
        }
        // SeaBIOS is QEMU's default x86 firmware: nothing to add.
        Firmware::Bios => Ok(()),
    }
}

/// Secure Boot is on; refused with BIOS firmware.
fn secure_boot(vm: &VmConfig) -> Result<bool> {
    if vm.system.secure_boot && vm.system.firmware != Firmware::Uefi {
        return Err(Error::InvalidConfig(
            "Secure Boot needs UEFI firmware.".into(),
        ));
    }
    Ok(vm.system.secure_boot)
}

fn aarch64_machine(a: &mut Args, vm: &VmConfig, ctx: &LaunchContext) -> Result<()> {
    // `highmem` puts RAM above 4 GiB and the PCIe windows high. Under hvf QEMU trims
    // the high regions to the host's IPA size itself, so it is safe on every Apple chip.
    a.opt(
        "-machine",
        format!("{},highmem=on", machine_type(vm, "virt")),
    );
    a.opt("-cpu", cpu_model(vm, ctx));
    if vm.system.firmware != Firmware::Uefi {
        return Err(Error::InvalidConfig(
            "AArch64 VMs boot with UEFI only; BIOS is an x86 option.".into(),
        ));
    }
    uefi_pflash(a, vm, ctx)?;
    // `virt` has no PS/2: keyboard and absolute pointer go over USB.
    a.opt("-device", "qemu-xhci,id=usb");
    a.opt("-device", "usb-kbd,bus=usb.0");
    a.opt("-device", "usb-tablet,bus=usb.0");
    Ok(())
}

/// The software TPM: QEMU talks to the VM's swtpm over `run/swtpm.sock` (started by
/// the supervisor). x86 gets the ISA `tpm-tis`; the ARM `virt` board the sysbus
/// `tpm-tis-device` without its PPI memory region: that region is not aligned to the
/// 16 KiB pages of Apple silicon, and hvf refuses to map it (HV_BAD_ARGUMENT). PPI is
/// an ACPI interface edk2 on ARM does not use. Only hvf gets `ppi=off`: older QEMU builds
/// (e.g. Ubuntu's 10.2) have no such property on `tpm-tis-device` and refuse it.
fn tpm(a: &mut Args, vm: &VmConfig, accel: Accel) {
    if !vm.system.tpm {
        return;
    }
    a.opt(
        "-chardev",
        format!("socket,id=chrtpm,path={}", crate::runner::tpm::TPM_SOCKET),
    );
    a.opt("-tpmdev", "emulator,id=tpm0,chardev=chrtpm");
    let device = match vm.arch {
        Arch::X86_64 => "tpm-tis",
        Arch::Aarch64 if accel == Accel::Hvf => "tpm-tis-device,ppi=off",
        Arch::Aarch64 => "tpm-tis-device",
    };
    a.opt("-device", format!("{device},tpmdev=tpm0"));
}

/// Controllers added on demand while attaching drives.
#[derive(Debug, Default)]
struct Buses {
    /// `qemu-xhci,id=usb` exists (always on AArch64).
    usb: bool,
    /// The AHCI controller exists (built into q35; `ich9-ahci,id=ahci` elsewhere).
    ahci: Option<&'static str>,
    /// Next free AHCI port (q35 and ich9-ahci both have six).
    ahci_port: usize,
    /// `virtio-scsi-pci,id=scsi` exists.
    scsi: bool,
    /// The `pc` machine's IDE controller (x86 `pc` only).
    ide: bool,
    /// Next free IDE slot (two buses with two units each).
    ide_slot: usize,
}

const AHCI_PORTS: usize = 6;

impl Buses {
    fn new(vm: &VmConfig) -> Buses {
        Buses {
            usb: vm.arch == Arch::Aarch64,
            ahci: (vm.arch == Arch::X86_64 && machine_type(vm, "q35").starts_with("q35"))
                .then_some("ide"),
            ide: vm.arch == Arch::X86_64 && machine_type(vm, "q35").starts_with("pc"),
            ..Buses::default()
        }
    }

    fn usb(&mut self, a: &mut Args) -> &'static str {
        if !self.usb {
            a.opt("-device", "qemu-xhci,id=usb");
            self.usb = true;
        }
        "usb.0"
    }

    fn ahci(&mut self, a: &mut Args, drive: &Drive) -> Result<String> {
        let name = match self.ahci {
            Some(name) => name,
            None => {
                a.opt("-device", "ich9-ahci,id=ahci");
                *self.ahci.insert("ahci")
            }
        };
        if self.ahci_port >= AHCI_PORTS {
            return Err(Error::InvalidConfig(format!(
                "Drive \"{}\": at most {AHCI_PORTS} SATA drives fit on one controller.",
                drive.id
            )));
        }
        self.ahci_port += 1;
        Ok(format!("{name}.{}", self.ahci_port - 1))
    }

    /// `bus=ide.N,unit=M` for the next free legacy IDE slot.
    fn ide(&mut self, drive: &Drive) -> Result<String> {
        if !self.ide {
            return Err(Error::InvalidConfig(format!(
                "Drive \"{}\": IDE needs the x86 \"pc\" machine type (System settings).",
                drive.id
            )));
        }
        if self.ide_slot >= 4 {
            return Err(Error::InvalidConfig(format!(
                "Drive \"{}\": at most 4 IDE drives fit (two buses, two each).",
                drive.id
            )));
        }
        let slot = self.ide_slot;
        self.ide_slot += 1;
        Ok(format!("bus=ide.{},unit={}", slot / 2, slot % 2))
    }

    fn scsi(&mut self, a: &mut Args) -> &'static str {
        if !self.scsi {
            a.opt("-device", "virtio-scsi-pci,id=scsi");
            self.scsi = true;
        }
        "scsi.0"
    }
}

/// The image format, from the file extension: qcow2 or raw (ISOs, `.img`).
pub fn image_format(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some(e) if e.eq_ignore_ascii_case("qcow2") => "qcow2",
        _ => "raw",
    }
}

/// The qdev id of the guest device of drive `drive_id`, e.g. `dev-cd0`. QMP media
/// commands address the drive by it.
pub fn device_id(drive_id: &str) -> String {
    format!("dev-{drive_id}")
}

/// The iothread of VirtIO disk `drive_id`, e.g. `io-disk0`.
fn iothread_id(drive_id: &str) -> String {
    format!("io-{drive_id}")
}

/// Every drive as a `-blockdev` (the image) plus a `-device` (the controller the
/// guest sees). Disks boot before CD-ROMs, each in config order, so an empty new
/// disk falls through to the installer ISO and an installed disk wins afterwards.
///
/// The block node is named after the drive id; the device is `dev-<id>`. Disks
/// without an image are skipped. Empty CD-ROMs get a device with no medium.
///
/// Images use QEMU's default cache mode (writeback through the host page cache; guest
/// flushes are honoured) and its thread-pool AIO, the only kind macOS has: both
/// measured best (docs/performance.md).
fn drives(a: &mut Args, vm: &VmConfig, buses: &mut Buses) -> Result<()> {
    let ordered = vm
        .drives
        .iter()
        .filter(|d| d.kind == DriveKind::Disk)
        .chain(vm.drives.iter().filter(|d| d.kind == DriveKind::Cdrom));
    let mut boot = 0;
    for d in ordered {
        let cd = d.kind == DriveKind::Cdrom;
        if let Some(path) = &d.path {
            let ro = if cd || d.read_only {
                ",read-only=on"
            } else {
                ""
            };
            a.opt(
                "-blockdev",
                format!(
                    "driver={},node-name={}{ro},file.driver=file,file.filename={}",
                    image_format(path),
                    d.id,
                    escape_opt(&path.to_string_lossy()),
                ),
            );
        } else if !cd {
            continue;
        }
        let has_medium = d.path.is_some();
        let device = match (d.kind, d.interface) {
            // Its own iothread: block I/O no longer waits for the main loop (random
            // 4k I/O is 40–65 % faster; see docs/performance.md).
            (DriveKind::Disk, DriveInterface::Virtio) => {
                a.opt("-object", format!("iothread,id={}", iothread_id(&d.id)));
                format!("virtio-blk-pci,iothread={}", iothread_id(&d.id))
            }
            (DriveKind::Disk, DriveInterface::Nvme) => format!("nvme,serial={}", d.id),
            (DriveKind::Disk, DriveInterface::Sata) => {
                format!("ide-hd,bus={}", buses.ahci(a, d)?)
            }
            (DriveKind::Cdrom, DriveInterface::Sata) => {
                format!("ide-cd,bus={}", buses.ahci(a, d)?)
            }
            (DriveKind::Disk, DriveInterface::Ide) => format!("ide-hd,{}", buses.ide(d)?),
            (DriveKind::Cdrom, DriveInterface::Ide) => format!("ide-cd,{}", buses.ide(d)?),
            (DriveKind::Disk, DriveInterface::Usb) => {
                format!("usb-storage,bus={}", buses.usb(a))
            }
            // usb-storage needs a medium; an empty USB CD-ROM becomes a SCSI one. The
            // SCSI controller is added either way, so ejecting the installer ISO does
            // not move the PCI devices after it (which renames the guest's network
            // card, and its network setup no longer applies).
            (DriveKind::Cdrom, DriveInterface::Usb) if has_medium => {
                buses.scsi(a);
                format!("usb-storage,bus={},removable=on", buses.usb(a))
            }
            (DriveKind::Cdrom, _) => format!("scsi-cd,bus={}", buses.scsi(a)),
        };
        let drive = if has_medium {
            format!(",drive={}", d.id)
        } else {
            String::new()
        };
        let bootindex = if has_medium {
            boot += 1;
            format!(",bootindex={}", boot - 1)
        } else {
            String::new()
        };
        a.opt(
            "-device",
            format!("{device},id={}{drive}{bootindex}", device_id(&d.id)),
        );
    }
    Ok(())
}

/// The screen: the display device from the config, an absolute pointer (USB tablet),
/// QEMU's VNC server on 127.0.0.1 with a WebSocket for the console window, and a
/// clipboard agent channel.
/// `password=on` locks VNC until the app sets a per-boot password over QMP.
///
/// Headless VMs (VNC off, or no ports) get none of this: `-display none` alone.
fn display(a: &mut Args, vm: &VmConfig, ctx: &LaunchContext, buses: &mut Buses) {
    let Some(ports) = ctx.console.filter(|_| vm.display.vnc) else {
        return;
    };
    let device = match vm.display.device.trim() {
        "" if vm.arch == Arch::Aarch64 => "virtio-gpu-pci",
        "" => "virtio-vga",
        d => d,
    };
    a.opt("-device", format!("{},id=video0", escape_opt(device)));
    // AArch64 always has a USB keyboard and tablet; x86 has PS/2, whose mouse is
    // relative, so add a tablet for a pointer that follows the host cursor.
    if vm.arch == Arch::X86_64 {
        let bus = buses.usb(a);
        a.opt("-device", format!("usb-tablet,bus={bus}"));
    }
    a.opt(
        "-vnc",
        format!(
            "127.0.0.1:{},websocket=127.0.0.1:{},password=on",
            ports.vnc_display(),
            ports.websocket
        ),
    );
    // The guest's layout, for keys sent as characters (keysyms): QEMU turns each into the
    // keys that type it on that layout. Keys sent as scancodes ignore it.
    let layout = vm.display.keyboard_layout.trim();
    if !layout.is_empty() && layout != DEFAULT_KEYBOARD_LAYOUT {
        a.opt("-k", escape_opt(layout));
    }
    // Clipboard sharing: QEMU's own vdagent on the SPICE agent port. A guest running
    // spice-vdagent then shares text with the VNC client (the console window).
    a.opt(
        "-chardev",
        "qemu-vdagent,id=vdagent,name=vdagent,clipboard=on",
    );
    a.opt("-device", "virtio-serial-pci,id=vdagent-serial");
    a.opt(
        "-device",
        "virtserialport,bus=vdagent-serial.0,chardev=vdagent,name=com.redhat.spice.0",
    );
}

/// One NIC per network card (`net0`, `net1`, … in order, so the guest sees them in the
/// same PCI order each start), each with its fixed MAC and its backend: user-mode NAT with
/// the card's port forwards (they listen on 127.0.0.1 only, so a guest port is never
/// exposed to the LAN), socket_vmnet's unix socket through `-netdev stream` (macOS; no
/// wrapper process, see `docs/research/vmnet.md`), or a host bridge through `-netdev bridge`
/// (Linux; `qemu-bridge-helper` makes the tap, see `docs/decisions/linux-networking.md`).
fn network(a: &mut Args, vm: &VmConfig, ctx: &LaunchContext) -> Result<()> {
    for (i, net) in vm.networks.iter().enumerate() {
        let host = ctx.host_nets.get(i).and_then(Option::as_ref);
        nic(a, net, &format!("net{i}"), host)?;
    }
    Ok(())
}

fn nic(a: &mut Args, net: &NetworkConfig, id: &str, host: Option<&HostNet>) -> Result<()> {
    let netdev = match net.mode {
        NetworkMode::User => {
            let mut netdev = format!("user,id={id}");
            for f in &net.port_forwards {
                let proto = match f.protocol {
                    Protocol::Tcp => "tcp",
                    Protocol::Udp => "udp",
                };
                netdev.push_str(&format!(
                    ",hostfwd={proto}:127.0.0.1:{}-:{}",
                    f.host_port, f.guest_port
                ));
            }
            netdev
        }
        NetworkMode::VmnetShared | NetworkMode::VmnetBridged => match host {
            Some(HostNet::Socket(socket)) => format!(
                "stream,id={id},server=off,addr.type=unix,addr.path={}",
                escape_opt(&socket.to_string_lossy())
            ),
            // QEMU runs a helper path with a space in it through `/bin/sh -c`.
            Some(HostNet::Bridge { helper, .. })
                if helper.to_string_lossy().contains(char::is_whitespace) =>
            {
                return Err(Error::InvalidConfig(format!(
                    "The bridge helper's path has a space in it ({}).",
                    helper.display()
                )))
            }
            Some(HostNet::Bridge { bridge, helper }) => format!(
                "bridge,id={id},br={},helper={}",
                escape_opt(bridge),
                escape_opt(&helper.to_string_lossy())
            ),
            None => {
                return Err(Error::InvalidConfig(if cfg!(target_os = "macos") {
                    "The socket_vmnet socket was not found.".into()
                } else {
                    "The card's network is not set up. Turn it on in Preferences → Network.".into()
                }))
            }
        },
    };
    a.opt("-netdev", netdev);
    a.opt(
        "-device",
        format!(
            "{},netdev={id},mac={}",
            escape_opt(&net.nic_model),
            escape_opt(&net.mac)
        ),
    );
    Ok(())
}

/// edk2 as two pflash drives: the shared code image (read-only; the Secure Boot build
/// when that is on) and the VM's own variable store (`efi/vars.qcow2`, created with
/// the VM).
fn uefi_pflash(a: &mut Args, vm: &VmConfig, ctx: &LaunchContext) -> Result<()> {
    let code = if secure_boot(vm)? {
        ctx.firmware
            .get(vm.arch, FirmwareRole::SecureCode)
            .ok_or_else(|| {
                Error::NotFound(format!(
                    "This QEMU has no Secure Boot firmware for {} guests. Turn Secure Boot \
                     off in the VM's Boot settings.",
                    arch_label(vm.arch)
                ))
            })?
    } else {
        ctx.firmware
            .get(vm.arch, FirmwareRole::Code)
            .ok_or_else(|| {
                Error::NotFound(format!(
                    "The UEFI firmware for {} guests was not found in QEMU's share folder.",
                    vm.arch.qemu_system_binary()
                ))
            })?
    };
    a.opt(
        "-drive",
        format!(
            "if=pflash,unit=0,format=raw,readonly=on,file={}",
            escape_opt(&code.to_string_lossy())
        ),
    );
    a.opt(
        "-drive",
        format!("if=pflash,unit=1,format=qcow2,file={EFI_VARS_FILE}"),
    );
    Ok(())
}

fn arch_label(arch: Arch) -> &'static str {
    match arch {
        Arch::Aarch64 => "ARM",
        Arch::X86_64 => "x86",
    }
}

/// Splits user-supplied arguments with POSIX shell quoting rules.
pub fn split_extra_args(text: &str) -> Result<Vec<String>> {
    shlex::split(text).ok_or_else(|| {
        Error::InvalidConfig(
            "The extra QEMU arguments have an unclosed quote or a trailing backslash.".into(),
        )
    })
}

/// Escapes a value for QEMU's `key=value,key=value` option syntax (commas are doubled).
/// Each shared folder as a virtio-9p device: a `local` fsdev on the host folder and a
/// `virtio-9p-pci` the guest mounts by its tag (`mount -t 9p -o trans=virtio <tag> …`).
/// `mapped-xattr` keeps guest owners and modes in extended attributes, so the guest can
/// chown and chmod without root on the Mac. Read-only folders refuse every write.
fn shared_dirs(a: &mut Args, vm: &VmConfig) {
    for (i, d) in vm.shared_dirs.iter().enumerate() {
        let ro = if d.read_only { ",readonly=on" } else { "" };
        a.opt(
            "-fsdev",
            format!(
                "local,id=fsdev{i},path={},security_model=mapped-xattr{ro}",
                escape_opt(&d.host_path.to_string_lossy())
            ),
        );
        a.opt(
            "-device",
            format!(
                "virtio-9p-pci,fsdev=fsdev{i},mount_tag={}",
                escape_opt(&d.tag)
            ),
        );
    }
}

pub(crate) fn escape_opt(value: &str) -> String {
    value.replace(',', ",,")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::preset;
    use crate::host::Accel;
    use crate::{Arch, OsKind};
    use std::path::PathBuf;

    /// The preset as the wizard offers it on a host with [`firmware`].
    pub(crate) fn vm(arch: Arch, os: OsKind) -> VmConfig {
        let mut vm = preset(arch, os);
        crate::config::fit_to_firmware(&mut vm, firmware());
        vm.id = uuid::Uuid::parse_str("6f1c2d3e-4b5a-4c6d-8e9f-0a1b2c3d4e5f").unwrap();
        vm.name = "Test, VM".into();
        vm.networks[0].mac = "52:54:00:00:00:01".into();
        vm
    }

    pub(crate) fn firmware() -> &'static FirmwareInfo {
        use crate::host::firmware::{FirmwareFile, FIRMWARE_FILES};
        static FW: std::sync::OnceLock<FirmwareInfo> = std::sync::OnceLock::new();
        FW.get_or_init(|| {
            let mut files: Vec<FirmwareFile> = FIRMWARE_FILES
                .iter()
                .map(|(arch, role, name)| FirmwareFile {
                    arch: *arch,
                    role: *role,
                    file_name: (*name).to_owned(),
                    path: Some(Path::new("/qemu/share").join(name)),
                    optional: false,
                })
                .collect();
            // As in Homebrew's QEMU: Secure Boot code for x86 only.
            files.push(FirmwareFile {
                arch: Arch::X86_64,
                role: FirmwareRole::SecureCode,
                file_name: "edk2-x86_64-secure-code.fd".into(),
                path: Some("/qemu/share/edk2-x86_64-secure-code.fd".into()),
                optional: true,
            });
            FirmwareInfo {
                share_dir: Some("/qemu/share".into()),
                files,
            }
        })
    }

    pub(crate) fn ctx(accel: Accel) -> LaunchContext<'static> {
        LaunchContext {
            bundle_dir: Path::new("/vms/Test.jellybean"),
            accel: AccelChoice {
                accel,
                native: accel.is_hypervisor(),
                reason: String::new(),
            },
            firmware: firmware(),
            extra_args: "",
            console: Some(ConsolePorts {
                vnc: 5901,
                websocket: 5701,
            }),
            host_nets: &[],
        }
    }

    fn all(args: &[String], flag: &str) -> Vec<String> {
        args.windows(2)
            .filter(|w| w[0] == flag)
            .map(|w| w[1].clone())
            .collect()
    }

    fn pos(args: &[String], flag: &str) -> usize {
        args.iter()
            .position(|a| a == flag)
            .unwrap_or_else(|| panic!("{flag} missing in {args:?}"))
    }

    pub(crate) fn value<'a>(args: &'a [String], flag: &str) -> &'a str {
        &args[pos(args, flag) + 1]
    }

    #[test]
    fn common_args() {
        let mut v = vm(Arch::Aarch64, OsKind::Linux);
        v.system.cores = 3;
        v.system.memory_mib = 2048;
        let args = build_args(&v, &ctx(Accel::Hvf)).unwrap();
        assert_eq!(value(&args, "-name"), "Test,, VM");
        assert_eq!(
            value(&args, "-uuid"),
            "6f1c2d3e-4b5a-4c6d-8e9f-0a1b2c3d4e5f"
        );
        assert_eq!(value(&args, "-smp"), "3");
        assert_eq!(value(&args, "-m"), "2048M");
        assert_eq!(value(&args, "-qmp"), "unix:run/qmp.sock,server=on,wait=off");
        assert_eq!(value(&args, "-pidfile"), "run/qemu.pid");
        assert_eq!(value(&args, "-display"), "none");
        assert_eq!(value(&args, "-serial"), "chardev:serial0");
        assert_eq!(
            all(&args, "-chardev")[0],
            "socket,id=serial0,path=run/serial.sock,server=on,wait=off,\
             logfile=run/serial.log,logappend=off"
        );
        assert_eq!(value(&args, "-accel"), "hvf");
        assert!(args.contains(&"-nodefaults".to_string()));
        assert!(args.contains(&"-no-user-config".to_string()));
    }

    #[test]
    fn x86_64_uefi_under_tcg() {
        let v = vm(Arch::X86_64, OsKind::Linux);
        let args = build_args(&v, &ctx(Accel::Tcg)).unwrap();
        assert_eq!(value(&args, "-machine"), "q35");
        assert_eq!(value(&args, "-cpu"), TCG_X86_CPU);
        assert_eq!(value(&args, "-accel"), "tcg,thread=multi");
        assert_eq!(
            all(&args, "-drive")[..2],
            [
                "if=pflash,unit=0,format=raw,readonly=on,file=/qemu/share/edk2-x86_64-code.fd",
                "if=pflash,unit=1,format=qcow2,file=efi/vars.qcow2",
            ]
        );
    }

    #[test]
    fn x86_64_bios_on_a_hypervisor() {
        let mut v = vm(Arch::X86_64, OsKind::Linux);
        v.system.firmware = Firmware::Bios;
        let args = build_args(&v, &ctx(Accel::Kvm)).unwrap();
        assert_eq!(value(&args, "-cpu"), "host");
        assert!(!args.iter().any(|a| a.contains("pflash")));
    }

    #[test]
    fn best_available_x86_cpu_under_tcg_is_tuned_and_max_stays_max() {
        let mut v = vm(Arch::X86_64, OsKind::Linux);
        for (model, want) in [("", TCG_X86_CPU), ("host", TCG_X86_CPU), ("max", "max")] {
            v.system.cpu_model = model.into();
            let args = build_args(&v, &ctx(Accel::Tcg)).unwrap();
            assert_eq!(value(&args, "-cpu"), want, "{model:?}");
            let args = build_args(&v, &ctx(Accel::Hvf)).unwrap();
            assert_eq!(value(&args, "-cpu"), "host", "{model:?}");
        }
    }

    #[test]
    fn explicit_cpu_model_is_kept() {
        let mut v = vm(Arch::X86_64, OsKind::Linux);
        v.system.cpu_model = "Skylake-Client".into();
        let args = build_args(&v, &ctx(Accel::Tcg)).unwrap();
        assert_eq!(value(&args, "-cpu"), "Skylake-Client");
    }

    #[test]
    fn missing_uefi_code_is_not_found() {
        let v = vm(Arch::X86_64, OsKind::Linux);
        let empty = FirmwareInfo {
            share_dir: None,
            files: vec![],
        };
        let mut c = ctx(Accel::Tcg);
        c.firmware = &empty;
        assert!(matches!(build_args(&v, &c), Err(Error::NotFound(_))));
    }

    #[test]
    fn aarch64_on_hvf() {
        let v = vm(Arch::Aarch64, OsKind::Linux);
        let args = build_args(&v, &ctx(Accel::Hvf)).unwrap();
        assert_eq!(value(&args, "-machine"), "virt,highmem=on");
        assert_eq!(value(&args, "-cpu"), "host");
        assert_eq!(value(&args, "-accel"), "hvf");
        assert_eq!(
            all(&args, "-drive")[..2],
            [
                "if=pflash,unit=0,format=raw,readonly=on,file=/qemu/share/edk2-aarch64-code.fd",
                "if=pflash,unit=1,format=qcow2,file=efi/vars.qcow2",
            ]
        );
        let devices = all(&args, "-device");
        assert_eq!(
            devices[..3],
            [
                "qemu-xhci,id=usb",
                "usb-kbd,bus=usb.0",
                "usb-tablet,bus=usb.0"
            ]
        );
    }

    #[test]
    fn aarch64_under_tcg_uses_neoverse_n1() {
        // The Windows preset asks for `max`; on ARM that is "best available" too.
        let mut v = vm(Arch::Aarch64, OsKind::Windows);
        for model in ["max", "host", ""] {
            v.system.cpu_model = model.into();
            let args = build_args(&v, &ctx(Accel::Tcg)).unwrap();
            assert_eq!(value(&args, "-cpu"), TCG_ARM_CPU, "{model:?}");
        }
        v.system.cpu_model = "cortex-a72".into();
        let args = build_args(&v, &ctx(Accel::Tcg)).unwrap();
        assert_eq!(value(&args, "-cpu"), "cortex-a72");
    }

    #[test]
    fn aarch64_bios_is_rejected() {
        let mut v = vm(Arch::Aarch64, OsKind::Linux);
        v.system.firmware = Firmware::Bios;
        assert!(matches!(
            build_args(&v, &ctx(Accel::Hvf)),
            Err(Error::InvalidConfig(_))
        ));
    }

    #[test]
    fn firmware_path_commas_are_escaped() {
        use crate::host::firmware::FirmwareFile;
        let fw = FirmwareInfo {
            share_dir: None,
            files: vec![FirmwareFile {
                arch: Arch::Aarch64,
                role: FirmwareRole::Code,
                file_name: "edk2-aarch64-code.fd".into(),
                path: Some("/odd,dir/edk2-aarch64-code.fd".into()),
                optional: false,
            }],
        };
        let mut c = ctx(Accel::Hvf);
        c.firmware = &fw;
        let args = build_args(&vm(Arch::Aarch64, OsKind::Linux), &c).unwrap();
        assert!(all(&args, "-drive")[0].ends_with("file=/odd,,dir/edk2-aarch64-code.fd"));
    }

    fn drive(id: &str, kind: DriveKind, iface: DriveInterface, path: Option<&str>) -> Drive {
        let mut d = vm(Arch::X86_64, OsKind::Linux).drives[0].clone();
        d.id = id.into();
        d.kind = kind;
        d.interface = iface;
        d.path = path.map(Into::into);
        d.read_only = false;
        d.removable = kind == DriveKind::Cdrom;
        d
    }

    #[test]
    fn x86_64_disk_and_iso() {
        use DriveInterface::*;
        use DriveKind::*;
        let mut v = vm(Arch::X86_64, OsKind::Linux);
        v.display.vnc = false; // only the drive devices
        v.networks.clear();
        v.drives = vec![
            drive("cd0", Cdrom, Sata, Some("/Users/me/Down,loads/alpine.iso")),
            drive("disk0", Disk, Virtio, Some("disks/disk0.qcow2")),
        ];
        let args = build_args(&v, &ctx(Accel::Tcg)).unwrap();
        assert_eq!(
            all(&args, "-blockdev"),
            [
                "driver=qcow2,node-name=disk0,file.driver=file,file.filename=disks/disk0.qcow2",
                "driver=raw,node-name=cd0,read-only=on,file.driver=file,\
                 file.filename=/Users/me/Down,,loads/alpine.iso",
            ]
        );
        assert_eq!(all(&args, "-object"), ["iothread,id=io-disk0"]);
        assert_eq!(
            all(&args, "-device"),
            [
                "virtio-blk-pci,iothread=io-disk0,id=dev-disk0,drive=disk0,bootindex=0",
                "ide-cd,bus=ide.0,id=dev-cd0,drive=cd0,bootindex=1",
            ]
        );
    }

    #[test]
    fn every_interface() {
        use DriveInterface::*;
        use DriveKind::*;
        let mut v = vm(Arch::X86_64, OsKind::Other);
        v.display.vnc = false; // only the drive devices
        v.networks.clear();
        v.drives = vec![
            drive("disk0", Disk, Nvme, Some("disks/disk0.qcow2")),
            drive("disk1", Disk, Sata, Some("disks/disk1.img")),
            drive("disk2", Disk, Usb, Some("disks/disk2.qcow2")),
            drive("disk3", Disk, Virtio, None),
            drive("cd0", Cdrom, Usb, Some("a.iso")),
            drive("cd1", Cdrom, Sata, None),
            drive("cd2", Cdrom, Virtio, Some("b.iso")),
        ];
        v.drives[1].read_only = true;
        let args = build_args(&v, &ctx(Accel::Tcg)).unwrap();
        assert_eq!(all(&args, "-blockdev").len(), 5, "disk3 has no image");
        assert!(all(&args, "-blockdev")[1].starts_with("driver=raw,node-name=disk1,read-only=on,"));
        assert_eq!(
            all(&args, "-device"),
            [
                "nvme,serial=disk0,id=dev-disk0,drive=disk0,bootindex=0",
                "ide-hd,bus=ide.0,id=dev-disk1,drive=disk1,bootindex=1",
                "qemu-xhci,id=usb",
                "usb-storage,bus=usb.0,id=dev-disk2,drive=disk2,bootindex=2",
                "virtio-scsi-pci,id=scsi",
                "usb-storage,bus=usb.0,removable=on,id=dev-cd0,drive=cd0,bootindex=3",
                "ide-cd,bus=ide.1,id=dev-cd1",
                "scsi-cd,bus=scsi.0,id=dev-cd2,drive=cd2,bootindex=4",
            ]
        );
    }

    #[test]
    fn aarch64_cdroms() {
        use DriveInterface::*;
        use DriveKind::*;
        let mut v = vm(Arch::Aarch64, OsKind::Linux);
        v.display.vnc = false; // only the drive devices
        v.networks.clear();
        v.drives = vec![
            drive("disk0", Disk, Sata, Some("disks/disk0.qcow2")),
            drive("cd0", Cdrom, Usb, None),
            drive("cd1", Cdrom, Usb, Some("x.iso")),
        ];
        let args = build_args(&v, &ctx(Accel::Hvf)).unwrap();
        assert_eq!(
            all(&args, "-device")[3..],
            [
                "ich9-ahci,id=ahci",
                "ide-hd,bus=ahci.0,id=dev-disk0,drive=disk0,bootindex=0",
                "virtio-scsi-pci,id=scsi",
                "scsi-cd,bus=scsi.0,id=dev-cd0",
                "usb-storage,bus=usb.0,removable=on,id=dev-cd1,drive=cd1,bootindex=1",
            ]
        );
    }

    #[test]
    fn too_many_sata_drives() {
        let mut v = vm(Arch::X86_64, OsKind::Linux);
        v.drives = (0..7)
            .map(|i| {
                drive(
                    &format!("cd{i}"),
                    DriveKind::Cdrom,
                    DriveInterface::Sata,
                    None,
                )
            })
            .collect();
        assert!(matches!(
            build_args(&v, &ctx(Accel::Tcg)),
            Err(Error::InvalidConfig(_))
        ));
    }

    #[test]
    fn user_network_with_port_forwards() {
        use crate::config::PortForward;
        let mut v = vm(Arch::X86_64, OsKind::Windows);
        v.display.vnc = false; // only the drive devices
        v.drives.clear();
        v.networks[0].mac = "52:54:00:12:34:56".into();
        v.networks[0].port_forwards = vec![
            PortForward {
                protocol: Protocol::Tcp,
                host_port: 2222,
                guest_port: 22,
            },
            PortForward {
                protocol: Protocol::Udp,
                host_port: 5353,
                guest_port: 53,
            },
        ];
        let args = build_args(&v, &ctx(Accel::Tcg)).unwrap();
        assert_eq!(
            value(&args, "-netdev"),
            "user,id=net0,hostfwd=tcp:127.0.0.1:2222-:22,hostfwd=udp:127.0.0.1:5353-:53"
        );
        assert_eq!(
            all(&args, "-device"),
            [
                "tpm-tis,tpmdev=tpm0",
                "e1000e,netdev=net0,mac=52:54:00:12:34:56"
            ]
        );
    }

    #[test]
    fn shared_folders_become_9p_devices() {
        use crate::config::SharedDir;
        let mut v = vm(Arch::Aarch64, OsKind::Linux);
        v.display.vnc = false;
        v.drives.clear();
        v.networks.clear();
        assert!(all(&build_args(&v, &ctx(Accel::Tcg)).unwrap(), "-fsdev").is_empty());
        v.shared_dirs = vec![
            SharedDir {
                host_path: "/Users/me/Pro,jects".into(),
                tag: "projects".into(),
                read_only: false,
            },
            SharedDir {
                host_path: "/Users/me/Music".into(),
                tag: "music".into(),
                read_only: true,
            },
        ];
        let args = build_args(&v, &ctx(Accel::Tcg)).unwrap();
        assert_eq!(
            all(&args, "-fsdev"),
            [
                "local,id=fsdev0,path=/Users/me/Pro,,jects,security_model=mapped-xattr",
                "local,id=fsdev1,path=/Users/me/Music,security_model=mapped-xattr,readonly=on",
            ]
        );
        let nine: Vec<_> = all(&args, "-device")
            .into_iter()
            .filter(|d| d.starts_with("virtio-9p"))
            .collect();
        assert_eq!(
            nine,
            [
                "virtio-9p-pci,fsdev=fsdev0,mount_tag=projects",
                "virtio-9p-pci,fsdev=fsdev1,mount_tag=music",
            ]
        );
    }

    #[test]
    fn vmnet_connects_to_the_socket_vmnet_socket() {
        use crate::config::PortForward;
        let mut v = vm(Arch::Aarch64, OsKind::Linux);
        v.display.vnc = false;
        v.drives.clear();
        v.networks[0].mode = NetworkMode::VmnetShared;
        v.networks[0].mac = "52:54:00:12:34:56".into();
        // Forwards don't apply: the guest has its own address.
        v.networks[0].port_forwards = vec![PortForward {
            protocol: Protocol::Tcp,
            host_port: 2222,
            guest_port: 22,
        }];
        let sockets = [Some(HostNet::Socket(PathBuf::from(
            "/opt/homebrew/var/run/socket_vmnet",
        )))];
        let mut c = ctx(Accel::Hvf);
        c.host_nets = &sockets;
        let args = build_args(&v, &c).unwrap();
        assert_eq!(
            value(&args, "-netdev"),
            "stream,id=net0,server=off,addr.type=unix,addr.path=/opt/homebrew/var/run/socket_vmnet"
        );
        assert!(all(&args, "-device")
            .contains(&"virtio-net-pci,netdev=net0,mac=52:54:00:12:34:56".to_string()));
        assert!(!args.iter().any(|a| a.contains("hostfwd")));
        // Without a socket the args can't be built.
        assert!(matches!(
            build_args(&v, &ctx(Accel::Hvf)),
            Err(Error::InvalidConfig(_))
        ));
    }

    #[test]
    fn one_nic_per_card_in_order() {
        use crate::config::{NetworkConfig, PortForward};
        let mut v = vm(Arch::Aarch64, OsKind::Linux);
        v.display.vnc = false;
        v.drives.clear();
        let card = |mode, mac: &str| NetworkConfig {
            mode,
            mac: mac.into(),
            bridge_interface: (mode == NetworkMode::VmnetBridged).then(|| "en0".into()),
            ..NetworkConfig::default()
        };
        let mut nat = card(NetworkMode::User, "52:54:00:00:00:01");
        nat.port_forwards = vec![PortForward {
            protocol: Protocol::Tcp,
            host_port: 2222,
            guest_port: 22,
        }];
        let mut bridged = card(NetworkMode::VmnetBridged, "52:54:00:00:00:02");
        bridged.nic_model = "e1000e".into();
        v.networks = vec![
            nat,
            bridged,
            card(NetworkMode::VmnetShared, "52:54:00:00:00:03"),
        ];
        let sockets = [
            None,
            Some(HostNet::Socket(PathBuf::from("/var/run/b.sock"))),
            Some(HostNet::Socket(PathBuf::from("/var/run/s.sock"))),
        ];
        let mut c = ctx(Accel::Hvf);
        c.host_nets = &sockets;
        let args = build_args(&v, &c).unwrap();
        assert_eq!(
            all(&args, "-netdev"),
            [
                "user,id=net0,hostfwd=tcp:127.0.0.1:2222-:22",
                "stream,id=net1,server=off,addr.type=unix,addr.path=/var/run/b.sock",
                "stream,id=net2,server=off,addr.type=unix,addr.path=/var/run/s.sock",
            ]
        );
        let nics: Vec<_> = all(&args, "-device")
            .into_iter()
            .filter(|d| d.contains("netdev="))
            .collect();
        assert_eq!(
            nics,
            [
                "virtio-net-pci,netdev=net0,mac=52:54:00:00:00:01",
                "e1000e,netdev=net1,mac=52:54:00:00:00:02",
                "virtio-net-pci,netdev=net2,mac=52:54:00:00:00:03",
            ]
        );
        // A vmnet card without its socket can't start.
        let short = [
            None,
            Some(HostNet::Socket(PathBuf::from("/var/run/b.sock"))),
        ];
        c.host_nets = &short;
        assert!(build_args(&v, &c).is_err());
    }

    /// Linux: NAT + Bridged + Shared on KVM, the bridged and shared cards joining Jellybean's
    /// bridges through the helper.
    #[test]
    fn linux_cards_join_bridges_through_the_helper() {
        use crate::config::NetworkConfig;
        let mut v = vm(Arch::X86_64, OsKind::Linux);
        v.display.vnc = false;
        v.drives.clear();
        let card = |mode, mac: &str| NetworkConfig {
            mode,
            mac: mac.into(),
            bridge_interface: (mode == NetworkMode::VmnetBridged).then(|| "enp3s0".into()),
            ..NetworkConfig::default()
        };
        v.networks = vec![
            card(NetworkMode::User, "52:54:00:00:00:01"),
            card(NetworkMode::VmnetBridged, "52:54:00:00:00:02"),
            card(NetworkMode::VmnetShared, "52:54:00:00:00:03"),
        ];
        let helper = PathBuf::from("/usr/lib/qemu/qemu-bridge-helper");
        let nets = [
            None,
            Some(HostNet::Bridge {
                bridge: "jbbr-enp3s0".into(),
                helper: helper.clone(),
            }),
            Some(HostNet::Bridge {
                bridge: "jb-default".into(),
                helper,
            }),
        ];
        let mut c = ctx(Accel::Kvm);
        c.host_nets = &nets;
        let args = build_args(&v, &c).unwrap();
        assert_eq!(
            all(&args, "-netdev"),
            [
                "user,id=net0",
                "bridge,id=net1,br=jbbr-enp3s0,helper=/usr/lib/qemu/qemu-bridge-helper",
                "bridge,id=net2,br=jb-default,helper=/usr/lib/qemu/qemu-bridge-helper",
            ]
        );
        assert!(all(&args, "-device")
            .contains(&"virtio-net-pci,netdev=net1,mac=52:54:00:00:00:02".to_string()));
        // A comma in a path can't add options.
        let odd = [
            None,
            Some(HostNet::Bridge {
                bridge: "jb-x".into(),
                helper: "/opt/q,emu/helper".into(),
            }),
        ];
        c.host_nets = &odd;
        v.networks.truncate(2);
        let args = build_args(&v, &c).unwrap();
        assert_eq!(
            all(&args, "-netdev")[1],
            "bridge,id=net1,br=jb-x,helper=/opt/q,,emu/helper"
        );
        let spaced = [
            None,
            Some(HostNet::Bridge {
                bridge: "jb-x".into(),
                helper: "/opt/my qemu/helper".into(),
            }),
        ];
        c.host_nets = &spaced;
        assert!(build_args(&v, &c).is_err());
    }

    #[test]
    fn no_network_adds_nothing() {
        let mut v = vm(Arch::Aarch64, OsKind::Linux);
        v.networks.clear();
        let args = build_args(&v, &ctx(Accel::Hvf)).unwrap();
        assert!(!args.contains(&"-netdev".to_string()));
        assert!(!all(&args, "-device").iter().any(|d| d.contains("net")));
    }

    #[test]
    fn extra_args_are_split_and_appended() {
        let v = vm(Arch::Aarch64, OsKind::Linux);
        let mut c = ctx(Accel::Hvf);
        c.extra_args = r#"-device "virtio-rng-pci,id=rng 0" -s"#;
        let args = build_args(&v, &c).unwrap();
        assert_eq!(
            args[args.len() - 3..],
            ["-device", "virtio-rng-pci,id=rng 0", "-s"]
        );
        c.extra_args = "-device 'oops";
        assert!(matches!(build_args(&v, &c), Err(Error::InvalidConfig(_))));
    }

    #[test]
    fn vnc_screen_on_aarch64() {
        let mut v = vm(Arch::Aarch64, OsKind::Linux);
        v.display.vnc = true;
        v.display.device = "ramfb".into();
        let args = build_args(&v, &ctx(Accel::Hvf)).unwrap();
        assert_eq!(
            value(&args, "-vnc"),
            "127.0.0.1:1,websocket=127.0.0.1:5701,password=on"
        );
        let devices = all(&args, "-device");
        assert!(
            devices.contains(&"ramfb,id=video0".to_owned()),
            "{devices:?}"
        );
        // The USB keyboard and tablet are there anyway; no second tablet.
        assert_eq!(
            devices
                .iter()
                .filter(|d| d.starts_with("usb-tablet"))
                .count(),
            1
        );
        assert_eq!(value(&args, "-display"), "none");
    }

    #[test]
    fn vnc_screen_on_x86_adds_a_tablet() {
        let mut v = vm(Arch::X86_64, OsKind::Linux);
        v.display.vnc = true;
        v.display.device = "virtio-vga".into();
        let args = build_args(&v, &ctx(Accel::Tcg)).unwrap();
        let devices = all(&args, "-device");
        assert!(
            devices.contains(&"virtio-vga,id=video0".to_owned()),
            "{devices:?}"
        );
        assert!(
            devices.contains(&"qemu-xhci,id=usb".to_owned()),
            "{devices:?}"
        );
        assert!(
            devices.contains(&"usb-tablet,bus=usb.0".to_owned()),
            "{devices:?}"
        );
        assert!(value(&args, "-vnc").starts_with("127.0.0.1:1,"));
    }

    #[test]
    fn screen_vms_get_a_clipboard_agent_port() {
        let v = vm(Arch::Aarch64, OsKind::Linux);
        let args = build_args(&v, &ctx(Accel::Hvf)).unwrap();
        assert_eq!(
            all(&args, "-chardev")[1],
            "qemu-vdagent,id=vdagent,name=vdagent,clipboard=on"
        );
        let devices = all(&args, "-device");
        assert!(devices.contains(&"virtio-serial-pci,id=vdagent-serial".to_owned()));
        assert!(devices.contains(
            &"virtserialport,bus=vdagent-serial.0,chardev=vdagent,name=com.redhat.spice.0"
                .to_owned()
        ));
        let mut headless = v.clone();
        headless.display.vnc = false;
        let args = build_args(&headless, &ctx(Accel::Hvf)).unwrap();
        assert_eq!(all(&args, "-chardev").len(), 1, "only the serial port");
    }

    #[test]
    fn keyboard_layout_goes_to_qemu_unless_default() {
        let mut v = vm(Arch::Aarch64, OsKind::Linux);
        let args = build_args(&v, &ctx(Accel::Hvf)).unwrap();
        assert!(!args.contains(&"-k".to_owned()), "en-us is QEMU's default");
        v.display.keyboard_layout = "de-ch".into();
        let args = build_args(&v, &ctx(Accel::Hvf)).unwrap();
        assert_eq!(value(&args, "-k"), "de-ch");
        v.display.vnc = false;
        let args = build_args(&v, &ctx(Accel::Hvf)).unwrap();
        assert!(!args.contains(&"-k".to_owned()), "no screen, no layout");
    }

    #[test]
    fn empty_display_device_gets_a_default() {
        for (arch, want) in [
            (Arch::Aarch64, "virtio-gpu-pci,id=video0"),
            (Arch::X86_64, "virtio-vga,id=video0"),
        ] {
            let mut v = vm(arch, OsKind::Linux);
            v.display.vnc = true;
            v.display.device = " ".into();
            let args = build_args(&v, &ctx(Accel::Tcg)).unwrap();
            assert!(all(&args, "-device").contains(&want.to_owned()), "{arch:?}");
        }
    }

    #[test]
    fn headless_without_vnc_or_ports() {
        let mut v = vm(Arch::X86_64, OsKind::Linux);
        v.display.vnc = false;
        let args = build_args(&v, &ctx(Accel::Tcg)).unwrap();
        assert!(!args.contains(&"-vnc".to_owned()));
        assert!(!args
            .iter()
            .any(|a| a.contains("video0") || a.contains("tablet")));
        v.display.vnc = true;
        let mut c = ctx(Accel::Tcg);
        c.console = None;
        let args = build_args(&v, &c).unwrap();
        assert!(!args.contains(&"-vnc".to_owned()));
    }

    #[test]
    fn tpm_per_arch() {
        let mut v = vm(Arch::X86_64, OsKind::Linux);
        let args = build_args(&v, &ctx(Accel::Tcg)).unwrap();
        assert!(!args.contains(&"-tpmdev".to_owned()));
        v.system.tpm = true;
        let args = build_args(&v, &ctx(Accel::Tcg)).unwrap();
        assert_eq!(value(&args, "-tpmdev"), "emulator,id=tpm0,chardev=chrtpm");
        assert!(all(&args, "-chardev").contains(&"socket,id=chrtpm,path=run/swtpm.sock".into()));
        assert!(all(&args, "-device").contains(&"tpm-tis,tpmdev=tpm0".into()));
        let mut v = vm(Arch::Aarch64, OsKind::Linux);
        v.system.tpm = true;
        let args = build_args(&v, &ctx(Accel::Hvf)).unwrap();
        assert!(all(&args, "-device").contains(&"tpm-tis-device,ppi=off,tpmdev=tpm0".into()));
        for accel in [Accel::Tcg, Accel::Kvm] {
            let args = build_args(&v, &ctx(accel)).unwrap();
            assert!(all(&args, "-device").contains(&"tpm-tis-device,tpmdev=tpm0".into()));
        }
    }

    #[test]
    fn secure_boot_x86_uses_secure_code_and_smm() {
        let mut v = vm(Arch::X86_64, OsKind::Linux);
        v.system.secure_boot = true;
        let args = build_args(&v, &ctx(Accel::Tcg)).unwrap();
        assert_eq!(value(&args, "-machine"), "q35,smm=on");
        assert!(all(&args, "-drive")[0].ends_with("file=/qemu/share/edk2-x86_64-secure-code.fd"));
        assert_eq!(
            all(&args, "-global"),
            [
                "driver=cfi.pflash01,property=secure,value=on",
                "ICH9-LPC.disable_s3=1"
            ]
        );
        v.system.firmware = Firmware::Bios;
        assert!(build_args(&v, &ctx(Accel::Tcg)).is_err());
    }

    #[test]
    fn secure_boot_without_firmware_is_a_clear_error() {
        let mut v = vm(Arch::Aarch64, OsKind::Linux);
        v.system.secure_boot = true;
        let err = build_args(&v, &ctx(Accel::Hvf)).unwrap_err().to_string();
        assert!(err.contains("no Secure Boot firmware for ARM"), "{err}");
    }

    #[test]
    fn ide_drives_on_the_pc_machine_only() {
        use DriveInterface::Ide;
        use DriveKind::*;
        let mut v = vm(Arch::X86_64, OsKind::Other);
        v.system.machine = "pc".into();
        v.system.firmware = Firmware::Bios;
        v.display.vnc = false;
        v.networks.clear();
        v.drives = vec![
            drive("disk0", Disk, Ide, Some("disks/disk0.qcow2")),
            drive("cd0", Cdrom, Ide, Some("/x.iso")),
            drive("cd1", Cdrom, Ide, None),
        ];
        let args = build_args(&v, &ctx(Accel::Tcg)).unwrap();
        assert_eq!(
            all(&args, "-device"),
            [
                "ide-hd,bus=ide.0,unit=0,id=dev-disk0,drive=disk0,bootindex=0",
                "ide-cd,bus=ide.0,unit=1,id=dev-cd0,drive=cd0,bootindex=1",
                "ide-cd,bus=ide.1,unit=0,id=dev-cd1",
            ]
        );
        v.system.machine = "q35".into();
        let err = build_args(&v, &ctx(Accel::Tcg)).unwrap_err().to_string();
        assert!(err.contains("\"pc\" machine"), "{err}");
    }

    /// Ejecting the ISO from a USB CD drive must not change the PCI devices, or the
    /// guest's network card gets a new name after installing.
    #[test]
    fn usb_cd_keeps_the_pci_layout_with_or_without_a_medium() {
        let pci = |args: &[String]| -> Vec<String> {
            all(args, "-device")
                .into_iter()
                .filter(|d| d.contains("-pci") || d.starts_with("qemu-xhci"))
                .map(|d| d.split(',').next().unwrap().to_owned())
                .collect()
        };
        let mut v = vm(Arch::Aarch64, OsKind::Linux);
        let empty = build_args(&v, &ctx(Accel::Hvf)).unwrap();
        v.drives[1].path = Some("/x.iso".into());
        let full = build_args(&v, &ctx(Accel::Hvf)).unwrap();
        assert!(all(&full, "-device")
            .iter()
            .any(|d| d.starts_with("usb-storage")));
        assert!(all(&empty, "-device")
            .iter()
            .any(|d| d.starts_with("scsi-cd")));
        assert_eq!(pci(&empty), pci(&full));
    }

    /// Golden command lines for every preset, native (hvf on macOS, kvm on Linux) and emulated.
    #[test]
    fn presets_golden() {
        for arch in Arch::ALL {
            for os in [OsKind::Linux, OsKind::Windows, OsKind::Other] {
                for accel in [Accel::Hvf, Accel::Kvm, Accel::Tcg] {
                    let args = build_args(&vm(arch, os), &ctx(accel)).unwrap();
                    let name = format!("{arch:?}_{os:?}_{}", accel.qemu_name()).to_lowercase();
                    insta::assert_snapshot!(name, args.join("\n"));
                }
            }
        }
    }
}
