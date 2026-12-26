// First-run setup: what Jellybean needs from the host, and how to install what is missing.
import type { HostInfo_Serialize, LinuxFamily } from '../../bindings'

export type SetupStatus = 'ok' | 'missing' | 'old'

export interface SetupItem {
  id: 'qemu' | 'firmware' | 'swtpm' | 'kvm'
  title: string
  status: SetupStatus
  /** VMs can't run without it. */
  required: boolean
  /** What was found, or what is missing and why it matters. */
  detail: string
  /** Shell command that fixes it (copyable), when there is one. */
  command: string | null
  /** Replaces the usual status word ("Missing", "Not installed"). */
  statusText?: string
}

/** Package install commands per Linux distribution family. */
const LINUX_PACKAGES: Record<LinuxFamily, { qemu: string; firmware: string; swtpm: string }> = {
  debian: {
    qemu: 'sudo apt install qemu-system-x86 qemu-system-arm qemu-utils',
    firmware: 'sudo apt install ovmf qemu-efi-aarch64',
    swtpm: 'sudo apt install swtpm swtpm-tools',
  },
  fedora: {
    qemu: 'sudo dnf install qemu-system-x86 qemu-system-aarch64 qemu-img',
    firmware: 'sudo dnf install edk2-ovmf edk2-aarch64',
    swtpm: 'sudo dnf install swtpm swtpm-tools',
  },
  arch: {
    qemu: 'sudo pacman -S qemu-system-x86 qemu-system-aarch64 qemu-img',
    firmware: 'sudo pacman -S edk2-ovmf edk2-aarch64',
    swtpm: 'sudo pacman -S swtpm',
  },
}

/** The command for `what` on this host: Homebrew on macOS, the distribution's on Linux. */
export function packageCommand(
  host: HostInfo_Serialize,
  what: 'qemu' | 'firmware' | 'swtpm',
): string | null {
  if (host.flatpak) return null // Part of the Flatpak: nothing to install.
  if (host.os === 'macos') {
    return {
      qemu: 'brew install qemu',
      firmware: 'brew reinstall qemu',
      swtpm: 'brew install swtpm',
    }[what]
  }
  return host.linux_family ? LINUX_PACKAGES[host.linux_family][what] : null
}

/** The KVM row (Linux only): fast VMs of the host's architecture need it; VMs run without it. */
function kvmItem(host: HostInfo_Serialize): SetupItem | null {
  if (!host.kvm) return null
  const base = { id: 'kvm' as const, title: 'KVM (optional)', required: false }
  const amd = /\bAMD\b/i.test(host.cpu_model ?? '')
  switch (host.kvm) {
    case 'ready':
      return {
        ...base,
        status: 'ok',
        detail: 'VMs of your CPU’s architecture run at full speed.',
        command: null,
      }
    case 'no_permission':
      return {
        ...base,
        status: 'missing',
        statusText: 'No access',
        detail:
          'Add yourself to the kvm group, then log out and back in. Until then VMs are emulated (slow).',
        command: 'sudo usermod -aG kvm $USER',
      }
    case 'not_loaded':
      return {
        ...base,
        status: 'missing',
        statusText: 'Not loaded',
        detail: 'The KVM kernel module is not loaded. Until it is, VMs are emulated (slow).',
        command: amd ? 'sudo modprobe kvm_amd' : 'sudo modprobe kvm_intel',
      }
    case 'no_cpu_support':
      return {
        ...base,
        status: 'missing',
        statusText: 'Off',
        detail:
          'The CPU shows no virtualisation. Turn on Intel VT-x or AMD-V in the computer’s firmware settings; until then VMs are emulated (slow).',
        command: null,
      }
    case 'unusable':
      return {
        ...base,
        status: 'missing',
        statusText: 'Unavailable',
        detail: '/dev/kvm could not be opened, so VMs are emulated (slow).',
        command: null,
      }
  }
}

function versionLabel(v: { major: number; minor: number; patch: number } | null): string {
  return v ? `${v.major}.${v.minor}.${v.patch}` : ''
}

/** The checklist for `host`. Commands are Homebrew ones on macOS, apt/dnf/pacman on Linux. */
export function setupItems(host: HostInfo_Serialize): SetupItem[] {
  const mac = host.os === 'macos'
  const min = `${host.min_version.major}.${host.min_version.minor}`
  const qemu: SetupItem = !host.qemu_found
    ? {
        id: 'qemu',
        title: 'QEMU',
        status: 'missing',
        required: true,
        detail: host.flatpak
          ? 'QEMU should come with the Flatpak. Reinstall Jellybean.'
          : `Runs the virtual machines. Jellybean needs QEMU ${min} or later.`,
        command: host.install_hint ?? packageCommand(host, 'qemu'),
      }
    : !host.version_supported
      ? {
          id: 'qemu',
          title: 'QEMU',
          status: 'old',
          required: true,
          detail: `Version ${versionLabel(host.version) || 'unknown'} is too old; Jellybean needs ${min} or later.`,
          command: host.install_hint ?? (mac ? 'brew upgrade qemu' : null),
        }
      : {
          id: 'qemu',
          title: 'QEMU',
          status: 'ok',
          required: true,
          detail: `Version ${versionLabel(host.version)}`,
          command: null,
        }

  const missingFirmware = host.firmware.files.filter((f) => !f.path && !f.optional)
  const firmware: SetupItem =
    missingFirmware.length === 0
      ? {
          id: 'firmware',
          title: 'UEFI firmware',
          status: 'ok',
          required: true,
          detail: host.firmware.share_dir ? `In ${host.firmware.share_dir}` : 'Found',
          command: null,
        }
      : {
          id: 'firmware',
          title: 'UEFI firmware',
          status: 'missing',
          required: true,
          detail: `Missing ${missingFirmware.map((f) => f.file_name).join(', ')}. ARM VMs and UEFI x86 VMs start from it; ${mac || host.flatpak ? 'it comes with QEMU' : 'your distribution packages it separately'}.`,
          command: host.qemu_found || !mac ? packageCommand(host, 'firmware') : null,
        }

  const swtpm: SetupItem = host.swtpm
    ? {
        id: 'swtpm',
        title: 'swtpm (optional)',
        status: 'ok',
        required: false,
        detail: host.swtpm,
        command: null,
      }
    : {
        id: 'swtpm',
        title: 'swtpm (optional)',
        status: 'missing',
        required: false,
        detail: 'A software TPM. Only Windows 11 needs it.',
        command: packageCommand(host, 'swtpm'),
      }

  const kvm = kvmItem(host)
  return kvm ? [qemu, firmware, kvm, swtpm] : [qemu, firmware, swtpm]
}

/** Something required is missing or too old: VMs can't run yet. */
export function setupBlocked(items: SetupItem[]): boolean {
  return items.some((i) => i.required && i.status !== 'ok')
}
