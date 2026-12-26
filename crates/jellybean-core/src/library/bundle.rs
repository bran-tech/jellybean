//! One VM on disk: `<name>.jellybean/{vm.toml, disks/, efi/, logs/, run/}`.

use std::io::{ErrorKind as IoKind, Write};
use std::path::{Path, PathBuf};

use crate::config::{Drive, DriveInterface, Firmware, VmConfig, SCHEMA_VERSION};
use crate::disk::QemuImg;
use crate::host::{FirmwareInfo, FirmwareRole};
use crate::{Error, Result};

/// Extension of a bundle folder.
pub const BUNDLE_EXT: &str = "jellybean";
/// The configuration file inside a bundle.
pub const CONFIG_FILE: &str = "vm.toml";
/// Sub-folders every bundle has.
pub const SUBDIRS: [&str; 4] = ["disks", "efi", "logs", "run"];
/// The UEFI variable store inside a bundle (qcow2, so it can take part in snapshots).
pub const EFI_VARS_FILE: &str = "efi/vars.qcow2";
/// Longest folder name we create (without the extension).
const MAX_NAME_CHARS: usize = 100;

/// A VM bundle folder and its configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    pub dir: PathBuf,
    pub config: VmConfig,
}

impl Bundle {
    /// Creates a new bundle for `config` in `root`.
    ///
    /// The folder name is the sanitised VM name; if it is taken, " 2", " 3", … is
    /// appended. The stored `name` is set to the name actually used.
    pub fn create(root: &Path, config: &VmConfig) -> Result<Bundle> {
        let base = sanitize_name(&config.name);
        let mut n = 1;
        let (dir, name) = loop {
            let name = if n == 1 {
                base.clone()
            } else {
                format!("{base} {n}")
            };
            let dir = bundle_dir(root, &name);
            match std::fs::create_dir(&dir) {
                Ok(()) => break (dir, name),
                Err(e) if e.kind() == IoKind::AlreadyExists => n += 1,
                Err(e) => return Err(e.into()),
            }
        };
        for sub in SUBDIRS {
            std::fs::create_dir(dir.join(sub))?;
        }
        let mut config = config.clone();
        config.name = name;
        let bundle = Bundle { dir, config };
        bundle.save()?;
        Ok(bundle)
    }

    /// Reads the bundle at `dir`.
    pub fn load(dir: &Path) -> Result<Bundle> {
        let path = dir.join(CONFIG_FILE);
        let text = std::fs::read_to_string(&path).map_err(|e| match e.kind() {
            IoKind::NotFound => Error::NotFound(format!("{} is missing.", path.display())),
            _ => Error::Io(e),
        })?;
        let config = from_toml(&text)?;
        Ok(Bundle {
            dir: dir.to_path_buf(),
            config,
        })
    }

    /// Renames the VM: moves the folder to `<root>/<new name>.jellybean` and saves
    /// the new `name`. The name is sanitised as in [`Bundle::create`]. Fails if another
    /// bundle already has that name.
    pub fn rename(&mut self, new_name: &str) -> Result<()> {
        let name = sanitize_name(new_name);
        let root = self
            .dir
            .parent()
            .ok_or_else(|| Error::InvalidConfig("The bundle has no parent folder.".into()))?;
        let target = bundle_dir(root, &name);
        if target != self.dir {
            // A case-only change ("debian" → "Debian") targets the same folder on
            // case-insensitive file systems; that is not a clash.
            let same_ignoring_case = target.to_string_lossy().to_lowercase()
                == self.dir.to_string_lossy().to_lowercase();
            if target.exists() && !same_ignoring_case {
                return Err(Error::InvalidConfig(format!(
                    "A VM named \"{name}\" already exists."
                )));
            }
            std::fs::rename(&self.dir, &target)?;
            self.dir = target;
        }
        self.config.name = name;
        self.save()
    }

    /// Moves the bundle to the system Trash (recoverable by the user).
    pub fn delete_to_trash(self) -> Result<()> {
        move_to_trash(&self.dir)
    }

    /// The first free drive id `<prefix>0`, `<prefix>1`, …
    pub fn next_drive_id(&self, prefix: &str) -> String {
        (0..)
            .map(|n| format!("{prefix}{n}"))
            .find(|id| self.config.drives.iter().all(|d| &d.id != id))
            .expect("unbounded range")
    }

    /// Reserves a new disk drive: picks the first `diskN` id that is free in the
    /// config and on disk, and creates an empty `disks/diskN.qcow2.part` placeholder so
    /// a concurrent import can't pick the same file. The drive is not added yet
    /// (see [`Bundle::attach_drive`]).
    pub fn reserve_disk(&self, interface: DriveInterface) -> Result<Drive> {
        std::fs::create_dir_all(self.dir.join("disks"))?;
        for n in 0.. {
            let id = format!("disk{n}");
            if self.config.drives.iter().any(|d| d.id == id) {
                continue;
            }
            let drive = Drive::new_disk(id, interface);
            let path = drive.resolve(&self.dir).expect("new disks have a path");
            if path.exists() {
                continue;
            }
            let mut part = path.into_os_string();
            part.push(".part");
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&part)
            {
                Ok(_) => return Ok(drive),
                Err(e) if e.kind() == IoKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
        unreachable!("unbounded range")
    }

    /// Adds a drive and saves.
    pub fn attach_drive(&mut self, drive: Drive) -> Result<()> {
        if self.config.drives.iter().any(|d| d.id == drive.id) {
            return Err(Error::InvalidConfig(format!(
                "Drive id \"{}\" is used twice.",
                drive.id
            )));
        }
        self.config.drives.push(drive);
        if let Err(e) = self.save() {
            self.config.drives.pop();
            return Err(e);
        }
        Ok(())
    }

    /// Creates a new empty qcow2 disk of `size_gib` in `disks/`, adds it and saves.
    pub fn add_new_disk(
        &mut self,
        img: &QemuImg,
        interface: DriveInterface,
        size_gib: u32,
    ) -> Result<Drive> {
        let drive = self.reserve_disk(interface)?;
        let dst = drive.resolve(&self.dir).expect("new disks have a path");
        let mut part = dst.clone().into_os_string();
        part.push(".part");
        let made = img
            .create_qcow2(&dst, size_gib)
            .and_then(|()| self.attach_drive(drive.clone()));
        let _ = std::fs::remove_file(&part);
        if let Err(e) = made {
            let _ = std::fs::remove_file(&dst);
            return Err(e);
        }
        Ok(drive)
    }

    /// Removes drive `id` from the config and saves. Returns the image to throw away: a
    /// disk image inside the bundle (an ISO or a file elsewhere is never touched).
    pub fn remove_drive(&mut self, id: &str) -> Result<Option<PathBuf>> {
        let index = self
            .config
            .drives
            .iter()
            .position(|d| d.id == id)
            .ok_or_else(|| Error::NotFound(format!("This VM has no drive \"{id}\".")))?;
        let drive = self.config.drives.remove(index);
        if let Err(e) = self.save() {
            self.config.drives.insert(index, drive);
            return Err(e);
        }
        let inside = drive.kind == crate::config::DriveKind::Disk
            && drive.path.as_ref().is_some_and(|p| p.is_relative());
        Ok(inside
            .then(|| drive.resolve(&self.dir))
            .flatten()
            .filter(|p| p.exists()))
    }

    /// Grows disk `id` to `size_gib`. The caller makes sure the VM is stopped.
    pub fn resize_disk(&self, img: &QemuImg, id: &str, size_gib: u32) -> Result<()> {
        let drive = self
            .config
            .drives
            .iter()
            .find(|d| d.id == id && d.kind == crate::config::DriveKind::Disk)
            .ok_or_else(|| Error::NotFound(format!("This VM has no disk \"{id}\".")))?;
        let path = drive
            .resolve(&self.dir)
            .ok_or_else(|| Error::NotFound(format!("Disk \"{id}\" has no image.")))?;
        img.resize(&path, u64::from(size_gib) << 30)
    }

    /// Imports a disk image into `disks/<id>.qcow2`, adds it as a drive and saves.
    pub fn import_disk(
        &mut self,
        img: &QemuImg,
        src: &Path,
        interface: DriveInterface,
        on_progress: impl FnMut(f32),
    ) -> Result<Drive> {
        let drive = self.reserve_disk(interface)?;
        let dst = drive.resolve(&self.dir).expect("new disks have a path");
        img.convert_to_qcow2(src, &dst, on_progress)?;
        if let Err(e) = self.attach_drive(drive.clone()) {
            let _ = std::fs::remove_file(&dst);
            return Err(e);
        }
        Ok(drive)
    }

    /// For UEFI VMs, creates `efi/vars.qcow2` from the architecture's edk2 vars
    /// template. Returns `None` for BIOS VMs, and keeps an existing vars file
    /// (it holds the guest's boot entries).
    pub fn create_efi_vars(
        &self,
        img: &QemuImg,
        firmware: &FirmwareInfo,
    ) -> Result<Option<PathBuf>> {
        if self.config.system.firmware != Firmware::Uefi {
            return Ok(None);
        }
        let dst = self.dir.join(EFI_VARS_FILE);
        if dst.exists() {
            return Ok(Some(dst));
        }
        // With Secure Boot, a template with enrolled keys turns it on from the first
        // boot. Without one the firmware starts in setup mode (Secure Boot capable,
        // not enforcing).
        let secure = self
            .config
            .system
            .secure_boot
            .then(|| firmware.get(self.config.arch, FirmwareRole::SecureVars))
            .flatten();
        let template = secure
            .or_else(|| firmware.get(self.config.arch, FirmwareRole::Vars))
            .ok_or_else(|| {
                Error::NotFound(format!(
                "The UEFI variables template for {} guests was not found in QEMU's share folder.",
                self.config.arch.qemu_system_binary()
            ))
            })?;
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        img.convert_to_qcow2(template, &dst, |_| {})?;
        Ok(Some(dst))
    }

    /// Path of `vm.toml`.
    pub fn config_path(&self) -> PathBuf {
        self.dir.join(CONFIG_FILE)
    }

    /// Writes `vm.toml` atomically: the text goes to `vm.toml.tmp`, is flushed to
    /// disk, then renamed over `vm.toml`, so a crash never leaves half a file.
    ///
    /// Refuses a configuration whose `schema_version` is newer than this app knows,
    /// so an older app never overwrites settings it doesn't understand.
    pub fn save(&self) -> Result<()> {
        if self.config.schema_version > SCHEMA_VERSION {
            return Err(Error::InvalidConfig(format!(
                "This VM was saved by a newer version of Jellybean (schema {}, this app knows {}). \
                 Update the app to change it.",
                self.config.schema_version, SCHEMA_VERSION
            )));
        }
        let text = to_toml(&self.config)?;
        let tmp = self.dir.join(format!("{CONFIG_FILE}.tmp"));
        {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(text.as_bytes())?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, self.config_path())?;
        Ok(())
    }
}

/// Moves a file or folder to the system Trash (recoverable by the user).
pub fn move_to_trash(path: &Path) -> Result<()> {
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut ctx = trash::TrashContext::default();
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        // NSFileManager needs no Finder automation permission (the Finder
        // method would prompt the user and can hang without a GUI session).
        ctx.set_delete_method(DeleteMethod::NsFileManager);
    }
    ctx.delete(path).map_err(|e| {
        Error::Io(std::io::Error::other(format!(
            "Could not move {} to the Trash: {e}",
            path.display()
        )))
    })
}

/// `<root>/<name>.jellybean`.
pub fn bundle_dir(root: &Path, name: &str) -> PathBuf {
    root.join(format!("{name}.{BUNDLE_EXT}"))
}

/// Serialises a configuration as TOML.
pub fn to_toml(config: &VmConfig) -> Result<String> {
    toml::to_string_pretty(config)
        .map_err(|e| Error::InvalidConfig(format!("Cannot write the VM configuration: {e}")))
}

/// Parses `vm.toml` text, migrating older schema versions.
pub fn from_toml(text: &str) -> Result<VmConfig> {
    let value: toml::Value = toml::from_str(text)
        .map_err(|e| Error::InvalidConfig(format!("vm.toml is not valid: {e}")))?;
    super::migrate(value)
}

/// Turns a VM name into a safe folder name: no path separators, colons or control
/// characters, no leading dots, trimmed, at most 100 characters, never empty.
pub fn sanitize_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let trimmed = cleaned
        .trim()
        .trim_start_matches('.')
        .trim_end_matches(['.', ' '])
        .trim();
    let short: String = trimmed.chars().take(MAX_NAME_CHARS).collect();
    let short = short.trim_end().to_string();
    if short.is_empty() {
        "Untitled".to_string()
    } else {
        short
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::OsKind;
    use crate::Arch;

    fn vm(name: &str) -> VmConfig {
        VmConfig::new(name, Arch::Aarch64, OsKind::Linux)
    }

    #[test]
    fn sanitize_examples() {
        assert_eq!(sanitize_name("Debian 12"), "Debian 12");
        assert_eq!(sanitize_name("a/b:c"), "a-b-c");
        assert_eq!(sanitize_name("  ..hidden. "), "hidden");
        assert_eq!(sanitize_name("tab\there"), "tab here");
        assert_eq!(sanitize_name("..."), "Untitled");
        assert_eq!(sanitize_name(""), "Untitled");
        assert_eq!(sanitize_name(&"x".repeat(300)).len(), 100);
        assert_eq!(sanitize_name("Ubuntu ✨"), "Ubuntu ✨");
    }

    #[test]
    fn create_makes_layout_and_config() {
        let tmp = tempfile::tempdir().unwrap();
        let b = Bundle::create(tmp.path(), &vm("Debian")).unwrap();
        assert_eq!(b.dir, tmp.path().join("Debian.jellybean"));
        for sub in SUBDIRS {
            assert!(b.dir.join(sub).is_dir(), "{sub}");
        }
        let text = std::fs::read_to_string(b.dir.join("vm.toml")).unwrap();
        assert!(text.contains("name = \"Debian\""), "{text}");
        assert!(text.contains("[system]"), "{text}");
        let back: VmConfig = toml::from_str(&text).unwrap();
        assert_eq!(back, b.config);
    }

    #[test]
    fn name_clash_appends_number() {
        let tmp = tempfile::tempdir().unwrap();
        let a = Bundle::create(tmp.path(), &vm("Win")).unwrap();
        let b = Bundle::create(tmp.path(), &vm("Win")).unwrap();
        let c = Bundle::create(tmp.path(), &vm("Win")).unwrap();
        assert_eq!(a.config.name, "Win");
        assert_eq!(b.config.name, "Win 2");
        assert_eq!(c.config.name, "Win 3");
        assert_eq!(c.dir, tmp.path().join("Win 3.jellybean"));
    }

    #[test]
    fn load_reads_back_what_create_wrote() {
        let tmp = tempfile::tempdir().unwrap();
        let b = Bundle::create(tmp.path(), &vm("A")).unwrap();
        assert_eq!(Bundle::load(&b.dir).unwrap(), b);
    }

    #[test]
    fn load_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("X.jellybean");
        std::fs::create_dir(&dir).unwrap();
        let e = Bundle::load(&dir).unwrap_err();
        assert!(matches!(e, Error::NotFound(_)), "{e:?}");
        std::fs::write(dir.join("vm.toml"), "name = 3").unwrap();
        let e = Bundle::load(&dir).unwrap_err();
        assert!(matches!(e, Error::InvalidConfig(_)), "{e:?}");
    }

    #[test]
    fn save_replaces_file_and_leaves_no_temp() {
        let tmp = tempfile::tempdir().unwrap();
        let mut b = Bundle::create(tmp.path(), &vm("A")).unwrap();
        b.config.system.cores = 7;
        b.save().unwrap();
        assert_eq!(Bundle::load(&b.dir).unwrap().config.system.cores, 7);
        assert!(!b.dir.join("vm.toml.tmp").exists());
    }

    #[test]
    fn save_refuses_newer_schema() {
        let tmp = tempfile::tempdir().unwrap();
        let mut b = Bundle::create(tmp.path(), &vm("A")).unwrap();
        let before = std::fs::read_to_string(b.config_path()).unwrap();
        b.config.schema_version = SCHEMA_VERSION + 1;
        b.config.system.cores = 9;
        let e = b.save().unwrap_err();
        assert!(matches!(e, Error::InvalidConfig(_)), "{e:?}");
        assert!(e.to_string().contains("newer version"));
        assert_eq!(std::fs::read_to_string(b.config_path()).unwrap(), before);
    }

    #[test]
    fn rename_moves_folder_and_updates_name() {
        let tmp = tempfile::tempdir().unwrap();
        let mut b = Bundle::create(tmp.path(), &vm("Old")).unwrap();
        b.rename("New/One").unwrap();
        assert_eq!(b.dir, tmp.path().join("New-One.jellybean"));
        assert!(!tmp.path().join("Old.jellybean").exists());
        assert_eq!(Bundle::load(&b.dir).unwrap().config.name, "New-One");
    }

    #[test]
    fn rename_to_same_or_case_only_name_works() {
        let tmp = tempfile::tempdir().unwrap();
        let mut b = Bundle::create(tmp.path(), &vm("debian")).unwrap();
        b.rename("debian").unwrap();
        b.rename("Debian").unwrap();
        assert_eq!(b.config.name, "Debian");
        assert_eq!(b.dir, tmp.path().join("Debian.jellybean"));
        assert!(b.dir.join("vm.toml").is_file());
    }

    #[test]
    fn rename_refuses_existing_name() {
        let tmp = tempfile::tempdir().unwrap();
        Bundle::create(tmp.path(), &vm("Taken")).unwrap();
        let mut b = Bundle::create(tmp.path(), &vm("Mine")).unwrap();
        let e = b.rename("Taken").unwrap_err();
        assert!(e.to_string().contains("already exists"), "{e}");
        assert_eq!(b.config.name, "Mine");
        assert!(tmp.path().join("Mine.jellybean").is_dir());
    }

    /// Puts a folder in the real Trash, so it only runs on request:
    /// `cargo test -p jellybean-core -- --ignored delete_to_trash`.
    #[test]
    #[ignore]
    fn delete_to_trash_removes_the_bundle() {
        let tmp = tempfile::tempdir().unwrap();
        let b = Bundle::create(tmp.path(), &vm("jellybean-trash-test")).unwrap();
        let dir = b.dir.clone();
        b.delete_to_trash().unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn next_drive_id_skips_used_ids() {
        let tmp = tempfile::tempdir().unwrap();
        let mut b = Bundle::create(tmp.path(), &vm("A")).unwrap();
        assert_eq!(b.next_drive_id("disk"), "disk0");
        b.config
            .drives
            .push(Drive::new_disk("disk0", DriveInterface::Virtio));
        b.config
            .drives
            .push(Drive::new_disk("disk2", DriveInterface::Virtio));
        assert_eq!(b.next_drive_id("disk"), "disk1");
        assert_eq!(b.next_drive_id("cd"), "cd0");
    }

    #[test]
    fn import_disk_adds_a_drive() {
        let Some(img) = crate::disk::tests::real_qemu_img() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src.raw");
        std::fs::write(&src, vec![0u8; 1024 * 1024]).unwrap();
        let mut b = Bundle::create(tmp.path(), &vm("A")).unwrap();
        let d = b
            .import_disk(&img, &src, DriveInterface::Nvme, |_| {})
            .unwrap();
        assert_eq!(d.id, "disk0");
        assert!(b.dir.join("disks/disk0.qcow2").is_file());
        assert_eq!(Bundle::load(&b.dir).unwrap().config.drives, vec![d]);
        assert!(src.exists(), "the source is left in place");
    }

    fn fake_firmware(dir: &Path) -> FirmwareInfo {
        let share = dir.join("share");
        std::fs::create_dir_all(&share).unwrap();
        for name in ["edk2-arm-vars.fd", "edk2-i386-vars.fd"] {
            std::fs::write(share.join(name), vec![0u8; 256 * 1024]).unwrap();
        }
        crate::host::firmware::locate_firmware(&[share])
    }

    #[test]
    fn efi_vars_from_template() {
        let Some(img) = crate::disk::tests::real_qemu_img() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let fw = fake_firmware(tmp.path());
        let b = Bundle::create(tmp.path(), &vm("A")).unwrap();
        let path = b.create_efi_vars(&img, &fw).unwrap().unwrap();
        assert_eq!(path, b.dir.join("efi/vars.qcow2"));
        let info = img.info(&path).unwrap();
        assert_eq!(
            (info.format.as_str(), info.virtual_size),
            ("qcow2", 256 * 1024)
        );
        // A second call keeps the existing store.
        assert_eq!(b.create_efi_vars(&img, &fw).unwrap(), Some(path));
    }

    #[test]
    fn efi_vars_skipped_for_bios_and_missing_template_is_an_error() {
        let img = QemuImg::new("/nonexistent/qemu-img");
        let tmp = tempfile::tempdir().unwrap();
        let mut x86 = VmConfig::new("x", Arch::X86_64, OsKind::Linux);
        x86.system.firmware = Firmware::Bios;
        let b = Bundle::create(tmp.path(), &x86).unwrap();
        let none = crate::host::firmware::locate_firmware(&[]);
        assert_eq!(b.create_efi_vars(&img, &none).unwrap(), None);
        let arm = Bundle::create(tmp.path(), &vm("arm")).unwrap();
        let e = arm.create_efi_vars(&img, &none).unwrap_err();
        assert!(matches!(e, Error::NotFound(_)), "{e:?}");
    }

    /// Uses the edk2 templates of the installed QEMU (64 MiB on ARM).
    #[test]
    fn efi_vars_from_real_qemu_templates() {
        let Some(img) = crate::disk::tests::real_qemu_img() else {
            return;
        };
        let bins = crate::host::QemuBinaries::find(&crate::host::SearchPaths::from_env(None, None));
        let dirs = bins
            .img
            .as_deref()
            .map(crate::host::firmware::share_dirs_for)
            .unwrap_or_default();
        let fw = crate::host::firmware::locate_firmware(&dirs);
        let tmp = tempfile::tempdir().unwrap();
        for arch in Arch::ALL {
            let Some(template) = fw.get(arch, FirmwareRole::Vars) else {
                eprintln!("no vars template for {arch:?}: skipping");
                continue;
            };
            let b = Bundle::create(tmp.path(), &VmConfig::new("v", arch, OsKind::Linux)).unwrap();
            let path = b.create_efi_vars(&img, &fw).unwrap().unwrap();
            let size = std::fs::metadata(template).unwrap().len();
            assert_eq!(img.info(&path).unwrap().virtual_size, size, "{arch:?}");
        }
    }

    #[test]
    fn unsafe_name_is_sanitised_in_folder_and_config() {
        let tmp = tempfile::tempdir().unwrap();
        let b = Bundle::create(tmp.path(), &vm("../evil")).unwrap();
        assert_eq!(b.dir.parent(), Some(tmp.path()));
        assert_eq!(b.config.name, "-evil");
    }
}
