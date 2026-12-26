//! Locating the UEFI (edk2) firmware that ships with QEMU, under `<qemu prefix>/share/qemu`,
//! and, for what is still missing, through QEMU's firmware descriptors
//! (`<dir>/firmware/*.json`, see [`fill_from_descriptors`]): Linux distributions install
//! their edk2 builds elsewhere (`/usr/share/OVMF`, `/usr/share/edk2/…`) under other names.
//! Missing firmware is reported as a warning, never as an error.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::Arch;

/// Whether a firmware file is the read-only code image or the per-VM variable store template.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum FirmwareRole {
    Code,
    Vars,
    /// Code image built with Secure Boot (optional).
    SecureCode,
    /// Variable store template with Secure Boot keys already enrolled (optional).
    SecureVars,
}

/// One firmware file Jellybean looks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct FirmwareFile {
    pub arch: Arch,
    pub role: FirmwareRole,
    pub file_name: String,
    /// Where it was found, if anywhere.
    pub path: Option<PathBuf>,
    /// Nice to have (Secure Boot); its absence is not a problem.
    pub optional: bool,
}

/// The firmware files found for a QEMU installation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Type)]
pub struct FirmwareInfo {
    /// The `share/qemu` directory that was searched first, if one exists.
    pub share_dir: Option<PathBuf>,
    pub files: Vec<FirmwareFile>,
}

/// The files we need, per architecture and role.
pub const FIRMWARE_FILES: [(Arch, FirmwareRole, &str); 4] = [
    (Arch::Aarch64, FirmwareRole::Code, "edk2-aarch64-code.fd"),
    (Arch::Aarch64, FirmwareRole::Vars, "edk2-arm-vars.fd"),
    (Arch::X86_64, FirmwareRole::Code, "edk2-x86_64-code.fd"),
    (Arch::X86_64, FirmwareRole::Vars, "edk2-i386-vars.fd"),
];

/// Optional Secure Boot files, with the names they go by in QEMU's own build and in
/// common distribution packages (first found wins). Homebrew's QEMU ships only the x86
/// secure code; nobody ships enrolled vars for it.
pub const OPTIONAL_FIRMWARE_FILES: [(Arch, FirmwareRole, &[&str]); 4] = [
    (
        Arch::Aarch64,
        FirmwareRole::SecureCode,
        &["edk2-aarch64-secure-code.fd"],
    ),
    (
        Arch::Aarch64,
        FirmwareRole::SecureVars,
        &["edk2-aarch64-secure-vars.fd", "edk2-arm-secure-vars.fd"],
    ),
    (
        Arch::X86_64,
        FirmwareRole::SecureCode,
        &["edk2-x86_64-secure-code.fd"],
    ),
    (
        Arch::X86_64,
        FirmwareRole::SecureVars,
        &[
            "edk2-x86_64-secure-vars.fd",
            "edk2-i386-secure-vars.fd",
            "OVMF_VARS_4M.ms.fd",
        ],
    ),
];

impl FirmwareInfo {
    /// Path of a firmware file, if found.
    pub fn get(&self, arch: Arch, role: FirmwareRole) -> Option<&Path> {
        self.files
            .iter()
            .find(|f| f.arch == arch && f.role == role)
            .and_then(|f| f.path.as_deref())
    }

    /// Records `path` as the file for `arch` and `role`; the shown name becomes its own.
    fn set(&mut self, arch: Arch, role: FirmwareRole, path: &Path) {
        if let Some(f) = self
            .files
            .iter_mut()
            .find(|f| f.arch == arch && f.role == role)
        {
            if let Some(name) = path.file_name() {
                f.file_name = name.to_string_lossy().into_owned();
            }
            f.path = Some(path.to_path_buf());
        }
    }

    /// Secure Boot is possible for `arch` (a Secure Boot code image exists).
    pub fn secure_boot(&self, arch: Arch) -> bool {
        self.get(arch, FirmwareRole::SecureCode).is_some()
    }

    /// Required file names that were not found.
    pub fn missing(&self) -> Vec<&str> {
        self.files
            .iter()
            .filter(|f| f.path.is_none() && !f.optional)
            .map(|f| f.file_name.as_str())
            .collect()
    }
}

/// Candidate `share/qemu` directories for a QEMU binary: `<bin>/../share/qemu`, then the
/// same for the binary's resolved symlink target (Homebrew links into its Cellar).
pub fn share_dirs_for(binary: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut add = |bin: &Path| {
        if let Some(prefix) = bin.parent().and_then(Path::parent) {
            let d = prefix.join("share").join("qemu");
            if !out.contains(&d) {
                out.push(d);
            }
        }
    };
    add(binary);
    if let Ok(real) = std::fs::canonicalize(binary) {
        add(&real);
    }
    out
}

/// System-wide descriptor directories, searched after each QEMU `share` dir's
/// `firmware/` (`/etc` overrides a same-named file in `/usr/share`, as in QEMU's spec).
pub const DESCRIPTOR_DIRS: [&str; 2] = ["/etc/qemu/firmware", "/usr/share/qemu/firmware"];

/// The firmware of the QEMU installation in `binaries` (file lookups only: cheap): by
/// name in its `share/qemu` dirs, then through the descriptors in their `firmware/`
/// subfolders and in `system_descriptor_dirs` (usually [`DESCRIPTOR_DIRS`]).
pub fn firmware_for(
    binaries: &super::QemuBinaries,
    system_descriptor_dirs: &[PathBuf],
) -> FirmwareInfo {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for d in Arch::ALL
        .iter()
        .filter_map(|&a| binaries.system(a))
        .flat_map(share_dirs_for)
    {
        if !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    let mut info = locate_firmware(&dirs);
    let mut descriptor_dirs: Vec<PathBuf> = dirs.iter().map(|d| d.join("firmware")).collect();
    for d in system_descriptor_dirs {
        if !descriptor_dirs.contains(d) {
            descriptor_dirs.push(d.clone());
        }
    }
    fill_from_descriptors(&mut info, &descriptor_dirs);
    info
}

/// A QEMU firmware descriptor (`docs/interop/firmware.json`); only the fields we use.
#[derive(Debug, Deserialize)]
struct Descriptor {
    #[serde(rename = "interface-types", default)]
    interface_types: Vec<String>,
    mapping: Mapping,
    #[serde(default)]
    targets: Vec<Target>,
    #[serde(default)]
    features: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Mapping {
    device: String,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    executable: Option<FlashFile>,
    #[serde(rename = "nvram-template", default)]
    nvram_template: Option<FlashFile>,
}

#[derive(Debug, Deserialize)]
struct FlashFile {
    filename: PathBuf,
    #[serde(default)]
    format: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Target {
    architecture: String,
    #[serde(default)]
    machines: Vec<String>,
}

/// A descriptor Jellybean can start a VM with: raw split pflash for one of our machines.
#[derive(Debug)]
struct Usable {
    arches: Vec<Arch>,
    code: PathBuf,
    vars: Option<PathBuf>,
    secure: bool,
    enrolled: bool,
    requires_smm: bool,
}

/// Confidential-computing builds: they need a machine setup Jellybean does not make.
const UNSUPPORTED_FEATURES: [&str; 3] = ["amd-sev-es", "amd-sev-snp", "intel-tdx"];

impl Descriptor {
    fn usable(self) -> Option<Usable> {
        let raw = |f: &FlashFile| f.format.as_deref().is_none_or(|x| x == "raw");
        let has = |name: &str| self.features.iter().any(|f| f == name);
        if !self.interface_types.iter().any(|t| t == "uefi")
            || self.mapping.device != "flash"
            || self.mapping.mode.as_deref().is_some_and(|m| m != "split")
            || UNSUPPORTED_FEATURES.iter().any(|f| has(f))
        {
            return None;
        }
        let code = self.mapping.executable.as_ref().filter(|f| raw(f))?;
        if !code.filename.is_file() {
            return None;
        }
        let vars = self
            .mapping
            .nvram_template
            .as_ref()
            .filter(|f| raw(f) && f.filename.is_file())
            .map(|f| f.filename.clone());
        // Our machines: q35 for x86 guests, virt for ARM ones.
        let arches: Vec<Arch> = self
            .targets
            .iter()
            .filter_map(|t| {
                let (arch, machine) = match t.architecture.as_str() {
                    "x86_64" => (Arch::X86_64, "q35"),
                    "aarch64" => (Arch::Aarch64, "virt"),
                    _ => return None,
                };
                t.machines
                    .iter()
                    .any(|m| m.trim_start_matches("pc-").starts_with(machine))
                    .then_some(arch)
            })
            .collect();
        if arches.is_empty() {
            return None;
        }
        Some(Usable {
            arches,
            code: code.filename.clone(),
            vars,
            secure: has("secure-boot"),
            enrolled: has("enrolled-keys"),
            requires_smm: has("requires-smm"),
        })
    }
}

/// The `*.json` descriptors in `dirs`, in the order QEMU's spec gives them: by file name;
/// for the same name the earlier directory wins.
fn descriptor_files(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut by_name: BTreeMap<std::ffi::OsString, PathBuf> = BTreeMap::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for e in entries.flatten() {
            let path = e.path();
            if path.extension().is_some_and(|x| x == "json") {
                by_name.entry(e.file_name()).or_insert(path);
            }
        }
    }
    by_name.into_values().collect()
}

/// Fills firmware the file-name lookup did not find from QEMU's firmware descriptors in
/// `dirs` (first usable descriptor wins). Per architecture, the code image and its
/// variables template always come from the same descriptor, so their sizes match:
/// - no plain Code + Vars pair → both from the first descriptor without Secure Boot;
/// - no Secure Boot code → from the first Secure Boot descriptor with enrolled keys (its
///   template becomes the Secure Boot vars), else from any Secure Boot descriptor.
pub fn fill_from_descriptors(info: &mut FirmwareInfo, dirs: &[PathBuf]) {
    let usable: Vec<Usable> = descriptor_files(dirs)
        .iter()
        .filter_map(|p| std::fs::read(p).ok())
        .filter_map(|bytes| serde_json::from_slice::<Descriptor>(&bytes).ok())
        .filter_map(Descriptor::usable)
        .collect();
    for arch in Arch::ALL {
        let for_arch = || usable.iter().filter(|u| u.arches.contains(&arch));
        let found = |info: &FirmwareInfo, role| info.get(arch, role).is_some();
        if !(found(info, FirmwareRole::Code) && found(info, FirmwareRole::Vars)) {
            if let Some(u) = for_arch().find(|u| !u.secure && !u.requires_smm && u.vars.is_some()) {
                info.set(arch, FirmwareRole::Code, &u.code);
                info.set(
                    arch,
                    FirmwareRole::Vars,
                    u.vars.as_deref().unwrap_or(&u.code),
                );
            }
        }
        if !found(info, FirmwareRole::SecureCode) {
            let enrolled = for_arch().find(|u| u.secure && u.enrolled && u.vars.is_some());
            if let Some(u) = enrolled.or_else(|| for_arch().find(|u| u.secure)) {
                info.set(arch, FirmwareRole::SecureCode, &u.code);
                if let (true, Some(v)) = (u.enrolled, &u.vars) {
                    info.set(arch, FirmwareRole::SecureVars, v);
                }
            }
        }
    }
}

/// Looks for every file in [`FIRMWARE_FILES`] and [`OPTIONAL_FIRMWARE_FILES`] in the
/// given directories (first hit wins).
pub fn locate_firmware(share_dirs: &[PathBuf]) -> FirmwareInfo {
    let find = |name: &str| {
        share_dirs
            .iter()
            .map(|d| d.join(name))
            .find(|p| p.is_file())
    };
    let mut files: Vec<FirmwareFile> = FIRMWARE_FILES
        .iter()
        .map(|&(arch, role, name)| FirmwareFile {
            arch,
            role,
            file_name: name.to_string(),
            path: find(name),
            optional: false,
        })
        .collect();
    for &(arch, role, names) in &OPTIONAL_FIRMWARE_FILES {
        let hit = names.iter().find_map(|n| find(n).map(|p| (*n, p)));
        files.push(FirmwareFile {
            arch,
            role,
            file_name: hit.as_ref().map_or(names[0], |h| h.0).to_string(),
            path: hit.map(|h| h.1),
            optional: true,
        });
    }
    FirmwareInfo {
        share_dir: share_dirs.iter().find(|d| d.is_dir()).cloned(),
        files,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn finds_firmware_next_to_the_binary() {
        let prefix = tempfile::tempdir().unwrap();
        let bin_dir = prefix.path().join("bin");
        let share = prefix.path().join("share/qemu");
        fs::create_dir_all(&bin_dir).unwrap();
        fs::create_dir_all(&share).unwrap();
        for name in [
            "edk2-aarch64-code.fd",
            "edk2-arm-vars.fd",
            "edk2-x86_64-code.fd",
        ] {
            fs::write(share.join(name), b"fw").unwrap();
        }
        let dirs = share_dirs_for(&bin_dir.join("qemu-system-aarch64"));
        let fw = locate_firmware(&dirs);
        assert_eq!(fw.share_dir.as_deref(), Some(share.as_path()));
        assert_eq!(
            fw.get(Arch::Aarch64, FirmwareRole::Code),
            Some(share.join("edk2-aarch64-code.fd").as_path())
        );
        assert!(fw.get(Arch::X86_64, FirmwareRole::Vars).is_none());
        assert_eq!(fw.missing(), vec!["edk2-i386-vars.fd"]);
        assert!(!fw.secure_boot(Arch::X86_64));
    }

    #[test]
    fn optional_secure_boot_files_by_any_known_name() {
        let share = tempfile::tempdir().unwrap();
        fs::write(share.path().join("edk2-x86_64-secure-code.fd"), b"fw").unwrap();
        fs::write(share.path().join("OVMF_VARS_4M.ms.fd"), b"vars").unwrap();
        let fw = locate_firmware(&[share.path().to_path_buf()]);
        assert!(fw.secure_boot(Arch::X86_64));
        assert!(!fw.secure_boot(Arch::Aarch64));
        assert_eq!(
            fw.get(Arch::X86_64, FirmwareRole::SecureVars),
            Some(share.path().join("OVMF_VARS_4M.ms.fd").as_path())
        );
        // Optional files never count as missing.
        assert_eq!(fw.missing().len(), 4);
    }

    #[cfg(unix)]
    #[test]
    fn follows_symlinked_binaries_into_their_real_prefix() {
        let root = tempfile::tempdir().unwrap();
        let cellar = root.path().join("Cellar/qemu/9.2.0");
        fs::create_dir_all(cellar.join("bin")).unwrap();
        fs::create_dir_all(cellar.join("share/qemu")).unwrap();
        fs::write(cellar.join("bin/qemu-system-x86_64"), b"").unwrap();
        fs::write(cellar.join("share/qemu/edk2-x86_64-code.fd"), b"fw").unwrap();
        fs::create_dir_all(root.path().join("bin")).unwrap();
        let link = root.path().join("bin/qemu-system-x86_64");
        std::os::unix::fs::symlink(cellar.join("bin/qemu-system-x86_64"), &link).unwrap();

        let fw = locate_firmware(&share_dirs_for(&link));
        assert!(fw.get(Arch::X86_64, FirmwareRole::Code).is_some());
    }

    /// Writes a descriptor `dir/name` for `arch` (machine pattern `machine`) whose code and
    /// vars files are created in `fw`; returns their paths.
    fn descriptor(
        dir: &Path,
        fw: &Path,
        name: &str,
        arch: &str,
        machine: &str,
        features: &[&str],
    ) -> (PathBuf, PathBuf) {
        fs::create_dir_all(dir).unwrap();
        fs::create_dir_all(fw).unwrap();
        let stem = name.trim_end_matches(".json");
        let code = fw.join(format!("{stem}_CODE.fd"));
        let vars = fw.join(format!("{stem}_VARS.fd"));
        fs::write(&code, b"code").unwrap();
        fs::write(&vars, b"vars").unwrap();
        let json = serde_json::json!({
            "description": stem,
            "interface-types": ["uefi"],
            "mapping": {
                "device": "flash",
                "executable": { "filename": code, "format": "raw" },
                "nvram-template": { "filename": vars, "format": "raw" }
            },
            "targets": [{ "architecture": arch, "machines": [machine] }],
            "features": features,
            "tags": []
        });
        fs::write(dir.join(name), json.to_string()).unwrap();
        (code, vars)
    }

    #[test]
    fn descriptors_fill_firmware_like_ubuntu() {
        let root = tempfile::tempdir().unwrap();
        let d = root.path().join("firmware");
        let fw = root.path().join("OVMF");
        let x_ms = descriptor(
            &d,
            &fw,
            "40-x86-ms.json",
            "x86_64",
            "pc-q35-*",
            &["enrolled-keys", "requires-smm", "secure-boot"],
        );
        descriptor(
            &d,
            &fw,
            "50-x86-sb.json",
            "x86_64",
            "pc-q35-*",
            &["requires-smm", "secure-boot"],
        );
        let x = descriptor(
            &d,
            &fw,
            "60-x86.json",
            "x86_64",
            "pc-i440fx-*",
            &["acpi-s3"],
        );
        // i440fx only: not our machine, so the q35 one below is used.
        let x_q35 = descriptor(&d, &fw, "61-x86.json", "x86_64", "pc-q35-*", &["amd-sev"]);
        let a = descriptor(&d, &fw, "60-arm.json", "aarch64", "virt-*", &[]);
        let mut info = locate_firmware(&[]);
        fill_from_descriptors(&mut info, std::slice::from_ref(&d));

        let get = |arch, role| info.get(arch, role).map(Path::to_path_buf);
        assert_ne!(get(Arch::X86_64, FirmwareRole::Code), Some(x.0));
        assert_eq!(get(Arch::X86_64, FirmwareRole::Code), Some(x_q35.0.clone()));
        assert_eq!(get(Arch::X86_64, FirmwareRole::Vars), Some(x_q35.1));
        assert_eq!(get(Arch::X86_64, FirmwareRole::SecureCode), Some(x_ms.0));
        assert_eq!(get(Arch::X86_64, FirmwareRole::SecureVars), Some(x_ms.1));
        assert_eq!(get(Arch::Aarch64, FirmwareRole::Code), Some(a.0));
        assert_eq!(get(Arch::Aarch64, FirmwareRole::Vars), Some(a.1));
        assert!(!info.secure_boot(Arch::Aarch64));
        assert!(info.missing().is_empty());
        // The checklist shows the real file names.
        let code = info
            .files
            .iter()
            .find(|f| f.arch == Arch::X86_64 && f.role == FirmwareRole::Code);
        assert_eq!(code.unwrap().file_name, "61-x86_CODE.fd");
    }

    #[test]
    fn descriptors_skip_what_we_cannot_boot() {
        let root = tempfile::tempdir().unwrap();
        let d = root.path().join("firmware");
        let fw = root.path().join("fw");
        descriptor(
            &d,
            &fw,
            "10-sev.json",
            "x86_64",
            "pc-q35-*",
            &["amd-sev-snp"],
        );
        descriptor(&d, &fw, "20-riscv.json", "riscv64", "virt-*", &[]);
        descriptor(
            &d,
            &fw,
            "30-smm.json",
            "x86_64",
            "pc-q35-*",
            &["requires-smm"],
        );
        fs::write(
            d.join("40-memory.json"),
            r#"{"interface-types":["uefi"],
            "mapping":{"device":"memory","filename":"/x.fd"},
            "targets":[{"architecture":"x86_64","machines":["pc-q35-*"]}]}"#,
        )
        .unwrap();
        fs::write(d.join("50-broken.json"), "{ not json").unwrap();
        let (code, _) = descriptor(&d, &fw, "60-x86.json", "x86_64", "pc-q35-*", &[]);
        fs::remove_file(&code).unwrap(); // points at a file that is gone
        let mut info = locate_firmware(&[]);
        fill_from_descriptors(&mut info, &[d]);
        assert_eq!(info.missing().len(), 4);
        assert!(!info.secure_boot(Arch::X86_64));
    }

    #[test]
    fn found_by_name_wins_and_etc_overrides_usr_share() {
        let root = tempfile::tempdir().unwrap();
        let share = root.path().join("share/qemu");
        fs::create_dir_all(&share).unwrap();
        for name in ["edk2-aarch64-code.fd", "edk2-arm-vars.fd"] {
            fs::write(share.join(name), b"fw").unwrap();
        }
        let etc = root.path().join("etc");
        let usr = root.path().join("usr");
        let fw = root.path().join("fw");
        descriptor(
            &usr,
            &fw.join("usr"),
            "60-arm.json",
            "aarch64",
            "virt-*",
            &[],
        );
        descriptor(
            &usr,
            &fw.join("usr"),
            "60-x86.json",
            "x86_64",
            "pc-q35-*",
            &[],
        );
        let etc_x86 = descriptor(
            &etc,
            &fw.join("etc"),
            "60-x86.json",
            "x86_64",
            "pc-q35-*",
            &[],
        );
        let mut info = locate_firmware(std::slice::from_ref(&share));
        fill_from_descriptors(&mut info, &[etc, usr]);
        assert_eq!(
            info.get(Arch::Aarch64, FirmwareRole::Code),
            Some(share.join("edk2-aarch64-code.fd").as_path())
        );
        assert_eq!(
            info.get(Arch::X86_64, FirmwareRole::Code),
            Some(etc_x86.0.as_path())
        );
        assert_eq!(
            info.get(Arch::X86_64, FirmwareRole::Vars),
            Some(etc_x86.1.as_path())
        );
    }

    /// The descriptors of the QEMU installed here, if any (Linux): print what they give.
    #[test]
    fn host_descriptors_parse() {
        let mut info = locate_firmware(&[]);
        let dirs: Vec<PathBuf> = DESCRIPTOR_DIRS.iter().map(PathBuf::from).collect();
        fill_from_descriptors(&mut info, &dirs);
        for f in &info.files {
            eprintln!("{:?} {:?}: {:?}", f.arch, f.role, f.path);
        }
    }

    #[test]
    fn nothing_found_is_not_an_error() {
        let fw = locate_firmware(&[PathBuf::from("/nonexistent/share/qemu")]);
        assert_eq!(fw.share_dir, None);
        assert_eq!(fw.missing().len(), 4);
    }
}
