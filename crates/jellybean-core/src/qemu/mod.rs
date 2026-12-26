//! Building the QEMU command line for a VM.
//!
//! Everything here is pure: it turns a [`VmConfig`](crate::VmConfig) plus a few
//! host facts into an argument vector. Nothing is run and no shell is involved.

pub mod accel;
pub mod args;

pub use accel::{pick_accel, pick_accel_with_note, AccelChoice};
pub use args::{
    build_args, device_id, image_format, LaunchContext, PIDFILE, QMP_SOCKET, SERIAL_LOG,
    SERIAL_SOCKET, TCG_ARM_CPU, TCG_X86_CPU,
};
