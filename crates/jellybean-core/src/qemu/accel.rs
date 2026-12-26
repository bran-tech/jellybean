//! Choosing the accelerator a VM runs with.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::config::AccelPref;
use crate::host::Accel;
use crate::{Arch, Error, Result};

/// The accelerator picked for a VM, and why. The UI shows "Native" or "Emulated".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AccelChoice {
    pub accel: Accel,
    /// True when the guest runs on the hypervisor.
    pub native: bool,
    /// One sentence for the user, e.g. "x86_64 guests are emulated on an aarch64 host."
    pub reason: String,
}

impl AccelChoice {
    /// The value for QEMU's `-accel` option.
    pub fn qemu_arg(&self) -> String {
        match self.accel {
            Accel::Tcg => "tcg,thread=multi".to_owned(),
            other => other.qemu_name().to_owned(),
        }
    }
}

/// Picks the accelerator for a `guest` on a host of `host_arch` whose QEMU offers `available`.
///
/// A guest of the host's architecture uses the first hypervisor available (hvf, kvm or
/// whpx); anything else runs under TCG. `pref` can force TCG, or demand the hypervisor
/// (an error when there is none).
pub fn pick_accel(
    guest: Arch,
    host_arch: Option<Arch>,
    available: &[Accel],
    pref: AccelPref,
) -> Result<AccelChoice> {
    pick_accel_with_note(guest, host_arch, available, pref, None)
}

/// [`pick_accel`], with `no_hypervisor` as the reason when the guest has the host's
/// architecture but no hypervisor is available (e.g. [`KvmStatus::note`](crate::host::KvmStatus::note)).
pub fn pick_accel_with_note(
    guest: Arch,
    host_arch: Option<Arch>,
    available: &[Accel],
    pref: AccelPref,
    no_hypervisor: Option<&str>,
) -> Result<AccelChoice> {
    let hypervisor = available.iter().copied().find(|a| a.is_hypervisor());
    let guest_name = guest
        .qemu_system_binary()
        .trim_start_matches("qemu-system-");
    let tcg = |reason: String| AccelChoice {
        accel: Accel::Tcg,
        native: false,
        reason,
    };
    if pref == AccelPref::Tcg {
        return Ok(tcg("Emulation (TCG) was chosen in the VM settings.".into()));
    }
    let why_not = if host_arch != Some(guest) {
        let host = host_arch
            .map(|h| {
                h.qemu_system_binary()
                    .trim_start_matches("qemu-system-")
                    .to_owned()
            })
            .unwrap_or_else(|| "this".to_owned());
        format!("{guest_name} guests are emulated on an {host} host.")
    } else if let Some(accel) = hypervisor {
        return Ok(AccelChoice {
            accel,
            native: true,
            reason: format!("Runs natively with {}.", accel.qemu_name()),
        });
    } else if let Some(note) = no_hypervisor {
        format!("The guest is emulated: {note}")
    } else {
        "No hypervisor (hvf, kvm or whpx) is available, so the guest is emulated.".to_owned()
    };
    if pref == AccelPref::Native {
        return Err(Error::InvalidConfig(format!(
            "This VM is set to run natively only, but it can't: {why_not}"
        )));
    }
    Ok(tcg(why_not))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Accel::*;
    use Arch::*;

    /// (guest, host, available, pref, expected accel or `None` for an error)
    type Case<'a> = (Arch, Option<Arch>, &'a [Accel], AccelPref, Option<Accel>);

    #[test]
    fn table() {
        let mac = [Tcg, Hvf];
        let linux = [Tcg, Kvm];
        let tcg_only = [Tcg];
        let cases: &[Case] = &[
            (Aarch64, Some(Aarch64), &mac, AccelPref::Auto, Some(Hvf)),
            (X86_64, Some(Aarch64), &mac, AccelPref::Auto, Some(Tcg)),
            (Aarch64, Some(Aarch64), &mac, AccelPref::Tcg, Some(Tcg)),
            (Aarch64, Some(Aarch64), &mac, AccelPref::Native, Some(Hvf)),
            (X86_64, Some(Aarch64), &mac, AccelPref::Native, None),
            (X86_64, Some(X86_64), &linux, AccelPref::Auto, Some(Kvm)),
            (
                X86_64,
                Some(X86_64),
                &[Whpx, Tcg],
                AccelPref::Auto,
                Some(Whpx),
            ),
            (X86_64, Some(X86_64), &tcg_only, AccelPref::Auto, Some(Tcg)),
            (X86_64, Some(X86_64), &tcg_only, AccelPref::Native, None),
            (Aarch64, None, &linux, AccelPref::Auto, Some(Tcg)),
        ];
        for (guest, host, avail, pref, want) in cases {
            let got = pick_accel(*guest, *host, avail, *pref);
            match want {
                Some(accel) => {
                    let c = got.unwrap_or_else(|e| panic!("{guest:?} {pref:?}: {e}"));
                    assert_eq!(c.accel, *accel, "{guest:?} on {host:?} {pref:?}");
                    assert_eq!(c.native, accel.is_hypervisor());
                    assert!(!c.reason.is_empty());
                }
                None => assert!(
                    matches!(got, Err(Error::InvalidConfig(_))),
                    "{guest:?} on {host:?} {pref:?}: {got:?}"
                ),
            }
        }
    }

    #[test]
    fn reasons_name_the_situation() {
        let c = pick_accel(X86_64, Some(Aarch64), &[Tcg, Hvf], AccelPref::Auto).unwrap();
        assert_eq!(c.reason, "x86_64 guests are emulated on an aarch64 host.");
        let c = pick_accel(Aarch64, Some(Aarch64), &[Tcg, Hvf], AccelPref::Auto).unwrap();
        assert_eq!(c.reason, "Runs natively with hvf.");
    }

    #[test]
    fn a_kvm_note_explains_emulation_of_the_host_arch_only() {
        let note = Some("KVM is not loaded.");
        let c = pick_accel_with_note(X86_64, Some(X86_64), &[Tcg], AccelPref::Auto, note).unwrap();
        assert_eq!(c.reason, "The guest is emulated: KVM is not loaded.");
        let e = pick_accel_with_note(X86_64, Some(X86_64), &[Tcg], AccelPref::Native, note);
        assert!(matches!(e, Err(Error::InvalidConfig(m)) if m.ends_with("KVM is not loaded.")));
        // Another architecture is emulated anyway; the note would mislead.
        let c = pick_accel_with_note(Aarch64, Some(X86_64), &[Tcg], AccelPref::Auto, note).unwrap();
        assert_eq!(c.reason, "aarch64 guests are emulated on an x86_64 host.");
    }

    #[test]
    fn qemu_arg() {
        let c = pick_accel(X86_64, Some(Aarch64), &[Tcg, Hvf], AccelPref::Auto).unwrap();
        assert_eq!(c.qemu_arg(), "tcg,thread=multi");
        let c = pick_accel(Aarch64, Some(Aarch64), &[Tcg, Hvf], AccelPref::Auto).unwrap();
        assert_eq!(c.qemu_arg(), "hvf");
    }
}
