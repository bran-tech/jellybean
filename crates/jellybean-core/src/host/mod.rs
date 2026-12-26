//! Host detection: QEMU binaries, version, accelerators, firmware and resources.

pub mod accel;
pub mod binaries;
pub mod firmware;
pub mod info;
pub mod interfaces;
pub mod keymap;
mod keysym_names;
pub mod links;
pub mod linux_net;
pub mod os;
pub mod resources;
pub(crate) mod run;
pub mod version;
pub mod vmnet;
pub mod vmnet_service;

pub use accel::{Accel, KvmStatus};
pub use binaries::{QemuBinaries, SearchPaths};
pub use firmware::{FirmwareInfo, FirmwareRole};
pub use info::{GuestSupport, HostInfo};
pub use interfaces::HostInterface;
pub use os::LinuxFamily;
pub use resources::HostResources;
pub use version::{QemuVersion, MIN_QEMU_VERSION};
pub use vmnet::VmnetInfo;
