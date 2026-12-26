//! Starts QEMU processes and keeps track of them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use jellybean_qmp::{Qmp, CONNECT_TIMEOUT};
use serde::Serialize;
use specta::Type;
use tokio::sync::broadcast;
use uuid::Uuid;

use super::media::{parse_query_block, MediaState, RemovableDevice};
use super::{lock, logs, ports, ConsoleAccess, ConsolePorts, VmState};
use crate::host::{vmnet, Accel, FirmwareInfo, HostInfo, VmnetInfo};
use crate::library::Bundle;
use crate::qemu::{
    build_args, image_format, pick_accel_with_note, AccelChoice, LaunchContext, QMP_SOCKET,
};
use crate::{Arch, Error, Result};

/// What starting a VM needs to know about the host.
#[derive(Debug, Clone)]
pub struct LaunchSpec {
    /// The `qemu-system-*` binary for the guest's architecture.
    pub binary: PathBuf,
    pub host_arch: Option<Arch>,
    /// Accelerators that binary offers on this host.
    pub accelerators: Vec<Accel>,
    pub firmware: FirmwareInfo,
    /// User "advanced" arguments, shell syntax.
    pub extra_args: String,
    /// socket_vmnet's sockets, looked up when the spec is made.
    pub vmnet: VmnetInfo,
    /// The `swtpm` binary, for VMs with a TPM.
    pub swtpm: Option<PathBuf>,
    /// QEMU logs to keep in the bundle, this start's included.
    pub keep_logs: usize,
    /// Why the host's hypervisor can't be used, if that is known (e.g. KVM permissions):
    /// the reason shown for emulating a guest of the host's architecture.
    pub hypervisor_note: Option<String>,
}

impl LaunchSpec {
    /// The spec for a guest of `arch` from detected host facts.
    pub fn from_host(host: &HostInfo, arch: Arch) -> Result<LaunchSpec> {
        let guest = host.guests.iter().find(|g| g.arch == arch);
        let binary = guest.and_then(|g| g.binary.clone()).ok_or_else(|| {
            Error::NotFound(format!(
                "{} was not found. Install QEMU to run this VM.",
                arch.qemu_system_binary()
            ))
        })?;
        Ok(LaunchSpec {
            binary,
            host_arch: host.host_arch,
            accelerators: guest.map(|g| g.accelerators.clone()).unwrap_or_default(),
            firmware: host.firmware.clone(),
            extra_args: String::new(),
            // Looked up again: the daemon may have been set up since the host was detected.
            vmnet: vmnet::detect(),
            swtpm: host.swtpm.clone(),
            keep_logs: logs::KEEP_LOGS,
            hypervisor_note: host.hypervisor_note().map(str::to_owned),
        })
    }
}

/// The result of [`Supervisor::start`].
#[derive(Debug, Clone)]
pub struct Started {
    pub pid: u32,
    pub accel: AccelChoice,
    /// The log file QEMU's stdout and stderr go to.
    pub log: PathBuf,
}

/// A VM's state changed. Sent to every [`Supervisor::subscribe`]r.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct VmStateEvent {
    pub id: Uuid,
    pub state: VmState,
    /// How the VM runs (absent while it is stopped and never ran in this session).
    pub accel: Option<AccelChoice>,
}

/// What is in a VM's CD drives changed (a disc went in or out, a tray moved). Sent to
/// every [`Supervisor::subscribe_media`]r; empty once the VM stops.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct VmMediaEvent {
    pub id: Uuid,
    pub media: Vec<MediaState>,
}

/// How long a graceful shutdown waits for the guest by default.
pub const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(60);

/// How a graceful shutdown ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ShutdownOutcome {
    /// QEMU exited.
    Stopped,
    /// The guest did not power off in time; it still runs.
    TimedOut,
}

/// How long a force stop waits for QMP `quit` before sending SIGKILL.
pub const KILL_GRACE: Duration = Duration::from_secs(5);

/// How long to wait for the process to go after SIGKILL.
const KILL_WAIT: Duration = Duration::from_secs(2);

/// How often a running VM's screen thumbnail is renewed.
pub const THUMB_INTERVAL: Duration = Duration::from_secs(5);
/// The latest screen thumbnail (PNG), relative to the bundle.
pub const THUMB_FILE: &str = "run/thumb.png";
/// Where QEMU writes a new thumbnail before it replaces the old one.
const THUMB_TMP: &str = "run/thumb.new.png";

/// States in which media can be swapped.
const MEDIA_STATES: &[VmState] = &[VmState::Running, VmState::Paused];

/// How many log lines a crash report shows.
pub const CRASH_LOG_LINES: usize = 30;

/// What the supervisor knows about one VM.
#[derive(Debug)]
pub(super) struct Entry {
    pub(super) state: VmState,
    pub(super) pid: Option<u32>,
    accel: Option<AccelChoice>,
    log: Option<PathBuf>,
    /// The app asked QEMU to go away, so an unclean exit is not a crash.
    stop_requested: bool,
    /// The QMP connection, once established.
    qmp: Option<Qmp>,
    /// Counts starts, so tasks of an earlier run leave a new run alone.
    run: u64,
    /// Where the screen is served, when the VM has VNC on.
    console: Option<ConsolePorts>,
    /// This boot's VNC password, once QMP has set it.
    console_password: Option<String>,
    /// The CD drives as QEMU last reported them.
    media: Vec<RemovableDevice>,
    /// When this run's QEMU was started (or adopted).
    started_at: Option<std::time::Instant>,
}

impl Entry {
    fn stopped() -> Entry {
        Entry {
            state: VmState::Stopped,
            pid: None,
            accel: None,
            log: None,
            stop_requested: false,
            qmp: None,
            run: 0,
            console: None,
            console_password: None,
            media: Vec::new(),
            started_at: None,
        }
    }

    fn event(&self, id: Uuid) -> VmStateEvent {
        VmStateEvent {
            id,
            state: self.state.clone(),
            accel: self.accel.clone(),
        }
    }
}

/// Owns the QEMU processes. Cheap to clone; must be used inside a tokio runtime.
#[derive(Debug, Clone)]
pub struct Supervisor {
    vms: Arc<Mutex<HashMap<Uuid, Entry>>>,
    events: broadcast::Sender<VmStateEvent>,
    /// The id of a VM whose `run/thumb.png` was just renewed.
    thumbs: broadcast::Sender<Uuid>,
    media: broadcast::Sender<VmMediaEvent>,
}

impl Default for Supervisor {
    fn default() -> Self {
        Supervisor {
            vms: Arc::default(),
            events: broadcast::channel(64).0,
            thumbs: broadcast::channel(64).0,
            media: broadcast::channel(64).0,
        }
    }
}

impl Supervisor {
    pub fn new() -> Supervisor {
        Supervisor::default()
    }

    /// Every state change, as it happens.
    pub fn subscribe(&self) -> broadcast::Receiver<VmStateEvent> {
        self.events.subscribe()
    }

    /// Every renewed screen thumbnail (the VM's id), as it happens.
    pub fn subscribe_thumbnails(&self) -> broadcast::Receiver<Uuid> {
        self.thumbs.subscribe()
    }

    /// Every change of a VM's CD drives, as it happens.
    pub fn subscribe_media(&self) -> broadcast::Receiver<VmMediaEvent> {
        self.media.subscribe()
    }

    /// What is in the VM's CD drives, while it runs and QMP is up (else empty).
    pub fn media(&self, id: Uuid) -> Vec<MediaState> {
        self.lock()
            .get(&id)
            .filter(|e| e.state.is_active())
            .map(|e| e.media.iter().map(|d| d.media.clone()).collect())
            .unwrap_or_default()
    }

    /// Starts QEMU for `bundle`. QEMU runs in the bundle folder with stdout and stderr
    /// going to a new `logs/qemu-<timestamp>.log` (the newest five are kept). It gets
    /// its own process group, so it survives the app being interrupted.
    ///
    /// The VM becomes Starting. A watcher task moves it to Stopped (exit code 0, or an
    /// exit the app asked for) or Crashed when QEMU exits.
    pub fn start(&self, bundle: &Bundle, spec: &LaunchSpec) -> Result<Started> {
        let vm = &bundle.config;
        let mut vms = self.lock();
        if vms.get(&vm.id).is_some_and(|e| e.state.is_active()) {
            return Err(Error::Busy(format!("\"{}\" is already running.", vm.name)));
        }
        let accel = pick_accel_with_note(
            vm.arch,
            spec.host_arch,
            &spec.accelerators,
            vm.system.accel_pref,
            spec.hypervisor_note.as_deref(),
        )?;
        ports::check_forwards(&vm.networks)?;
        let swtpm = match (vm.system.tpm, &spec.swtpm) {
            (false, _) => None,
            (true, Some(bin)) => Some(bin.as_path()),
            (true, None) => {
                return Err(Error::NotFound(
                    "This VM has a TPM, but swtpm was not found. Install it with \
                     `brew install swtpm`, or turn the TPM off in the VM's settings."
                        .into(),
                ))
            }
        };
        let vmnet_sockets = vmnet::sockets_for(&vm.networks, &spec.vmnet)?;
        let console = if vm.display.vnc {
            let mut taken: Vec<u16> = vms
                .iter()
                .filter(|(other, e)| **other != vm.id && e.state.is_active())
                .filter_map(|(_, e)| e.console)
                .flat_map(|c| [c.vnc, c.websocket])
                .collect();
            // The screen must not take a port the guest's forwards want.
            taken.extend(ports::forwarded_ports(&vm.networks));
            Some(ports::allocate(&taken)?)
        } else {
            None
        };
        let mut args = build_args(
            vm,
            &LaunchContext {
                bundle_dir: &bundle.dir,
                accel: accel.clone(),
                firmware: &spec.firmware,
                extra_args: &spec.extra_args,
                console,
                vmnet_sockets: &vmnet_sockets,
            },
        )?;
        std::fs::create_dir_all(bundle.dir.join("run"))?;
        lock::acquire(&bundle.dir, &vm.name)?;
        ports::clear(&bundle.dir);
        if let Some(p) = &console {
            ports::save(&bundle.dir, p)?;
        }
        // A snapshot restored while the VM was stopped: start paused, and once QMP is up
        // load its memory state into the disk it lives in, then run. This start only.
        let resume = crate::snapshot::take_pending_loadvm(&bundle.dir).and_then(|tag| {
            let vmstate = crate::snapshot::eligibility(vm).vmstate?;
            Some((tag, vmstate))
        });
        if resume.is_some() {
            args.push("-S".to_owned());
        }
        let (log, file) = logs::new_log(
            &bundle.dir.join("logs"),
            SystemTime::now(),
            &log_header(&spec.binary, &args, &bundle.dir, &accel),
            spec.keep_logs,
        )?;
        if let Some(bin) = swtpm {
            super::tpm::start(&bundle.dir, bin)?;
        }
        let mut cmd = tokio::process::Command::new(&spec.binary);
        cmd.args(&args)
            .current_dir(&bundle.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::from(file.try_clone()?))
            .stderr(Stdio::from(file));
        #[cfg(unix)]
        cmd.process_group(0);
        let child = cmd.spawn().map_err(|e| {
            super::tpm::stop_stale(&bundle.dir);
            Error::Qemu(format!("Could not start {}: {e}", spec.binary.display()))
        })?;
        let pid = child.id().unwrap_or_default();
        let entry = vms.entry(vm.id).or_insert_with(Entry::stopped);
        entry.state.transition(VmState::Starting)?;
        entry.pid = Some(pid);
        entry.accel = Some(accel.clone());
        entry.log = Some(log.clone());
        entry.stop_requested = false;
        entry.qmp = None;
        entry.console = console;
        entry.console_password = None;
        entry.media.clear();
        entry.started_at = Some(std::time::Instant::now());
        entry.run += 1;
        let run = entry.run;
        let _ = self.events.send(entry.event(vm.id));
        drop(vms);
        tokio::spawn(self.clone().watch(vm.id, run, child));
        tokio::spawn(
            self.clone()
                .monitor(vm.id, run, bundle.dir.join(QMP_SOCKET), false, resume),
        );
        Ok(Started { pid, accel, log })
    }

    /// Re-attaches to a QEMU left running by an earlier session of the app (its pid
    /// file names a live QEMU). Returns false when there is nothing to adopt.
    ///
    /// Such a VM starts as Starting and becomes Running or Paused once QMP answers.
    /// The app is not its parent, so the end of the QMP connection is taken as its exit.
    pub fn adopt(&self, bundle: &Bundle, accel: Option<AccelChoice>) -> bool {
        let id = bundle.config.id;
        let Some(pid) = lock::live_qemu_pid(&bundle.dir) else {
            return false;
        };
        let mut vms = self.lock();
        let entry = vms.entry(id).or_insert_with(Entry::stopped);
        if entry.state.is_active() || entry.state.transition(VmState::Starting).is_err() {
            return false;
        }
        entry.pid = Some(pid);
        entry.accel = accel;
        entry.log = newest_log(&bundle.dir.join("logs"));
        entry.stop_requested = false;
        entry.qmp = None;
        entry.console = ports::load(&bundle.dir);
        entry.console_password = None;
        entry.media.clear();
        entry.started_at = Some(std::time::Instant::now());
        entry.run += 1;
        let run = entry.run;
        let _ = self.events.send(entry.event(id));
        drop(vms);
        tokio::spawn(
            self.clone()
                .monitor(id, run, bundle.dir.join(QMP_SOCKET), true, None),
        );
        true
    }

    /// Connects QMP, reads the initial run state, then follows QEMU's events:
    /// STOP → Paused, RESUME → Running, SHUTDOWN → Stopping. For an adopted VM the
    /// end of the connection means QEMU exited.
    ///
    /// With `resume` (snapshot tag, memory-state drive), QEMU was started paused: the
    /// snapshot is loaded and the guest started. If loading fails the guest boots from
    /// its (already restored) disks.
    async fn monitor(
        self,
        id: Uuid,
        run: u64,
        socket: PathBuf,
        adopted: bool,
        resume: Option<(String, String)>,
    ) {
        let qmp = match Qmp::connect(&socket, CONNECT_TIMEOUT).await {
            Ok(q) => q,
            Err(_) => {
                // A started VM's exit is seen by its watcher; an adopted one is gone.
                if adopted {
                    self.ended(id, run, VmState::Stopped);
                }
                return;
            }
        };
        let mut events = qmp.events();
        let has_screen = {
            let mut vms = self.lock();
            match vms.get_mut(&id) {
                Some(e) if e.run == run && e.state.is_active() => {
                    e.qmp = Some(qmp.clone());
                    e.console.is_some()
                }
                _ => return,
            }
        };
        if has_screen {
            self.set_console_password(id, run, &qmp).await;
            if let Some(dir) = socket.parent().and_then(Path::parent) {
                tokio::spawn(
                    self.clone()
                        .thumbnails(id, run, dir.to_path_buf(), qmp.clone()),
                );
            }
        }
        if let Some((tag, vmstate)) = resume {
            if let Err(e) = crate::snapshot::ops::load_at_start(&qmp, &tag, &vmstate).await {
                eprintln!("Could not resume snapshot \"{tag}\" of {id}: {e}");
            }
            let _ = qmp.cont().await;
        }
        if let Ok(status) = qmp.query_status().await {
            self.update(id, run, run_state(&status));
        }
        self.refresh_media(id, run, &qmp).await;
        loop {
            match events.recv().await {
                Ok(ev) => match ev.name.as_str() {
                    "STOP" => self.update(id, run, VmState::Paused),
                    "RESUME" => self.update(id, run, VmState::Running),
                    "SHUTDOWN" => self.update(id, run, VmState::Stopping),
                    "DEVICE_TRAY_MOVED" => self.refresh_media(id, run, &qmp).await,
                    _ => {}
                },
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    if let Ok(s) = qmp.query_status().await {
                        self.update(id, run, run_state(&s));
                    }
                    self.refresh_media(id, run, &qmp).await;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
        if adopted {
            // Give the process a moment to finish exiting.
            for _ in 0..50 {
                match self.pid(id) {
                    Some(pid) if lock::is_qemu(pid) => {
                        tokio::time::sleep(Duration::from_millis(100)).await
                    }
                    _ => break,
                }
            }
            self.ended(id, run, VmState::Stopped);
        }
    }

    /// Reads the CD drives from QEMU (`query-block`) and announces them when they changed.
    async fn refresh_media(&self, id: Uuid, run: u64, qmp: &Qmp) {
        let Ok(reply) = qmp.execute("query-block", None).await else {
            return;
        };
        let devices = parse_query_block(&reply);
        let mut vms = self.lock();
        let Some(e) = vms
            .get_mut(&id)
            .filter(|e| e.run == run && e.state.is_active())
        else {
            return;
        };
        if e.media != devices {
            e.media = devices;
            let _ = self.media.send(VmMediaEvent {
                id,
                media: e.media.iter().map(|d| d.media.clone()).collect(),
            });
        }
    }

    /// Applies a state change for run `run`, ignoring stale runs and illegal moves.
    fn update(&self, id: Uuid, run: u64, state: VmState) {
        let mut vms = self.lock();
        let Some(entry) = vms.get_mut(&id) else {
            return;
        };
        if entry.run != run || entry.state == state {
            return;
        }
        // Once the app asked QEMU to stop, a pause or resume on the way out is noise.
        if entry.state == VmState::Stopping && entry.stop_requested {
            return;
        }
        if entry.state.transition(state).is_ok() {
            let _ = self.events.send(entry.event(id));
        }
    }

    /// Records the end of run `run`.
    fn ended(&self, id: Uuid, run: u64, state: VmState) {
        let mut vms = self.lock();
        let Some(entry) = vms.get_mut(&id) else {
            return;
        };
        if entry.run != run || !entry.state.is_active() {
            return;
        }
        entry.pid = None;
        entry.qmp = None;
        entry.console = None;
        entry.console_password = None;
        entry.stop_requested = false;
        if !entry.media.is_empty() {
            entry.media.clear();
            let _ = self.media.send(VmMediaEvent { id, media: vec![] });
        }
        if entry.state.transition(state).is_ok() {
            let _ = self.events.send(entry.event(id));
        }
    }

    /// While run `run` of the VM is active: every [`THUMB_INTERVAL`] (the first after a
    /// second) a running VM's screen is saved to `run/thumb.png` and announced. Paused VMs
    /// keep their last picture; the file stays after the VM stops.
    async fn thumbnails(self, id: Uuid, run: u64, dir: PathBuf, qmp: Qmp) {
        let fresh = dir.join(THUMB_TMP);
        let thumb = dir.join(THUMB_FILE);
        let mut wait = Duration::from_secs(1);
        loop {
            tokio::time::sleep(wait).await;
            wait = THUMB_INTERVAL;
            let state = {
                let vms = self.lock();
                match vms.get(&id) {
                    Some(e) if e.run == run && e.state.is_active() => e.state.clone(),
                    _ => return,
                }
            };
            if qmp.is_closed() {
                return;
            }
            if state != VmState::Running {
                continue;
            }
            if qmp.screendump_png(&fresh).await.is_ok() && std::fs::rename(&fresh, &thumb).is_ok() {
                let _ = self.thumbs.send(id);
            }
        }
    }

    /// Locks the screen with a fresh password for this boot (or this adoption) and
    /// remembers it for the console window. Without it the screen stays locked.
    async fn set_console_password(&self, id: Uuid, run: u64, qmp: &Qmp) {
        let password = ports::new_password();
        if qmp.set_vnc_password(&password).await.is_err() {
            return;
        }
        if let Some(e) = self.lock().get_mut(&id).filter(|e| e.run == run) {
            e.console_password = Some(password);
        }
    }

    /// The WebSocket port and password of the VM's screen, once QMP has set the
    /// password. Only the console window should get this.
    pub fn console_access(&self, id: Uuid) -> Option<ConsoleAccess> {
        let vms = self.lock();
        let e = vms.get(&id).filter(|e| e.state.is_active())?;
        Some(ConsoleAccess {
            websocket: e.console?.websocket,
            password: e.console_password.clone()?,
        })
    }

    /// Where the VM's screen is served, while it runs with VNC on.
    pub fn console(&self, id: Uuid) -> Option<ConsolePorts> {
        self.lock()
            .get(&id)
            .filter(|e| e.state.is_active())
            .and_then(|e| e.console)
    }

    /// How long the VM's QEMU has been running (or since it was adopted).
    pub fn uptime(&self, id: Uuid) -> Option<Duration> {
        self.lock()
            .get(&id)
            .filter(|e| e.state.is_active())
            .and_then(|e| e.started_at)
            .map(|t| t.elapsed())
    }

    /// The VM's QMP connection, while it runs and QMP is up.
    pub fn qmp(&self, id: Uuid) -> Option<Qmp> {
        self.lock().get(&id).and_then(|e| e.qmp.clone())
    }

    /// Waits for QEMU to exit and records how it ended.
    async fn watch(self, id: Uuid, run: u64, mut child: tokio::process::Child) {
        let code = match child.wait().await {
            Ok(status) => status.code(),
            Err(_) => None,
        };
        let next = {
            let vms = self.lock();
            let Some(entry) = vms.get(&id) else { return };
            if code == Some(0) || entry.stop_requested {
                VmState::Stopped
            } else {
                VmState::Crashed {
                    code,
                    last_log_lines: entry
                        .log
                        .as_deref()
                        .map(|l| logs::tail_lines(l, CRASH_LOG_LINES))
                        .unwrap_or_default(),
                }
            }
        };
        self.ended(id, run, next);
    }

    /// Asks the guest to power off (ACPI power button via QMP `system_powerdown`) and
    /// waits up to `timeout` for QEMU to exit. On [`ShutdownOutcome::TimedOut`] the VM
    /// goes back to the state QEMU reports, and the UI offers a force stop.
    pub async fn shutdown(&self, id: Uuid, timeout: Duration) -> Result<ShutdownOutcome> {
        let (run, qmp) =
            {
                let mut vms = self.lock();
                let entry = vms
                    .get_mut(&id)
                    .filter(|e| e.state.is_active())
                    .ok_or_else(|| Error::NotFound("This VM is not running.".into()))?;
                match entry.state {
                    VmState::Running | VmState::Stopping => {}
                    VmState::Paused => return Err(Error::Busy(
                        "This VM is paused. Resume it before shutting it down, or force stop it."
                            .into(),
                    )),
                    _ => {
                        return Err(Error::Busy(
                            "This VM is still starting. Try again in a moment, or force stop it."
                                .into(),
                        ))
                    }
                }
                let qmp = entry.qmp.clone().ok_or_else(|| {
                    Error::Busy("QEMU is not answering yet. Try again, or force stop it.".into())
                })?;
                if entry.state.transition(VmState::Stopping).is_ok() {
                    let _ = self.events.send(entry.event(id));
                }
                (entry.run, qmp)
            };
        if let Err(e) = qmp.system_powerdown().await {
            self.restore(id, run, &qmp).await;
            return Err(e.into());
        }
        if self.ended_within(id, run, timeout).await {
            return Ok(ShutdownOutcome::Stopped);
        }
        self.restore(id, run, &qmp).await;
        Ok(ShutdownOutcome::TimedOut)
    }

    /// Pauses the guest (QMP `stop`). The state becomes Paused when QEMU reports STOP.
    pub async fn pause(&self, id: Uuid) -> Result<()> {
        let qmp = self.qmp_in(id, &[VmState::Running], "pause")?;
        Ok(qmp.stop().await?)
    }

    /// Resumes a paused guest (QMP `cont`). Running follows QEMU's RESUME event.
    pub async fn resume(&self, id: Uuid) -> Result<()> {
        let qmp = self.qmp_in(id, &[VmState::Paused], "resume")?;
        Ok(qmp.cont().await?)
    }

    /// Resets the guest like a hardware reset button (QMP `system_reset`).
    pub async fn reset(&self, id: Uuid) -> Result<()> {
        let qmp = self.qmp_in(id, &[VmState::Running, VmState::Paused], "reset")?;
        Ok(qmp.system_reset().await?)
    }

    /// Saves the VM's screen as a PNG at `path` (an absolute path).
    pub async fn screenshot(&self, id: Uuid, path: &Path) -> Result<()> {
        let qmp = self.qmp_in(
            id,
            &[VmState::Running, VmState::Paused, VmState::Stopping],
            "take a screenshot of",
        )?;
        if self.console(id).is_none() {
            return Err(Error::Busy("This VM runs without a screen.".into()));
        }
        Ok(qmp.screendump_png(path).await?)
    }

    /// Puts the image at `image` in the guest's CD drive `drive_id` (QMP
    /// `blockdev-change-medium`), replacing any disc. The caller checks the drive is a
    /// CD-ROM.
    pub async fn insert_media(&self, id: Uuid, drive_id: &str, image: &Path) -> Result<()> {
        let qmp = self.qmp_in(id, MEDIA_STATES, "change the disc of")?;
        let qdev = media_device(&qmp, drive_id).await?;
        Ok(qmp.change_medium(&qdev, image, image_format(image)).await?)
    }

    /// Takes the disc out of the guest's CD drive `drive_id` (QMP `eject`, forced: a
    /// guest that locked the tray does not stop it).
    pub async fn eject_media(&self, id: Uuid, drive_id: &str) -> Result<()> {
        let qmp = self.qmp_in(id, MEDIA_STATES, "eject the disc of")?;
        let qdev = media_device(&qmp, drive_id).await?;
        Ok(qmp.eject(&qdev, true).await?)
    }

    /// The VM's QMP connection when its state is one of `allowed`.
    pub(crate) fn qmp_in(&self, id: Uuid, allowed: &[VmState], action: &str) -> Result<Qmp> {
        let vms = self.lock();
        let entry = vms
            .get(&id)
            .filter(|e| e.state.is_active())
            .ok_or_else(|| Error::NotFound("This VM is not running.".into()))?;
        if !allowed.contains(&entry.state) {
            return Err(Error::Busy(format!(
                "Can't {action} a VM that is {}.",
                entry.state.name()
            )));
        }
        entry
            .qmp
            .clone()
            .ok_or_else(|| Error::Busy("QEMU is not answering yet. Try again.".into()))
    }

    /// Stops every active VM, all at once: a graceful shutdown each (a paused VM is
    /// resumed first), then a force stop for any that is not stopped after `timeout`
    /// or cannot be shut down gracefully. Used when the app quits.
    pub async fn stop_all(&self, timeout: Duration) {
        let tasks: Vec<_> = self
            .active_ids()
            .into_iter()
            .map(|id| {
                let sup = self.clone();
                tokio::spawn(async move {
                    if sup.state(id) == VmState::Paused {
                        if let Some(qmp) = sup.qmp(id) {
                            let _ = qmp.cont().await;
                            sup.wait_until(id, KILL_WAIT, |s| *s != VmState::Paused)
                                .await;
                        }
                    }
                    if !matches!(
                        sup.shutdown(id, timeout).await,
                        Ok(ShutdownOutcome::Stopped)
                    ) {
                        let _ = sup.kill(id).await;
                    }
                })
            })
            .collect();
        for t in tasks {
            let _ = t.await;
        }
    }

    /// The VMs that have a QEMU process.
    pub fn active_ids(&self) -> Vec<Uuid> {
        self.lock()
            .iter()
            .filter(|(_, e)| e.state.is_active())
            .map(|(id, _)| *id)
            .collect()
    }

    /// Waits up to `limit` for the VM's state to satisfy `ok`.
    async fn wait_until(&self, id: Uuid, limit: Duration, ok: impl Fn(&VmState) -> bool) {
        let deadline = tokio::time::Instant::now() + limit;
        while !ok(&self.state(id)) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Puts a VM that did not stop back into the state QEMU reports.
    async fn restore(&self, id: Uuid, run: u64, qmp: &Qmp) {
        if let Ok(status) = qmp.query_status().await {
            self.update(id, run, run_state(&status));
        }
    }

    /// Force-stops the VM: QMP `quit`, then SIGKILL when QEMU is still there after
    /// [`KILL_GRACE`]. The exit counts as Stopped, not Crashed.
    pub async fn kill(&self, id: Uuid) -> Result<()> {
        self.kill_with_grace(id, KILL_GRACE).await
    }

    async fn kill_with_grace(&self, id: Uuid, grace: Duration) -> Result<()> {
        let (run, qmp) = {
            let mut vms = self.lock();
            let entry = vms
                .get_mut(&id)
                .filter(|e| e.state.is_active())
                .ok_or_else(|| Error::NotFound("This VM is not running.".into()))?;
            entry.stop_requested = true;
            if entry.state.transition(VmState::Stopping).is_ok() {
                let _ = self.events.send(entry.event(id));
            }
            (entry.run, entry.qmp.clone())
        };
        if let Some(qmp) = qmp {
            let _ = tokio::time::timeout(grace, qmp.quit()).await;
        }
        if self.ended_within(id, run, grace).await {
            return Ok(());
        }
        if let Some(pid) = self.pid(id) {
            lock::kill_qemu(pid);
        }
        if self.ended_within(id, run, KILL_WAIT).await {
            return Ok(());
        }
        // Not our child and no QMP to notice the exit: check the process ourselves.
        match self.pid(id) {
            Some(pid) if lock::is_qemu(pid) => Err(Error::Qemu(format!(
                "QEMU (process {pid}) did not stop, even when killed."
            ))),
            _ => {
                self.ended(id, run, VmState::Stopped);
                Ok(())
            }
        }
    }

    /// Waits up to `limit` for run `run` of the VM to end.
    async fn ended_within(&self, id: Uuid, run: u64, limit: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            let over = self
                .lock()
                .get(&id)
                .is_none_or(|e| e.run != run || !e.state.is_active());
            if over {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Records a state reported by QEMU (QMP) or the app. Illegal moves are refused.
    pub fn set_state(&self, id: Uuid, state: VmState) -> Result<()> {
        let mut vms = self.lock();
        let entry = vms
            .get_mut(&id)
            .ok_or_else(|| Error::NotFound(format!("VM {id} is not running.")))?;
        if entry.state == state {
            return Ok(());
        }
        entry.state.transition(state)?;
        let _ = self.events.send(entry.event(id));
        Ok(())
    }

    /// Marks that the app is stopping the VM, so its exit counts as Stopped.
    pub fn mark_stop_requested(&self, id: Uuid) {
        if let Some(e) = self.lock().get_mut(&id) {
            e.stop_requested = true;
        }
    }

    /// The VM's state (Stopped for VMs the supervisor has never seen).
    pub fn state(&self, id: Uuid) -> VmState {
        self.lock()
            .get(&id)
            .map_or(VmState::Stopped, |e| e.state.clone())
    }

    /// The state of every VM the supervisor knows about.
    pub fn states(&self) -> Vec<VmStateEvent> {
        self.lock().iter().map(|(id, e)| e.event(*id)).collect()
    }

    /// The pid of the VM's QEMU while it runs.
    pub fn pid(&self, id: Uuid) -> Option<u32> {
        self.lock().get(&id).and_then(|e| e.pid)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, Entry>> {
        self.vms.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The VM table, for the sibling modules of the runner.
    pub(super) fn lock_vms(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, Entry>> {
        self.lock()
    }
}

/// The id QEMU's media commands take for CD drive `drive_id`: the device's qdev id, or
/// the QOM path of the SCSI device inside a USB CD-ROM.
async fn media_device(qmp: &Qmp, drive_id: &str) -> Result<String> {
    let reply = qmp.execute("query-block", None).await?;
    parse_query_block(&reply)
        .into_iter()
        .find(|d| d.media.drive_id == drive_id)
        .map(|d| d.qdev)
        .ok_or_else(|| {
            Error::NotFound(format!(
                "The running VM has no CD drive \"{drive_id}\". Drives added since it started \
                 appear after a restart."
            ))
        })
}

/// Running or Paused, as QEMU reports it.
fn run_state(status: &jellybean_qmp::Status) -> VmState {
    if status.running {
        VmState::Running
    } else {
        VmState::Paused
    }
}

/// The newest `qemu-*.log` in `logs_dir`.
fn newest_log(logs_dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(logs_dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("qemu-") && n.ends_with(".log"))
        })
        .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
}

fn log_header(binary: &Path, args: &[String], dir: &Path, accel: &AccelChoice) -> String {
    let mut words = vec![binary.to_string_lossy().into_owned()];
    words.extend(args.iter().cloned());
    let line =
        shlex::try_join(words.iter().map(String::as_str)).unwrap_or_else(|_| words.join(" "));
    format!(
        "# Started by Jellybean {}\n# Accelerator: {} ({})\n# Working directory: {}\n# {line}\n\n",
        env!("CARGO_PKG_VERSION"),
        accel.accel.qemu_name(),
        accel.reason,
        dir.display(),
    )
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use super::*;
    use crate::config::preset;
    use crate::host::binaries::tests::fake_exe;
    use crate::OsKind;

    /// A bundle for a BIOS x86 VM (no firmware needed) in `root`.
    pub(crate) fn bundle(root: &Path) -> Bundle {
        let mut vm = preset(Arch::X86_64, OsKind::Linux);
        vm.name = "Fake".into();
        vm.system.firmware = crate::config::Firmware::Bios;
        vm.drives.clear();
        Bundle::create(root, &vm).unwrap()
    }

    pub(crate) fn spec(bin: PathBuf) -> LaunchSpec {
        LaunchSpec {
            binary: bin,
            host_arch: Some(Arch::Aarch64),
            accelerators: vec![Accel::Tcg, Accel::Hvf],
            firmware: FirmwareInfo::default(),
            extra_args: String::new(),
            vmnet: VmnetInfo::default(),
            swtpm: None,
            keep_logs: logs::KEEP_LOGS,
            hypervisor_note: None,
        }
    }

    #[tokio::test]
    async fn spawns_in_the_bundle_with_output_in_a_log() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = fake_exe(
            tmp.path(),
            "qemu-system-x86_64",
            "echo \"cwd=$(pwd)\"; echo \"args=$*\"; echo oops >&2; exec sleep 5",
        );
        let b = bundle(tmp.path());
        let sup = Supervisor::new();
        let started = sup.start(&b, &spec(bin)).unwrap();
        assert!(started.pid > 0);
        assert_eq!(started.accel.accel, Accel::Tcg);
        assert_eq!(sup.pid(b.config.id), Some(started.pid));
        // Wait for the fake to finish writing.
        for _ in 0..100 {
            if std::fs::read_to_string(&started.log)
                .unwrap()
                .contains("oops")
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let log = std::fs::read_to_string(&started.log).unwrap();
        assert!(log.starts_with("# Started by Jellybean"), "{log}");
        assert!(log.contains("-accel 'tcg,thread=multi'"), "{log}");
        let cwd = std::fs::canonicalize(&b.dir).unwrap();
        assert!(log.contains(&format!("cwd={}", cwd.display())), "{log}");
        assert!(log.contains("args=-name Fake -uuid"), "{log}");
        assert!(log.contains("oops"), "{log}");
        assert!(started.log.starts_with(b.dir.join("logs")));
        assert!(b.dir.join("run").is_dir());
        assert!(matches!(
            sup.start(&b, &spec("/x".into())),
            Err(Error::Busy(_))
        ));
        nix_kill(started.pid);
    }

    #[tokio::test]
    async fn vnc_vms_get_distinct_console_ports_kept_until_exit() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = fake_exe(tmp.path(), "q", "exec sleep 5");
        let sup = Supervisor::new();
        let mut started = Vec::new();
        for name in ["A", "B"] {
            let root = tmp.path().join(name);
            std::fs::create_dir(&root).unwrap();
            let mut b = bundle(&root);
            b.config.display.vnc = true;
            sup.start(&b, &spec(bin.clone())).unwrap();
            let ports = sup.console(b.config.id).expect("ports");
            assert_eq!(ports::load(&b.dir), Some(ports));
            started.push((b, ports));
        }
        let (a, b) = (&started[0].1, &started[1].1);
        assert!(a.vnc != b.vnc && a.websocket != b.websocket, "{a:?} {b:?}");
        // Headless VMs get none.
        let root = tmp.path().join("C");
        std::fs::create_dir(&root).unwrap();
        let mut c = bundle(&root);
        c.config.display.vnc = false;
        sup.start(&c, &spec(bin.clone())).unwrap();
        assert_eq!(sup.console(c.config.id), None);
        assert_eq!(ports::load(&c.dir), None);
        for (b, _) in &started {
            let id = b.config.id;
            nix_kill(sup.pid(id).unwrap());
            ended(&sup, id).await;
            assert_eq!(sup.console(id), None);
        }
        nix_kill(sup.pid(c.config.id).unwrap());
    }

    #[tokio::test]
    async fn a_busy_forwarded_port_stops_the_start() {
        use crate::config::{NetworkMode, PortForward, Protocol};
        let tmp = tempfile::tempdir().unwrap();
        let bin = fake_exe(tmp.path(), "q", "exec sleep 5");
        let mut b = bundle(tmp.path());
        let held = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        b.config.networks[0].mode = NetworkMode::User;
        b.config.networks[0].port_forwards = vec![PortForward {
            protocol: Protocol::Tcp,
            host_port: held.local_addr().unwrap().port(),
            guest_port: 22,
        }];
        let sup = Supervisor::new();
        let err = sup.start(&b, &spec(bin)).unwrap_err();
        assert!(matches!(err, Error::Busy(_)), "{err:?}");
        // Nothing was started or left behind.
        assert_eq!(sup.state(b.config.id), VmState::Stopped);
        assert!(lock::live_qemu_pid(&b.dir).is_none());
    }

    #[tokio::test]
    async fn missing_binary_is_a_qemu_error() {
        let tmp = tempfile::tempdir().unwrap();
        let b = bundle(tmp.path());
        let err = Supervisor::new()
            .start(&b, &spec(tmp.path().join("nope")))
            .unwrap_err();
        assert!(matches!(err, Error::Qemu(_)), "{err:?}");
    }

    /// Waits until the VM leaves the active states.
    async fn ended(sup: &Supervisor, id: Uuid) -> VmState {
        for _ in 0..250 {
            let s = sup.state(id);
            if !s.is_active() {
                return s;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("VM still {:?}", sup.state(id));
    }

    #[tokio::test]
    async fn clean_exit_is_stopped() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = fake_exe(tmp.path(), "q", "exit 0");
        let b = bundle(tmp.path());
        let sup = Supervisor::new();
        let mut rx = sup.subscribe();
        sup.start(&b, &spec(bin)).unwrap();
        assert_eq!(ended(&sup, b.config.id).await, VmState::Stopped);
        assert_eq!(rx.recv().await.unwrap().state, VmState::Starting);
        let last = rx.recv().await.unwrap();
        assert_eq!(last.state, VmState::Stopped);
        assert_eq!(last.accel.unwrap().accel, Accel::Tcg);
        assert_eq!(sup.pid(b.config.id), None);
    }

    #[tokio::test]
    async fn error_exit_is_a_crash_with_the_log_tail() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = fake_exe(
            tmp.path(),
            "q",
            "i=0; while [ $i -lt 40 ]; do echo line$i; i=$((i+1)); done; exit 3",
        );
        let b = bundle(tmp.path());
        let sup = Supervisor::new();
        sup.start(&b, &spec(bin.clone())).unwrap();
        let VmState::Crashed {
            code,
            last_log_lines,
        } = ended(&sup, b.config.id).await
        else {
            panic!("not crashed");
        };
        assert_eq!(code, Some(3));
        assert_eq!(last_log_lines.len(), CRASH_LOG_LINES);
        assert_eq!(last_log_lines.last().unwrap(), "line39");
        // A crashed VM can be started again.
        sup.start(&b, &spec(bin)).unwrap();
    }

    #[tokio::test]
    async fn killed_by_a_signal_is_a_crash_unless_requested() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = fake_exe(tmp.path(), "q", "kill -9 $$");
        let b = bundle(tmp.path());
        let sup = Supervisor::new();
        sup.start(&b, &spec(bin)).unwrap();
        assert!(matches!(
            ended(&sup, b.config.id).await,
            VmState::Crashed { code: None, .. }
        ));

        let bin = fake_exe(tmp.path(), "q2", "sleep 0.3; kill -9 $$");
        sup.start(&b, &spec(bin)).unwrap();
        sup.mark_stop_requested(b.config.id);
        assert_eq!(ended(&sup, b.config.id).await, VmState::Stopped);
    }

    #[tokio::test]
    async fn set_state_enforces_transitions() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = fake_exe(tmp.path(), "q", "sleep 5");
        let b = bundle(tmp.path());
        let sup = Supervisor::new();
        let id = b.config.id;
        assert!(matches!(
            sup.set_state(id, VmState::Running),
            Err(Error::NotFound(_))
        ));
        sup.start(&b, &spec(bin)).unwrap();
        sup.set_state(id, VmState::Running).unwrap();
        sup.set_state(id, VmState::Running).unwrap();
        assert!(matches!(
            sup.set_state(id, VmState::Starting),
            Err(Error::Busy(_))
        ));
        assert_eq!(sup.states().len(), 1);
        sup.mark_stop_requested(id);
        nix_kill(sup.pid(id).unwrap());
        assert_eq!(ended(&sup, id).await, VmState::Stopped);
    }

    #[tokio::test]
    async fn kill_sends_sigkill_when_there_is_no_qmp() {
        let tmp = tempfile::tempdir().unwrap();
        // Its command line names QEMU, so the kill guard accepts it. No QMP socket.
        let bin = fake_exe(
            tmp.path(),
            "qemu-system-x86_64",
            "trap '' TERM; while :; do sleep 0.05; done",
        );
        let b = bundle(tmp.path());
        let sup = Supervisor::new();
        let id = b.config.id;
        let mut rx = sup.subscribe();
        sup.start(&b, &spec(bin)).unwrap();
        let pid = sup.pid(id).unwrap();
        sup.set_state(id, VmState::Running).unwrap();
        sup.kill_with_grace(id, Duration::from_millis(200))
            .await
            .unwrap();
        assert_eq!(sup.state(id), VmState::Stopped);
        assert!(!lock::is_qemu(pid));
        assert_eq!(rx.recv().await.unwrap().state, VmState::Starting);
        assert_eq!(rx.recv().await.unwrap().state, VmState::Running);
        assert_eq!(rx.recv().await.unwrap().state, VmState::Stopping);
        assert_eq!(rx.recv().await.unwrap().state, VmState::Stopped);
    }

    #[tokio::test]
    async fn kill_of_a_stopped_vm_is_not_found() {
        let sup = Supervisor::new();
        assert!(matches!(
            sup.kill(Uuid::new_v4()).await,
            Err(Error::NotFound(_))
        ));
    }

    /// A fake QMP server on the bundle's socket. It answers every command (QEMU is
    /// running), sends STOP after `stop` and RESUME after `cont`, and with `obey`, `system_powerdown` sends
    /// SHUTDOWN and SIGTERMs that pid.
    fn fake_qmp(bundle_dir: &Path, obey: Option<u32>) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::UnixListener::bind(bundle_dir.join(QMP_SOCKET)).unwrap();
        tokio::spawn(async move {
            let (s, _) = listener.accept().await.unwrap();
            let (r, mut w) = s.into_split();
            let greeting = r#"{"QMP": {"version": {"qemu": {"micro": 0, "minor": 2, "major": 11}, "package": ""}, "capabilities": []}}"#;
            w.write_all(format!("{greeting}\n").as_bytes())
                .await
                .unwrap();
            let mut lines = BufReader::new(r).lines();
            let mut medium: Option<String> = None;
            while let Ok(Some(line)) = lines.next_line().await {
                let cmd: serde_json::Value = serde_json::from_str(&line).unwrap();
                let ret = match cmd["execute"].as_str() {
                    Some("query-status") => {
                        serde_json::json!({"running": true, "status": "running"})
                    }
                    Some("query-block") => serde_json::json!([{
                        "qdev": "/machine/peripheral/dev-cd0/dev-cd0.0/legacy[0]",
                        "removable": true,
                        "tray_open": false,
                        "inserted": medium.as_ref().map(|f| serde_json::json!({ "file": f })),
                    }]),
                    Some("blockdev-change-medium") => {
                        medium = cmd["arguments"]["filename"].as_str().map(str::to_owned);
                        serde_json::json!({})
                    }
                    Some("eject") => {
                        medium = None;
                        serde_json::json!({})
                    }
                    _ => serde_json::json!({}),
                };
                let mut reply = serde_json::json!({ "return": ret });
                if let Some(id) = cmd.get("id") {
                    reply["id"] = id.clone();
                }
                if w.write_all(format!("{reply}\n").as_bytes()).await.is_err() {
                    return;
                }
                if matches!(
                    cmd["execute"].as_str(),
                    Some("eject" | "blockdev-change-medium")
                ) {
                    let ev = r#"{"event": "DEVICE_TRAY_MOVED", "data": {"id": "x", "tray-open": false}, "timestamp": {"seconds": 1, "microseconds": 0}}"#;
                    let _ = w.write_all(format!("{ev}\n").as_bytes()).await;
                }
                if cmd["execute"] == "stop" {
                    let ev = r#"{"event": "STOP", "data": {}, "timestamp": {"seconds": 1, "microseconds": 0}}"#;
                    let _ = w.write_all(format!("{ev}\n").as_bytes()).await;
                }
                if cmd["execute"] == "cont" {
                    let ev = r#"{"event": "RESUME", "data": {}, "timestamp": {"seconds": 1, "microseconds": 0}}"#;
                    let _ = w.write_all(format!("{ev}\n").as_bytes()).await;
                }
                if let (Some("system_powerdown"), Some(pid)) = (cmd["execute"].as_str(), obey) {
                    let ev = r#"{"event": "SHUTDOWN", "data": {"guest": true}, "timestamp": {"seconds": 1, "microseconds": 0}}"#;
                    let _ = w.write_all(format!("{ev}\n").as_bytes()).await;
                    std::process::Command::new("kill")
                        .args(["-TERM", &pid.to_string()])
                        .status()
                        .unwrap();
                }
            }
        });
    }

    /// A fake QEMU that exits cleanly on SIGTERM; prints "ready" once it will.
    fn polite_qemu(dir: &Path) -> PathBuf {
        fake_exe(
            dir,
            "qemu-system-x86_64",
            "trap 'exit 0' TERM; echo ready; while :; do sleep 0.05; done",
        )
    }

    async fn wait_state(sup: &Supervisor, id: Uuid, want: VmState) {
        for _ in 0..250 {
            if sup.state(id) == want {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("wanted {want:?}, still {:?}", sup.state(id));
    }

    #[tokio::test]
    async fn shutdown_of_an_obedient_guest_stops() {
        let tmp = tempfile::tempdir().unwrap();
        let b = bundle(tmp.path());
        let id = b.config.id;
        let sup = Supervisor::new();
        let mut rx = sup.subscribe();
        let started = sup.start(&b, &spec(polite_qemu(tmp.path()))).unwrap();
        fake_qmp(&b.dir, Some(started.pid));
        wait_state(&sup, id, VmState::Running).await;
        // The fake QMP says Running at once; wait until the fake has set its trap.
        wait_ready(&started.log).await;
        let out = sup.shutdown(id, Duration::from_secs(5)).await.unwrap();
        assert_eq!(out, ShutdownOutcome::Stopped);
        assert_eq!(sup.state(id), VmState::Stopped);
        let mut seen = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            seen.push(ev.state);
        }
        assert_eq!(
            seen,
            [
                VmState::Starting,
                VmState::Running,
                VmState::Stopping,
                VmState::Stopped
            ]
        );
    }

    #[tokio::test]
    async fn shutdown_times_out_when_the_guest_ignores_it() {
        let tmp = tempfile::tempdir().unwrap();
        let b = bundle(tmp.path());
        let id = b.config.id;
        let sup = Supervisor::new();
        sup.start(&b, &spec(polite_qemu(tmp.path()))).unwrap();
        fake_qmp(&b.dir, None);
        wait_state(&sup, id, VmState::Running).await;
        let out = sup.shutdown(id, Duration::from_millis(300)).await.unwrap();
        assert_eq!(out, ShutdownOutcome::TimedOut);
        // Back to what QEMU reports, so the UI can offer a force stop.
        assert_eq!(sup.state(id), VmState::Running);
        sup.kill_with_grace(id, Duration::from_millis(200))
            .await
            .unwrap();
        assert_eq!(sup.state(id), VmState::Stopped);
    }

    #[tokio::test]
    async fn shutdown_needs_a_running_vm() {
        let tmp = tempfile::tempdir().unwrap();
        let b = bundle(tmp.path());
        let id = b.config.id;
        let sup = Supervisor::new();
        assert!(matches!(
            sup.shutdown(id, SHUTDOWN_TIMEOUT).await,
            Err(Error::NotFound(_))
        ));
        sup.start(&b, &spec(polite_qemu(tmp.path()))).unwrap();
        // Starting, QMP not up.
        assert!(matches!(
            sup.shutdown(id, SHUTDOWN_TIMEOUT).await,
            Err(Error::Busy(_))
        ));
        fake_qmp(&b.dir, None);
        wait_state(&sup, id, VmState::Running).await;
        sup.set_state(id, VmState::Paused).unwrap();
        assert!(matches!(
            sup.shutdown(id, SHUTDOWN_TIMEOUT).await,
            Err(Error::Busy(_))
        ));
        sup.kill_with_grace(id, Duration::from_millis(200))
            .await
            .unwrap();
    }

    async fn wait_ready(log: &Path) {
        for _ in 0..250 {
            if std::fs::read_to_string(log).unwrap().contains("ready") {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("fake QEMU never got ready");
    }

    #[tokio::test]
    async fn stop_all_shuts_down_obedient_vms_and_kills_the_rest() {
        let tmp = tempfile::tempdir().unwrap();
        let sup = Supervisor::new();
        let bin = polite_qemu(tmp.path());
        let mut ids = Vec::new();
        // An obedient guest, one that ignores the power button, and a paused one.
        for (name, obey, pause) in [("A", true, false), ("B", false, false), ("C", true, true)] {
            let root = tmp.path().join(name);
            std::fs::create_dir_all(&root).unwrap();
            let b = bundle(&root);
            let started = sup.start(&b, &spec(bin.clone())).unwrap();
            wait_ready(&started.log).await;
            fake_qmp(&b.dir, obey.then_some(started.pid));
            wait_state(&sup, b.config.id, VmState::Running).await;
            if pause {
                sup.set_state(b.config.id, VmState::Paused).unwrap();
            }
            ids.push(b.config.id);
        }
        assert_eq!(sup.active_ids().len(), 3);
        sup.stop_all(Duration::from_millis(500)).await;
        for id in ids {
            assert_eq!(sup.state(id), VmState::Stopped);
        }
        assert!(sup.active_ids().is_empty());
    }

    #[tokio::test]
    async fn pause_resume_reset_follow_qmp_events() {
        let tmp = tempfile::tempdir().unwrap();
        let b = bundle(tmp.path());
        let id = b.config.id;
        let sup = Supervisor::new();
        assert!(matches!(sup.pause(id).await, Err(Error::NotFound(_))));
        let started = sup.start(&b, &spec(polite_qemu(tmp.path()))).unwrap();
        // QMP not up yet.
        assert!(matches!(sup.reset(id).await, Err(Error::Busy(_))));
        wait_ready(&started.log).await;
        fake_qmp(&b.dir, None);
        wait_state(&sup, id, VmState::Running).await;
        assert!(matches!(sup.resume(id).await, Err(Error::Busy(_))));
        sup.pause(id).await.unwrap();
        wait_state(&sup, id, VmState::Paused).await;
        assert!(matches!(sup.pause(id).await, Err(Error::Busy(_))));
        sup.reset(id).await.unwrap();
        sup.resume(id).await.unwrap();
        wait_state(&sup, id, VmState::Running).await;
        sup.reset(id).await.unwrap();
        assert_eq!(sup.state(id), VmState::Running);
        sup.kill_with_grace(id, Duration::from_millis(200))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn media_changes_need_a_live_qmp() {
        let tmp = tempfile::tempdir().unwrap();
        let b = bundle(tmp.path());
        let id = b.config.id;
        let sup = Supervisor::new();
        let iso = Path::new("/isos/x.iso");
        assert!(matches!(
            sup.insert_media(id, "cd0", iso).await,
            Err(Error::NotFound(_))
        ));
        let started = sup.start(&b, &spec(polite_qemu(tmp.path()))).unwrap();
        assert!(matches!(
            sup.eject_media(id, "cd0").await,
            Err(Error::Busy(_))
        ));
        wait_ready(&started.log).await;
        let mut rx = sup.subscribe_media();
        fake_qmp(&b.dir, None);
        wait_state(&sup, id, VmState::Running).await;
        let first = rx.recv().await.unwrap();
        assert_eq!(first.id, id);
        assert_eq!(
            first.media,
            [MediaState {
                drive_id: "cd0".into(),
                path: None,
                tray_open: false
            }]
        );
        sup.insert_media(id, "cd0", iso).await.unwrap();
        // The tray event makes the supervisor read the drives again.
        let ev = rx.recv().await.unwrap();
        assert_eq!(ev.media[0].path.as_deref(), Some(iso));
        assert_eq!(sup.media(id), ev.media);
        sup.eject_media(id, "cd0").await.unwrap();
        assert_eq!(rx.recv().await.unwrap().media[0].path, None);
        assert!(matches!(
            sup.eject_media(id, "cd7").await,
            Err(Error::NotFound(_))
        ));
        sup.kill_with_grace(id, Duration::from_millis(200))
            .await
            .unwrap();
        assert_eq!(rx.recv().await.unwrap().media, []);
        assert!(sup.media(id).is_empty());
    }

    fn nix_kill(pid: u32) {
        std::process::Command::new("kill")
            .arg(pid.to_string())
            .status()
            .unwrap();
    }
}
