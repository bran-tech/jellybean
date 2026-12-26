//! IPC commands for the VM library.

use std::path::PathBuf;

use jellybean_core::config::{
    default_disk_gib, fit_to_firmware, preset, DriveInterface, OsKind, VmConfig,
};
use jellybean_core::host::firmware::{locate_firmware, share_dirs_for};
use jellybean_core::host::resources::host_resources;
use jellybean_core::host::QemuBinaries;
use jellybean_core::library::{
    archive_name, copy_name, discard_import, discard_staged, export_vm as export_archive,
    fill_clone, fill_staged, move_to_trash, removable_drive, unpack_archive, Bundle, DiskSource,
    DriveStatus, HostLimits, NewDiskSpec, Tools, VmEntry,
};
use jellybean_core::runner::Supervisor;
use jellybean_core::{Arch, Error, Library, QemuImg, Result};
use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use tauri::{AppHandle, State};
use tauri_specta::Event;

use crate::commands::search_paths;
use crate::state::AppState;

/// A starting configuration for the create form.
#[derive(Debug, Clone, Serialize, Type)]
pub struct VmPreset {
    pub config: VmConfig,
    /// Suggested size of the new disk.
    pub disk_gib: u32,
}

/// Progress of a long operation started by the UI, which chose `op_id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, Event)]
pub struct OpProgress {
    pub op_id: String,
    /// 0–100.
    pub percent: f32,
}

/// A window changed the library (saved settings, renamed, created, deleted…): the other
/// windows reload. Sent by the UI; `from` is the sender's window label.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, Event)]
pub struct LibraryChanged {
    pub from: String,
}

/// Every VM in the library, sorted by name. Broken bundles are included with an error.
#[tauri::command]
pub async fn list_vms(state: State<'_, AppState>) -> Result<Vec<VmEntry>> {
    state.run(|lib| lib.list()).await
}

#[tauri::command]
pub async fn get_vm(state: State<'_, AppState>, id: Uuid) -> Result<VmEntry> {
    state.run(move |lib| lib.get(id)).await
}

/// The preset for `arch` and `os`, to fill the create form. Secure Boot is turned
/// off where this QEMU has no Secure Boot firmware for `arch`.
#[tauri::command]
pub fn vm_preset(arch: Arch, os: OsKind) -> VmPreset {
    let mut config = preset(arch, os);
    fit_to_firmware(&mut config, &tools().firmware);
    crate::prefs::current().apply_defaults(&mut config);
    VmPreset {
        config,
        disk_gib: default_disk_gib(os),
    }
}

/// Creates a VM; `new_disk` creates the images for its new disk drives.
#[tauri::command]
pub async fn create_vm(
    state: State<'_, AppState>,
    config: VmConfig,
    new_disk: Option<NewDiskSpec>,
) -> Result<VmEntry> {
    state
        .run(move |lib| lib.create_vm(&config, new_disk, &tools(), limits(lib)))
        .await
}

/// Creates a VM from the wizard: validates `config`, then creates or imports its disk
/// and its UEFI variables, emitting `op-progress` for `op_id` as it goes.
///
/// The VM is built in a hidden staging folder; the library lock is held only to stage
/// it and to move it into place, so a long import doesn't block other commands. On any
/// failure the staging folder is removed and nothing appears in the library.
#[tauri::command]
pub async fn create_vm_from(
    app: AppHandle,
    state: State<'_, AppState>,
    op_id: String,
    config: VmConfig,
    disk: DiskSource,
) -> Result<VmEntry> {
    let staged = state
        .run(move |lib| lib.stage_vm(&config, limits(lib)))
        .await?;
    finish_staged(&app, &state, op_id, staged, move |staged, progress| {
        fill_staged(staged, &disk, &tools(), progress)
    })
    .await
}

/// Copies a stopped VM: a full copy of its disks, or (`linked`) qcow2 overlays that read
/// from the original's disks — those must then stay unchanged. The copy gets a new id and
/// MAC address; ISOs are shared. Emits `op-progress` for `op_id`.
#[tauri::command]
pub async fn clone_vm(
    app: AppHandle,
    state: State<'_, AppState>,
    op_id: String,
    vm_id: Uuid,
    name: String,
    linked: bool,
) -> Result<VmEntry> {
    let sup = state.supervisor.clone();
    let (source, staged) = state
        .run(move |lib| {
            stopped(&sup, lib, vm_id, "clone it")?;
            lib.stage_clone(vm_id, &name, limits(lib))
        })
        .await?;
    finish_staged(&app, &state, op_id, staged, move |staged, progress| {
        fill_clone(&source, staged, linked, &tools(), progress)
    })
    .await
}

/// Phases 2 and 3 of creating or cloning: runs `fill` on the staged bundle without the
/// library lock (progress as `op-progress`, 5–95 %), then publishes it. Any failure
/// removes the staging folder.
async fn finish_staged(
    app: &AppHandle,
    state: &State<'_, AppState>,
    op_id: String,
    staged: Bundle,
    fill: impl FnOnce(&mut Bundle, &mut dyn FnMut(f32)) -> Result<()> + Send + 'static,
) -> Result<VmEntry> {
    let emit = {
        let app = app.clone();
        move |percent: f32| {
            let _ = OpProgress {
                op_id: op_id.clone(),
                percent,
            }
            .emit(&app);
        }
    };
    let filling = {
        let mut staged = staged.clone();
        let emit = emit.clone();
        tauri::async_runtime::spawn_blocking(move || {
            // Every whole percent at most (staging was the first 5 %).
            let mut last = -1.0_f32;
            let mut on_progress = |p: f32| {
                let overall = 5.0 + p * 0.9;
                if overall >= last + 1.0 || p >= 100.0 {
                    last = overall;
                    emit(overall);
                }
            };
            fill(&mut staged, &mut on_progress).map(|()| staged)
        })
    };
    let filled = match filling.await {
        Ok(Ok(filled)) => filled,
        Ok(Err(e)) => {
            discard_staged(&staged);
            return Err(e);
        }
        Err(e) => {
            discard_staged(&staged);
            return Err(Error::Busy(format!("The background task failed: {e}")));
        }
    };
    let entry = state
        .run(move |lib| {
            let result = lib.publish_staged(filled.clone());
            if result.is_err() {
                discard_staged(&filled);
            }
            result
        })
        .await?;
    emit(100.0);
    Ok(entry)
}

/// A name for a copy of VM `id` that no VM uses yet ("Alpine copy", "Alpine copy 2", …).
#[tauri::command]
pub async fn suggest_clone_name(state: State<'_, AppState>, id: Uuid) -> Result<String> {
    state
        .run(move |lib| {
            let names: Vec<String> = lib
                .list()?
                .into_iter()
                .filter_map(|e| e.config.map(|c| c.name))
                .collect();
            let source = lib.get(id)?.config.map(|c| c.name).unwrap_or_default();
            Ok(copy_name(&source, &names))
        })
        .await
}

/// Saves edited settings (not the name: see `rename_vm`). Refused while the VM runs.
#[tauri::command]
pub async fn update_vm(state: State<'_, AppState>, config: VmConfig) -> Result<VmEntry> {
    let sup = state.supervisor.clone();
    state
        .run(move |lib| {
            edit_allowed(&sup, lib, &config)?;
            lib.update_vm(&config, limits(lib))
        })
        .await
}

/// While QEMU runs, its settings are the ones it started with: any change is refused
/// with [`Error::Busy`] (saving the config unchanged is fine).
pub(crate) fn edit_allowed(sup: &Supervisor, lib: &Library, config: &VmConfig) -> Result<()> {
    if !sup.state(config.id).is_active() {
        return Ok(());
    }
    let current = lib.get(config.id)?.config;
    match current {
        Some(c) if c == *config => Ok(()),
        Some(c) => Err(Error::Busy(format!(
            "\"{}\" is running. Shut it down to change its settings.",
            c.name
        ))),
        None => Err(Error::Busy("This VM is running.".into())),
    }
}

/// Saves the VM's notes. Allowed while it runs: notes don't change the hardware.
#[tauri::command]
pub async fn set_vm_notes(state: State<'_, AppState>, id: Uuid, notes: String) -> Result<VmEntry> {
    state.run(move |lib| lib.set_notes(id, &notes)).await
}

/// Renames the VM and its bundle folder. Refused while the VM runs.
#[tauri::command]
pub async fn rename_vm(state: State<'_, AppState>, id: Uuid, name: String) -> Result<VmEntry> {
    let sup = state.supervisor.clone();
    let (old, mut entry) = state
        .run(move |lib| {
            rename_allowed(&sup, lib, id, &name)?;
            let old = lib.find(id)?.dir;
            let external = lib.is_external(&old);
            let entry = lib.rename_vm(id, &name)?;
            Ok((external.then_some(old), entry))
        })
        .await?;
    // A VM outside the library: its reference follows the renamed folder.
    if let Some(old) = old {
        let mut prefs = crate::prefs::current();
        for p in prefs.external_vms.iter_mut().filter(|p| **p == old) {
            *p = entry.path.clone();
        }
        crate::prefs::replace(prefs)?;
        state.reopen_library();
        entry.external = true;
    }
    Ok(entry)
}

/// Adds the VM in `path` (a `*.jellybean` folder outside the library) to Jellybean.
/// The folder stays where it is.
#[tauri::command]
pub async fn add_existing_vm(state: State<'_, AppState>, path: PathBuf) -> Result<VmEntry> {
    let bundle = state.run(move |lib| lib.check_external(&path)).await?;
    let mut prefs = crate::prefs::current();
    prefs.external_vms.push(bundle.dir.clone());
    crate::prefs::replace(prefs)?;
    state.reopen_library();
    let id = bundle.config.id;
    state.run(move |lib| lib.get(id)).await
}

/// Forgets the VM outside the library at `path`; its folder stays where it is. A
/// running VM is refused.
#[tauri::command]
pub async fn forget_vm(app: AppHandle, state: State<'_, AppState>, path: PathBuf) -> Result<()> {
    let target = path.clone();
    let id = state
        .run(move |lib| {
            if !lib.is_external(&target) {
                return Err(Error::InvalidConfig(
                    "Only VMs added from outside the library can be removed this way.".into(),
                ));
            }
            Ok(lib
                .list()?
                .into_iter()
                .find(|e| e.path == target)
                .and_then(|e| e.config.map(|c| c.id)))
        })
        .await?;
    if let Some(id) = id {
        if state.supervisor.state(id).is_active() {
            return Err(Error::Busy(
                "This VM is running. Shut it down before removing it.".into(),
            ));
        }
        state.check_not_busy(id)?;
    }
    let mut prefs = crate::prefs::current();
    prefs.external_vms.retain(|p| *p != path);
    crate::prefs::replace(prefs)?;
    state.reopen_library();
    if let Some(id) = id {
        crate::windows::close_vm_windows(&app, id);
    }
    Ok(())
}

/// A running VM keeps its name and folder (QEMU holds files in it); renaming to the same
/// name is fine.
pub(crate) fn rename_allowed(sup: &Supervisor, lib: &Library, id: Uuid, name: &str) -> Result<()> {
    if !sup.state(id).is_active() {
        return Ok(());
    }
    match lib.get(id)?.config {
        Some(c) if c.name == name => Ok(()),
        Some(c) => Err(Error::Busy(format!(
            "\"{}\" is running. Shut it down to rename it.",
            c.name
        ))),
        None => Err(Error::Busy("This VM is running.".into())),
    }
}

/// Moves the VM's bundle to the Trash. Refused while the VM runs.
#[tauri::command]
pub async fn delete_vm(app: AppHandle, state: State<'_, AppState>, id: Uuid) -> Result<()> {
    let sup = state.supervisor.clone();
    state.check_not_busy(id)?;
    state
        .run(move |lib| {
            delete_allowed(&sup, lib, id)?;
            lib.delete_vm(id)
        })
        .await?;
    crate::windows::close_vm_windows(&app, id);
    Ok(())
}

/// The suggested file name for exporting the VM (`<Name>.jellybean.tar.zst`).
#[tauri::command]
pub async fn export_name(state: State<'_, AppState>, id: Uuid) -> Result<String> {
    state.run(move |lib| Ok(archive_name(&lib.find(id)?))).await
}

/// Exports the stopped VM to `dest` as one compressed archive, emitting `op-progress`
/// for `op_id`. The VM can't start or be deleted meanwhile.
#[tauri::command]
pub async fn export_vm(
    app: AppHandle,
    state: State<'_, AppState>,
    op_id: String,
    id: Uuid,
    dest: PathBuf,
) -> Result<()> {
    let _busy = state.mark_busy(id, "being exported")?;
    let bundle = state.run(move |lib| lib.find(id)).await?;
    if state.supervisor.state(id).is_active() {
        return Err(Error::Busy(format!(
            "\"{}\" is running. Shut it down before exporting it.",
            bundle.config.name
        )));
    }
    if !dest.is_absolute() {
        return Err(Error::InvalidConfig("The export needs a full path.".into()));
    }
    tauri::async_runtime::spawn_blocking(move || {
        let img = tools().qemu_img;
        let mut last = -1.0_f64;
        export_archive(&bundle, &dest, img.as_ref(), &mut |percent| {
            if percent >= last + 1.0 || percent >= 100.0 {
                last = percent;
                let _ = OpProgress {
                    op_id: op_id.clone(),
                    percent: percent as f32,
                }
                .emit(&app);
            }
        })
    })
    .await
    .map_err(|e| Error::Busy(format!("The export task failed: {e}")))?
}

/// The result of [`import_vm`].
#[derive(Debug, Clone, Serialize, Type)]
pub struct ImportedVm {
    pub entry: VmEntry,
    /// The library had a VM with the same id: this copy got a new id and MAC address.
    pub renewed: bool,
}

/// Imports a VM exported with [`export_vm`] into the library, emitting `op-progress`
/// for `op_id` while it unpacks.
#[tauri::command]
pub async fn import_vm(
    app: AppHandle,
    state: State<'_, AppState>,
    op_id: String,
    archive: PathBuf,
) -> Result<ImportedVm> {
    let staging = state.run(|lib| lib.stage_import()).await?;
    let unpacked = {
        let staging = staging.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let mut last = -1.0_f64;
            unpack_archive(&archive, &staging, &mut |percent| {
                if percent >= last + 1.0 || percent >= 100.0 {
                    last = percent;
                    let _ = OpProgress {
                        op_id: op_id.clone(),
                        percent: percent as f32,
                    }
                    .emit(&app);
                }
            })
        })
        .await
        .map_err(|e| Error::Busy(format!("The import task failed: {e}")))
        .and_then(|r| r)
    };
    let done = match unpacked {
        Ok(()) => {
            let staging = staging.clone();
            state.run(move |lib| lib.publish_import(&staging)).await
        }
        Err(e) => Err(e),
    };
    match done {
        Ok(imported) => Ok(ImportedVm {
            entry: imported.entry,
            renewed: imported.renewed,
        }),
        Err(e) => {
            discard_import(&staging);
            Err(e)
        }
    }
}

/// QEMU holds the bundle's disks open: a running VM can't go to the Trash.
pub(crate) fn delete_allowed(sup: &Supervisor, lib: &Library, id: Uuid) -> Result<()> {
    if !sup.state(id).is_active() {
        return Ok(());
    }
    let name = lib
        .get(id)?
        .config
        .map(|c| c.name)
        .unwrap_or_else(|| "This VM".into());
    Err(Error::Busy(format!(
        "\"{name}\" is running. Shut it down before moving it to the Trash."
    )))
}

/// `qemu-img` and the edk2 firmware of the QEMU install.
/// Imports a disk image (raw, qcow2, vmdk, vdi, …) into the VM's bundle as a new
/// qcow2 disk, emitting `op-progress` events for `op_id` while it converts.
///
/// The library lock is held only to reserve the file and to attach the drive, so
/// other commands keep working during a long conversion.
#[tauri::command]
pub async fn import_disk(
    app: AppHandle,
    state: State<'_, AppState>,
    op_id: String,
    vm_id: Uuid,
    source: PathBuf,
    interface: DriveInterface,
) -> Result<VmEntry> {
    let (dir, drive) = state
        .run(move |lib| {
            let bundle = lib.find(vm_id)?;
            let drive = bundle.reserve_disk(interface)?;
            Ok((bundle.dir, drive))
        })
        .await?;
    let dst = drive.resolve(&dir).expect("new disks have a path");

    let convert = {
        let dst = dst.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let Some(img) = tools().qemu_img else {
                let mut part = dst.into_os_string();
                part.push(".part");
                let _ = std::fs::remove_file(part);
                return Err(Error::NotFound(
                    "qemu-img was not found: install QEMU to import disks.".into(),
                ));
            };
            let mut last = -1.0_f32;
            img.convert_to_qcow2(&source, &dst, |percent| {
                // Every whole percent at most, plus the final 100.
                if percent >= last + 1.0 || percent >= 100.0 {
                    last = percent;
                    let _ = OpProgress {
                        op_id: op_id.clone(),
                        percent,
                    }
                    .emit(&app);
                }
            })
        })
    };
    convert
        .await
        .map_err(|e| Error::Busy(format!("The import task failed: {e}")))??;

    state
        .run(move |lib| {
            let mut bundle = lib.find(vm_id)?;
            if let Err(e) = bundle.attach_drive(drive) {
                let _ = std::fs::remove_file(&dst);
                return Err(e);
            }
            lib.get(vm_id)
        })
        .await
}

/// Refuses a disk change while QEMU runs the VM (it holds the images open).
fn stopped(sup: &Supervisor, lib: &Library, id: Uuid, what: &str) -> Result<()> {
    if !sup.state(id).is_active() {
        return Ok(());
    }
    let name = lib
        .get(id)?
        .config
        .map(|c| c.name)
        .unwrap_or_else(|| "This VM".into());
    Err(Error::Busy(format!(
        "\"{name}\" is running. Shut it down to {what}."
    )))
}

/// Adds a new empty disk of `size_gib` to a stopped VM.
#[tauri::command]
pub async fn add_disk(
    state: State<'_, AppState>,
    vm_id: Uuid,
    interface: DriveInterface,
    size_gib: u32,
) -> Result<VmEntry> {
    let sup = state.supervisor.clone();
    state
        .run(move |lib| {
            stopped(&sup, lib, vm_id, "add a disk")?;
            lib.add_disk(vm_id, interface, size_gib, tools().qemu_img.as_ref())
        })
        .await
}

/// Removes a drive from a stopped VM. A disk image inside the VM's folder goes to the
/// Trash; ISOs and other files elsewhere are left alone.
#[tauri::command]
pub async fn remove_drive(
    state: State<'_, AppState>,
    vm_id: Uuid,
    drive_id: String,
) -> Result<VmEntry> {
    let sup = state.supervisor.clone();
    state
        .run(move |lib| {
            stopped(&sup, lib, vm_id, "remove a drive")?;
            lib.remove_drive(vm_id, &drive_id, move_to_trash)
        })
        .await
}

/// Puts the disc image at `path` in CD drive `drive_id`. While the VM runs the disc
/// is swapped in QEMU at once (QMP); either way it is saved to the VM's settings, so
/// the drive keeps it on the next start.
#[tauri::command]
pub async fn insert_media(
    state: State<'_, AppState>,
    vm_id: Uuid,
    drive_id: String,
    path: String,
) -> Result<VmEntry> {
    let image = PathBuf::from(path);
    change_media(&state, vm_id, drive_id, Some(image)).await
}

/// Empties CD drive `drive_id`, ejecting the disc from a running guest.
#[tauri::command]
pub async fn eject_media(
    state: State<'_, AppState>,
    vm_id: Uuid,
    drive_id: String,
) -> Result<VmEntry> {
    change_media(&state, vm_id, drive_id, None).await
}

async fn change_media(
    state: &AppState,
    vm_id: Uuid,
    drive_id: String,
    image: Option<PathBuf>,
) -> Result<VmEntry> {
    if image.as_deref().is_some_and(|p| !p.is_absolute()) {
        return Err(Error::InvalidConfig(
            "The disc image needs a full path.".into(),
        ));
    }
    let id = drive_id.clone();
    state
        .run(move |lib| removable_drive(&lib.find(vm_id)?, &id).map(drop))
        .await?;
    let sup = &state.supervisor;
    if sup.state(vm_id).is_active() {
        match &image {
            Some(p) => sup.insert_media(vm_id, &drive_id, p).await?,
            None => sup.eject_media(vm_id, &drive_id).await?,
        }
    }
    state
        .run(move |lib| lib.set_media(vm_id, &drive_id, image.as_deref()))
        .await
}

/// Grows a disk of a stopped VM to `size_gib` (disks never shrink).
#[tauri::command]
pub async fn resize_disk(
    state: State<'_, AppState>,
    vm_id: Uuid,
    drive_id: String,
    size_gib: u32,
) -> Result<VmEntry> {
    let sup = state.supervisor.clone();
    state
        .run(move |lib| {
            stopped(&sup, lib, vm_id, "resize its disk")?;
            lib.resize_disk(vm_id, &drive_id, size_gib, tools().qemu_img.as_ref())?;
            lib.get(vm_id)
        })
        .await
}

/// Format and size of each of the VM's drive images.
#[tauri::command]
pub async fn vm_drives(state: State<'_, AppState>, id: Uuid) -> Result<Vec<DriveStatus>> {
    state
        .run(move |lib| lib.drive_status(id, tools().qemu_img.as_ref()))
        .await
}

/// Shows the VM's bundle in Finder (Explorer, or the file manager on Linux).
#[tauri::command]
pub async fn show_vm_in_finder(state: State<'_, AppState>, id: Uuid) -> Result<()> {
    let path = state.run(move |lib| Ok(lib.get(id)?.path)).await?;
    tauri::async_runtime::spawn_blocking(move || reveal(&path))
        .await
        .map_err(|e| Error::Busy(format!("Could not open the file manager: {e}")))?
}

/// Opens the VM's newest QEMU log in the default text viewer.
#[tauri::command]
pub async fn open_vm_log(state: State<'_, AppState>, id: Uuid) -> Result<()> {
    let dir = state.run(move |lib| Ok(lib.get(id)?.path)).await?;
    let log = jellybean_core::runner::logs::newest_log(&dir.join("logs"))
        .ok_or_else(|| Error::NotFound("This VM has no QEMU log yet.".into()))?;
    open_file(&log)
}

/// How much of a log the Logs tab shows (its end).
const LOG_VIEW_BYTES: u64 = 2 * 1024 * 1024;

/// The VM's QEMU logs, newest first.
#[tauri::command]
pub async fn vm_logs(
    state: State<'_, AppState>,
    id: Uuid,
) -> Result<Vec<jellybean_core::runner::logs::LogFile>> {
    let dir = state.run(move |lib| Ok(lib.get(id)?.path)).await?;
    Ok(jellybean_core::runner::logs::list_logs(&dir.join("logs")))
}

/// The VM's log `name` (its last 2 MiB).
#[tauri::command]
pub async fn read_vm_log(
    state: State<'_, AppState>,
    id: Uuid,
    name: String,
) -> Result<jellybean_core::runner::logs::LogText> {
    let dir = state.run(move |lib| Ok(lib.get(id)?.path)).await?;
    jellybean_core::runner::logs::read_log(&dir.join("logs"), &name, LOG_VIEW_BYTES)
}

/// Host info, the VM's vm.toml and the end of its newest log as text, to paste into a
/// bug report.
#[tauri::command]
pub async fn vm_diagnostics(state: State<'_, AppState>, id: Uuid) -> Result<String> {
    let dir = state.run(move |lib| Ok(lib.get(id)?.path)).await?;
    tauri::async_runtime::spawn_blocking(move || {
        let host = crate::commands::detect_host();
        jellybean_core::diagnostics::report(
            env!("CARGO_PKG_VERSION"),
            &host.os_description,
            &host,
            &dir,
        )
    })
    .await
    .map_err(|e| Error::Busy(format!("Could not collect diagnostics: {e}")))
}

/// Opens `path` with its default app (argument vector, no shell).
fn open_file(path: &std::path::Path) -> Result<()> {
    use std::process::Command;
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("open");
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("explorer");
        c.arg("/open,");
        c
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut cmd = Command::new("xdg-open");
    cmd.arg(path).spawn()?;
    Ok(())
}

/// Opens the system file manager with `path` selected (argument vector, no shell). On
/// Linux through the freedesktop `FileManager1.ShowItems` D-Bus call (Files, Dolphin,
/// Nemo… select the item), else `xdg-open` on its parent folder.
fn reveal(path: &std::path::Path) -> Result<()> {
    use std::process::Command;
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg("-R").arg(path).spawn()?;
    }
    #[cfg(target_os = "windows")]
    {
        let mut arg = std::ffi::OsString::from("/select,");
        arg.push(path);
        Command::new("explorer").arg(arg).spawn()?;
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let shown = Command::new("gdbus")
            .args(show_items_args(path))
            .output()
            .is_ok_and(|o| o.status.success());
        if !shown {
            Command::new("xdg-open")
                .arg(path.parent().unwrap_or(path))
                .spawn()?;
        }
    }
    Ok(())
}

/// `gdbus` arguments for `org.freedesktop.FileManager1.ShowItems([uri], "")`.
#[cfg_attr(any(target_os = "macos", target_os = "windows"), allow(dead_code))]
fn show_items_args(path: &std::path::Path) -> Vec<String> {
    let uri = file_uri(path).replace('\\', "\\\\").replace('\'', "\\'");
    [
        "call",
        "--session",
        "--timeout",
        "5",
        "--dest",
        "org.freedesktop.FileManager1",
        "--object-path",
        "/org/freedesktop/FileManager1",
        "--method",
        "org.freedesktop.FileManager1.ShowItems",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain([format!("['{uri}']"), "''".to_owned()])
    .collect()
}

/// A `file://` URI for an absolute path: every byte outside RFC 3986's unreserved set and
/// `/` percent-encoded.
#[cfg_attr(any(target_os = "macos", target_os = "windows"), allow(dead_code))]
fn file_uri(path: &std::path::Path) -> String {
    use std::fmt::Write;
    let mut out = String::from("file://");
    for b in path.as_os_str().as_encoded_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                out.push(*b as char)
            }
            _ => {
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

pub(crate) fn tools() -> Tools {
    let bins = QemuBinaries::find(&search_paths());
    let dirs: Vec<_> = Arch::ALL
        .iter()
        .filter_map(|&a| bins.system(a))
        .chain(bins.img.as_deref())
        .flat_map(share_dirs_for)
        .collect();
    Tools {
        qemu_img: bins.img.map(QemuImg::new),
        firmware: locate_firmware(&dirs),
    }
}

pub(crate) fn limits(lib: &Library) -> HostLimits {
    limits_for(lib.root())
}

/// Cores and memory of this Mac; `root` is where free disk space is measured.
pub(crate) fn limits_for(root: &std::path::Path) -> HostLimits {
    let r = host_resources(root);
    HostLimits {
        cpus: r.cpu_count,
        memory_mib: r.memory_mib,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris_are_percent_encoded() {
        let p = std::path::Path::new("/home/a b/Ünï's VM.jellybean");
        assert_eq!(
            file_uri(p),
            "file:///home/a%20b/%C3%9Cn%C3%AF%27s%20VM.jellybean"
        );
        let args = show_items_args(p);
        assert_eq!(args[0], "call");
        assert_eq!(args[args.len() - 2], format!("['{}']", file_uri(p)));
        assert_eq!(args.last().unwrap(), "''");
    }

    #[test]
    fn preset_command_suggests_disk_size() {
        let p = vm_preset(Arch::X86_64, OsKind::Windows);
        assert_eq!(p.config.os, OsKind::Windows);
        assert_eq!(p.disk_gib, 64);
    }

    #[test]
    fn settings_are_locked_while_the_vm_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = Library::open(tmp.path()).unwrap();
        let (bundle, spec) =
            crate::runner::tests::fake_launch(lib.root(), "while :; do sleep 0.05; done");
        let mut changed = bundle.config.clone();
        changed.system.memory_mib += 512;
        let sup = Supervisor::new();
        // Stopped: anything goes.
        edit_allowed(&sup, &lib, &changed).unwrap();
        rename_allowed(&sup, &lib, bundle.config.id, "Other").unwrap();
        delete_allowed(&sup, &lib, bundle.config.id).unwrap();
        stopped(&sup, &lib, bundle.config.id, "add a disk").unwrap();
        tauri::async_runtime::block_on(async {
            sup.start(&bundle, &spec).unwrap();
            assert!(matches!(
                edit_allowed(&sup, &lib, &changed),
                Err(Error::Busy(_))
            ));
            edit_allowed(&sup, &lib, &bundle.config).unwrap();
            assert!(matches!(
                rename_allowed(&sup, &lib, bundle.config.id, "Other"),
                Err(Error::Busy(_))
            ));
            rename_allowed(&sup, &lib, bundle.config.id, &bundle.config.name).unwrap();
            assert!(matches!(
                delete_allowed(&sup, &lib, bundle.config.id),
                Err(Error::Busy(_))
            ));
            match stopped(&sup, &lib, bundle.config.id, "add a disk") {
                Err(Error::Busy(m)) => assert!(m.ends_with("Shut it down to add a disk."), "{m}"),
                other => panic!("{other:?}"),
            }
            sup.kill(bundle.config.id).await.ok();
        });
        assert!(!sup.state(bundle.config.id).is_active());
        edit_allowed(&sup, &lib, &changed).unwrap();
    }

    #[test]
    fn host_limits_are_positive() {
        let tmp = tempfile::tempdir().unwrap();
        let l = limits(&Library::open(tmp.path()).unwrap());
        assert!(l.cpus >= 1 && l.memory_mib > 0);
    }
}
