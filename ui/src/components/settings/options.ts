import type { Arch, HostInfo } from '../../bindings'

export type Option = { value: string; label: string }

/** Keeps `current` selectable even when it isn't one of the usual choices. */
export function withCurrent(options: Option[], current: string): Option[] {
  return options.some((o) => o.value === current)
    ? options
    : [...options, { value: current, label: current }]
}

export const OS_OPTIONS: Option[] = [
  { value: 'linux', label: 'Linux' },
  { value: 'windows', label: 'Windows' },
  { value: 'other', label: 'Other' },
]

export const ACCEL_OPTIONS: Option[] = [
  { value: 'auto', label: 'Automatic' },
  { value: 'native', label: 'Hypervisor only' },
  { value: 'tcg', label: 'Always emulate' },
]

export const INTERFACE_OPTIONS: Option[] = [
  { value: 'virtio', label: 'VirtIO' },
  { value: 'nvme', label: 'NVMe' },
  { value: 'sata', label: 'SATA' },
  { value: 'usb', label: 'USB' },
  { value: 'ide', label: 'IDE (legacy, x86 pc machine)' },
]

export function firmwareOptions(arch: Arch): Option[] {
  const uefi = { value: 'uefi', label: 'UEFI' }
  return arch === 'x86_64' ? [uefi, { value: 'bios', label: 'BIOS (SeaBIOS)' }] : [uefi]
}

/**
 * What the host's firmware offers for Secure Boot on `arch`: a Secure Boot build, and
 * a variable store with keys enrolled. `null` while the host is unknown.
 */
export function secureBootSupport(
  host: HostInfo | null,
  arch: Arch,
): { available: boolean; enrolledKeys: boolean } | null {
  if (!host) return null
  const found = (role: string) =>
    host.firmware.files.some((f) => f.arch === arch && f.role === role && f.path)
  return { available: found('secure_code'), enrolledKeys: found('secure_vars') }
}

export function displayOptions(arch: Arch, current: string): Option[] {
  const base =
    arch === 'aarch64'
      ? [
          { value: 'virtio-gpu-pci', label: 'VirtIO GPU' },
          { value: 'ramfb', label: 'Simple framebuffer (ramfb)' },
        ]
      : [
          { value: 'virtio-vga', label: 'VirtIO VGA' },
          { value: 'VGA', label: 'Standard VGA' },
          { value: 'virtio-gpu-pci', label: 'VirtIO GPU' },
        ]
  return withCurrent(base, current)
}

export const KEYBOARD_INPUT_OPTIONS: Option[] = [
  { value: 'physical', label: 'Physical keys' },
  { value: 'characters', label: 'Characters' },
]

/** QEMU's keymaps (`share/qemu/keymaps`); the core checks the same list. */
export const KEYBOARD_LAYOUTS: Option[] = [
  { value: 'ar', label: 'Arabic' },
  { value: 'hr', label: 'Croatian' },
  { value: 'cz', label: 'Czech' },
  { value: 'da', label: 'Danish' },
  { value: 'nl', label: 'Dutch' },
  { value: 'en-gb', label: 'English (UK)' },
  { value: 'en-us', label: 'English (US)' },
  { value: 'et', label: 'Estonian' },
  { value: 'fo', label: 'Faroese' },
  { value: 'fi', label: 'Finnish' },
  { value: 'fr', label: 'French' },
  { value: 'fr-be', label: 'French (Belgium)' },
  { value: 'bepo', label: 'French (BÉPO)' },
  { value: 'fr-ca', label: 'French (Canada)' },
  { value: 'fr-ch', label: 'French (Switzerland)' },
  { value: 'de', label: 'German' },
  { value: 'de-ch', label: 'German (Switzerland)' },
  { value: 'hu', label: 'Hungarian' },
  { value: 'is', label: 'Icelandic' },
  { value: 'it', label: 'Italian' },
  { value: 'ja', label: 'Japanese' },
  { value: 'lv', label: 'Latvian' },
  { value: 'lt', label: 'Lithuanian' },
  { value: 'mk', label: 'Macedonian' },
  { value: 'no', label: 'Norwegian' },
  { value: 'pl', label: 'Polish' },
  { value: 'pt', label: 'Portuguese' },
  { value: 'pt-br', label: 'Portuguese (Brazil)' },
  { value: 'ru', label: 'Russian' },
  { value: 'sl', label: 'Slovenian' },
  { value: 'es', label: 'Spanish' },
  { value: 'sv', label: 'Swedish' },
  { value: 'th', label: 'Thai' },
  { value: 'tr', label: 'Turkish' },
]

export function keyboardLayoutOptions(current: string): Option[] {
  return withCurrent(KEYBOARD_LAYOUTS, current)
}

export function nicOptions(current: string): Option[] {
  return withCurrent(
    [
      { value: 'virtio-net-pci', label: 'VirtIO' },
      { value: 'e1000e', label: 'Intel e1000e' },
      { value: 'e1000', label: 'Intel e1000' },
      { value: 'rtl8139', label: 'Realtek RTL8139' },
    ],
    current,
  )
}

/** The last part of a path ("Empty" for none). */
export function fileName(path: string | null | undefined): string {
  return path ? (path.split(/[\\/]/).pop() ?? path) : 'Empty'
}

/** QEMU machine types offered per architecture. */
export function machineOptions(arch: Arch, current: string): Option[] {
  const base =
    arch === 'aarch64'
      ? [{ value: 'virt', label: 'virt — generic ARM machine' }]
      : [
          { value: 'q35', label: 'q35 — modern PC (PCIe)' },
          { value: 'pc', label: 'pc — older PC (i440FX)' },
        ]
  return withCurrent(base, current)
}

/**
 * QEMU CPU models offered per architecture. `host` means the best available: the host's
 * own CPU under the hypervisor; under emulation a lean x86-64-v2 model for x86 guests
 * (faster than `max`) and a Neoverse N1 for ARM ones (`max` stalls ARM firmware under
 * emulation). `max` asks for every feature on x86.
 */
export function cpuOptions(arch: Arch, current: string): Option[] {
  const base =
    arch === 'aarch64'
      ? [
          { value: 'host', label: 'Best available' },
          { value: 'neoverse-n1', label: 'Neoverse N1' },
          { value: 'cortex-a72', label: 'Cortex-A72' },
          { value: 'cortex-a57', label: 'Cortex-A57' },
        ]
      : [
          { value: 'host', label: 'Best available' },
          { value: 'max', label: 'Every feature (max)' },
          { value: 'qemu64', label: 'qemu64 — basic x86-64' },
          { value: 'Skylake-Client', label: 'Skylake (Intel)' },
          { value: 'EPYC', label: 'EPYC (AMD)' },
        ]
  // On ARM `max` and `host` are the same choice.
  if (arch === 'aarch64' && current === 'max')
    return [{ value: 'max', label: 'Best available' }, ...base.slice(1)]
  return withCurrent(base, current)
}

/** CD drives: SATA, USB, or VirtIO (a SCSI CD on a virtio-scsi controller). */
export const CD_INTERFACE_OPTIONS: Option[] = [
  { value: 'sata', label: 'SATA' },
  { value: 'usb', label: 'USB' },
  { value: 'virtio', label: 'VirtIO SCSI' },
  { value: 'ide', label: 'IDE (legacy, x86 pc machine)' },
]
