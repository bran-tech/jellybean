//! The interactive serial terminal: bridges a VM's `run/serial.sock` to the console
//! window's Terminal tab.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use jellybean_core::qemu::SERIAL_SOCKET;
use jellybean_core::{Error, Result};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, State};
use tauri_specta::Event;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::unix::OwnedWriteHalf;
use uuid::Uuid;

use crate::state::AppState;

/// Output of a VM's serial port for its terminal. Sent as the `vm-terminal` event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, Event)]
#[tauri_specta(event_name = "vm-terminal")]
pub struct VmTerminal {
    pub id: Uuid,
    pub data: String,
    /// The serial port went away (QEMU exited): reattach after the next start.
    pub closed: bool,
}

/// Turns a byte stream into text without breaking UTF-8 sequences split across reads.
#[derive(Debug, Default)]
pub struct Utf8Chunker {
    pending: Vec<u8>,
}

impl Utf8Chunker {
    /// The text completed by `bytes`; an unfinished sequence at the end waits for more.
    pub fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut out = String::new();
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(s) => {
                    out.push_str(s);
                    self.pending.clear();
                    return out;
                }
                Err(e) => {
                    let valid = e.valid_up_to();
                    // Safe: checked by from_utf8 above.
                    out.push_str(std::str::from_utf8(&self.pending[..valid]).unwrap_or_default());
                    match e.error_len() {
                        // Invalid bytes: show a replacement character and go on.
                        Some(bad) => {
                            out.push(char::REPLACEMENT_CHARACTER);
                            self.pending.drain(..valid + bad);
                        }
                        // Incomplete at the end: keep it for the next read.
                        None => {
                            self.pending.drain(..valid);
                            return out;
                        }
                    }
                }
            }
        }
    }
}

struct Attached {
    writer: Arc<tokio::sync::Mutex<OwnedWriteHalf>>,
    task: JoinHandle<()>,
}

/// The attached terminals, one per VM at most.
#[derive(Clone, Default)]
pub struct SerialTerminals(Arc<Mutex<HashMap<Uuid, Attached>>>);

impl SerialTerminals {
    /// Connects to the serial socket at `socket` and sends its output to `emit` until it
    /// closes or `detach` is called. Replaces an earlier terminal of the VM.
    pub async fn attach(
        &self,
        id: Uuid,
        socket: &Path,
        emit: impl Fn(VmTerminal) + Send + 'static,
    ) -> Result<()> {
        let stream = jellybean_qmp::connect_unix(socket).await.map_err(|_| {
            Error::NotFound("The VM's serial port is not available. Start the VM first.".into())
        })?;
        let (mut reader, writer) = stream.into_split();
        let me = self.clone();
        let task = tauri::async_runtime::spawn(async move {
            let mut chunker = Utf8Chunker::default();
            let mut buf = vec![0u8; 8192];
            loop {
                match reader.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let data = chunker.push(&buf[..n]);
                        if !data.is_empty() {
                            emit(VmTerminal {
                                id,
                                data,
                                closed: false,
                            });
                        }
                    }
                }
            }
            me.lock().remove(&id);
            emit(VmTerminal {
                id,
                data: String::new(),
                closed: true,
            });
        });
        let attached = Attached {
            writer: Arc::new(tokio::sync::Mutex::new(writer)),
            task,
        };
        if let Some(old) = self.lock().insert(id, attached) {
            old.task.abort();
        }
        Ok(())
    }

    /// Types `data` into the VM's serial port.
    pub async fn send(&self, id: Uuid, data: &str) -> Result<()> {
        let writer = self
            .lock()
            .get(&id)
            .map(|a| a.writer.clone())
            .ok_or_else(|| Error::NotFound("The terminal is not connected.".into()))?;
        let mut w = writer.lock().await;
        w.write_all(data.as_bytes()).await?;
        Ok(())
    }

    /// Disconnects the VM's terminal (the serial log goes on).
    pub fn detach(&self, id: Uuid) {
        if let Some(old) = self.lock().remove(&id) {
            old.task.abort();
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, Attached>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Connects the VM's serial port to the terminal: output arrives as `vm-terminal` events,
/// input goes through `terminal_send`. QEMU serves one terminal at a time.
#[tauri::command]
pub async fn terminal_attach(app: AppHandle, state: State<'_, AppState>, id: Uuid) -> Result<()> {
    let dir = state.run(move |lib| Ok(lib.find(id)?.dir)).await?;
    state
        .terminals
        .attach(id, &dir.join(SERIAL_SOCKET), move |e| {
            let _ = e.emit(&app);
        })
        .await
}

/// Types `data` into the VM's serial port.
#[tauri::command]
pub async fn terminal_send(state: State<'_, AppState>, id: Uuid, data: String) -> Result<()> {
    state.terminals.send(id, &data).await
}

/// Disconnects the VM's terminal.
#[tauri::command]
pub fn terminal_detach(state: State<'_, AppState>, id: Uuid) {
    state.terminals.detach(id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::net::UnixListener;

    #[test]
    fn utf8_split_across_reads_is_kept_whole() {
        let mut c = Utf8Chunker::default();
        let euro = "€".as_bytes(); // 3 bytes
        assert_eq!(c.push(b"a"), "a");
        assert_eq!(c.push(&euro[..1]), "");
        assert_eq!(c.push(&euro[1..2]), "");
        assert_eq!(c.push(&[euro[2], b'b']), "€b");
        assert_eq!(c.push(&[0xff, b'c']), "\u{fffd}c");
    }

    #[test]
    fn attaches_relays_both_ways_and_reports_the_close() {
        tauri::async_runtime::block_on(async {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("serial.sock");
            let listener = UnixListener::bind(&path).unwrap();
            let terms = SerialTerminals::default();
            let id = Uuid::new_v4();
            let seen = Arc::new(Mutex::new(Vec::<VmTerminal>::new()));
            let sink = seen.clone();
            let missing = terms
                .attach(id, &tmp.path().join("nope.sock"), |_| {})
                .await;
            assert!(matches!(missing, Err(Error::NotFound(_))));
            terms
                .attach(id, &path, move |e| sink.lock().unwrap().push(e))
                .await
                .unwrap();
            let (mut guest, _) = listener.accept().await.unwrap();
            guest.write_all(b"login: ").await.unwrap();
            terms.send(id, "root\n").await.unwrap();
            let mut typed = [0u8; 5];
            guest.read_exact(&mut typed).await.unwrap();
            assert_eq!(&typed, b"root\n");
            drop(guest);
            for _ in 0..100 {
                if seen.lock().unwrap().iter().any(|e| e.closed) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let seen = seen.lock().unwrap().clone();
            let text: String = seen.iter().map(|e| e.data.as_str()).collect();
            assert_eq!(text, "login: ");
            assert!(seen.last().unwrap().closed);
            assert!(terms.send(id, "x").await.is_err(), "gone after the close");
        });
    }
}
