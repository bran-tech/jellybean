//! Preferences → Network: Jellybean's socket_vmnet daemons. The only place the app asks for
//! administrator rights, through the standard macOS dialog. See
//! `docs/decisions/vmnet-service.md`.

use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use jellybean_core::host::vmnet_service::{
    self, apply_script, is_cancelled, osascript_args, prompt, VmnetDesired, VmnetServiceStatus,
};
use jellybean_core::{Error, Result};
use serde::Serialize;
use specta::Type;

const OSASCRIPT: &str = "/usr/bin/osascript";
/// How long the daemons get to open their sockets after launchd starts them.
const START_WAIT: Duration = Duration::from_secs(8);

/// One change at a time: two password dialogs would race on the same files.
static BUSY: Mutex<()> = Mutex::new(());

/// The result of a change that needed the administrator dialog.
#[derive(Debug, Clone, Serialize, Type)]
pub struct VmnetApplyResult {
    /// The user clicked Cancel in the password dialog; nothing changed.
    pub cancelled: bool,
    pub status: VmnetServiceStatus,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?
}

/// The daemons, socket_vmnet and the interfaces that can be bridged.
#[tauri::command]
pub async fn vmnet_status() -> Result<VmnetServiceStatus> {
    blocking(|| Ok(vmnet_service::status())).await
}

/// The vmnet sockets that answer to a connection now (Jellybean's first, then Homebrew's). Cheap:
/// the UI asks before starting a VM with a Shared or Bridged card.
#[tauri::command]
pub async fn vmnet_sockets() -> Result<jellybean_core::host::VmnetInfo> {
    blocking(|| Ok(jellybean_core::host::vmnet::detect())).await
}

/// Makes the installed networks match `desired`, after one administrator password dialog.
/// socket_vmnet is copied fresh from Homebrew each time, so an upgrade there is picked up.
#[tauri::command]
pub async fn vmnet_apply(desired: VmnetDesired) -> Result<VmnetApplyResult> {
    macos_only()?;
    blocking(move || apply_using(Path::new(OSASCRIPT), &desired, START_WAIT)).await
}

/// Shared and Bridged networks (socket_vmnet) exist on macOS only.
fn macos_only() -> Result<()> {
    if cfg!(target_os = "macos") {
        Ok(())
    } else {
        Err(Error::InvalidConfig(
            "Shared and Bridged networks are not available on Linux yet.".into(),
        ))
    }
}

/// Removes every network, the daemons and the root copy of socket_vmnet.
#[tauri::command]
pub async fn vmnet_uninstall() -> Result<VmnetApplyResult> {
    macos_only()?;
    blocking(|| apply_using(Path::new(OSASCRIPT), &VmnetDesired::default(), START_WAIT)).await
}

/// `brew install socket_vmnet` (no root needed). Takes a while on a slow connection.
#[tauri::command]
pub async fn vmnet_install_binary() -> Result<VmnetServiceStatus> {
    macos_only()?;
    blocking(|| {
        let brew = vmnet_service::status().brew.ok_or_else(|| {
            Error::NotFound(
                "Homebrew was not found. Install it from https://brew.sh, then try again.".into(),
            )
        })?;
        let out = Command::new(&brew)
            .args(["install", "socket_vmnet"])
            .env("HOMEBREW_NO_AUTO_UPDATE", "1")
            .env("HOMEBREW_NO_ENV_HINTS", "1")
            .output()?;
        if !out.status.success() {
            return Err(Error::Qemu(format!(
                "`brew install socket_vmnet` failed: {}",
                tail(&String::from_utf8_lossy(&out.stderr), 8)
            )));
        }
        Ok(vmnet_service::status())
    })
    .await
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.trim().lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// [`vmnet_apply`] with the dialog program and the start wait given (for tests).
pub fn apply_using(
    osascript: &Path,
    desired: &VmnetDesired,
    wait: Duration,
) -> Result<VmnetApplyResult> {
    let _guard = BUSY
        .try_lock()
        .map_err(|_| Error::Busy("Networks are being changed already.".into()))?;
    let wanted = desired.networks()?;
    let before = vmnet_service::status();
    if !before.supported {
        return Err(Error::InvalidConfig(
            "vmnet networking is only available on macOS.".into(),
        ));
    }
    let source = before.homebrew_binary.as_deref();
    if !wanted.is_empty() && source.is_none() && before.installed_version.is_none() {
        return Err(Error::NotFound(
            "socket_vmnet is not installed. Click \"Install socket_vmnet\" first.".into(),
        ));
    }
    let script = apply_script(desired, source)?;
    let out = Command::new(osascript)
        .args(osascript_args(&script, &prompt(desired)))
        .output()?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        if is_cancelled(&stderr) {
            return Ok(VmnetApplyResult {
                cancelled: true,
                status: before,
            });
        }
        return Err(Error::Qemu(format!(
            "Setting up the networks failed: {}",
            tail(&stderr, 6)
        )));
    }
    // launchd has started the daemons; give them a moment to open their sockets.
    let deadline = Instant::now() + wait;
    loop {
        let status = vmnet_service::status();
        let all_up = wanted.iter().all(|n| {
            status
                .daemons
                .iter()
                .any(|d| d.label == n.label() && d.running)
        });
        if all_up || Instant::now() >= deadline {
            return Ok(VmnetApplyResult {
                cancelled: false,
                status,
            });
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// `apply_using` refuses to run twice at once, so these tests take turns.
    static SERIAL: Mutex<()> = Mutex::new(());

    /// A stand-in for osascript: records its arguments, then runs `body`.
    fn fake(dir: &Path, body: &str) -> std::path::PathBuf {
        let path = dir.join("osascript");
        let log = dir.join("args");
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n--\\n' \"$a\"; done > '{}'\n{body}\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn cancel_is_not_an_error() {
        let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let bin = fake(
            dir.path(),
            "echo '0:1: execution error: User canceled. (-128)' >&2; exit 1",
        );
        let res = apply_using(&bin, &VmnetDesired::default(), Duration::ZERO).unwrap();
        assert!(res.cancelled);
        // The script went in as an argument, the prompt after it.
        let args = std::fs::read_to_string(dir.path().join("args")).unwrap();
        assert!(args.contains("set -eu"), "{args}");
        assert!(args.contains("Jellybean wants to remove its virtual networks."));
    }

    #[test]
    fn failures_are_reported() {
        let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let bin = fake(dir.path(), "echo 'launchd did not start x' >&2; exit 1");
        let err = apply_using(&bin, &VmnetDesired::default(), Duration::ZERO)
            .unwrap_err()
            .to_string();
        assert!(err.contains("launchd did not start x"), "{err}");
    }

    #[test]
    fn bad_interfaces_never_reach_the_dialog() {
        let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let bin = fake(dir.path(), "exit 0");
        let desired = VmnetDesired {
            shared: vec![],
            bridged: vec!["en0;id".into()],
        };
        assert!(apply_using(&bin, &desired, Duration::ZERO).is_err());
        assert!(!dir.path().join("args").exists());
    }
}
