//! Running short-lived helper commands (argument vectors only, never a shell).

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;

use crate::{Error, Result};

/// Runs `program args…`, returning stdout. A non-zero exit becomes [`Error::Qemu`]
/// including stderr; a failure to spawn becomes [`Error::Io`].
///
/// On Linux, exec fails with `ETXTBSY` while another thread's fork still holds a write
/// handle to a program that was just written (e.g. a freshly copied helper): that is
/// retried for up to ~0.5 s.
pub fn run_capture<S: AsRef<OsStr>>(program: &Path, args: &[S]) -> Result<String> {
    let mut tries = 0;
    let out = loop {
        match Command::new(program).args(args).output() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 25 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            other => break other?,
        }
    };
    if !out.status.success() {
        let shown: Vec<_> = args.iter().map(|a| a.as_ref().to_string_lossy()).collect();
        return Err(Error::Qemu(format!(
            "`{} {}` failed ({}): {}",
            program.display(),
            shown.join(" "),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::host::binaries::tests::fake_exe;

    #[test]
    fn reports_failures_with_stderr() {
        let dir = tempfile::tempdir().unwrap();
        let bin = fake_exe(dir.path(), "broken", "echo oops >&2; exit 3");
        let err = run_capture(&bin, &["--version"]).unwrap_err();
        assert!(
            matches!(err, Error::Qemu(ref m) if m.contains("oops")),
            "{err}"
        );
    }

    #[test]
    fn missing_program_is_io_error() {
        let err = run_capture::<&str>(Path::new("/nonexistent/qemu"), &[]).unwrap_err();
        assert!(matches!(err, Error::Io(_)));
    }
}
