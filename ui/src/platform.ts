/** True on macOS (the overlay title bar puts the traffic lights over the sidebar). */
export function isMac(): boolean {
  return typeof navigator !== 'undefined' && /Mac/i.test(navigator.userAgent)
}

const MODIFIERS: Record<string, string> = { '⌃': 'Ctrl', '⌥': 'Alt', '⇧': 'Shift', '⌘': 'Ctrl' }
const KEYS: Record<string, string> = { '↩': 'Enter', '⌫': 'Backspace', '⌦': 'Del' }
const ORDER = ['Ctrl', 'Alt', 'Shift']

/**
 * A shortcut label written the Mac way (`⇧⌘O`) as this platform spells it: unchanged on
 * macOS, `Ctrl+Shift+O` elsewhere (⌘ is Ctrl there, as the menu's CmdOrCtrl).
 */
export function keyLabel(macKeys: string, mac: boolean = isMac()): string {
  if (mac) return macKeys
  const chars = [...macKeys]
  const mods = new Set<string>()
  let i = 0
  while (i < chars.length && MODIFIERS[chars[i]!]) mods.add(MODIFIERS[chars[i++]!]!)
  const rest = chars.slice(i).join('')
  const key = KEYS[rest] ?? rest
  const parts = ORDER.filter((m) => mods.has(m))
  return key ? [...parts, key].join('+') : parts.join('+')
}

/** How texts name the host: `your Mac` on macOS, `this computer` elsewhere. */
export function hostName(mac: boolean = isMac()): string {
  return mac ? 'your Mac' : 'this computer'
}

/** `this Mac` / `this computer`. */
export function thisHost(mac: boolean = isMac()): string {
  return mac ? 'this Mac' : 'this computer'
}

/** The system file manager's name, for "Show in …": Finder on macOS. */
export function fileManagerName(mac: boolean = isMac()): string {
  return mac ? 'Finder' : 'File Manager'
}

/** Label prefix of a VM's console window (its screen; see `src-tauri/src/windows.rs`). */
export const CONSOLE_WINDOW_PREFIX = 'console-'

interface TauriMetadata {
  __TAURI_INTERNALS__?: { metadata?: { currentWindow?: { label?: string } } }
}

/**
 * This window's Tauri label ("main" outside Tauri). In development, `?window=<label>`
 * overrides it, so a console window can be previewed in a browser.
 */
export function windowLabel(): string {
  if (typeof window === 'undefined') return 'main'
  if (import.meta.env.DEV) {
    const forced = new URLSearchParams(window.location.search).get('window')
    if (forced) return forced
  }
  return (window as TauriMetadata).__TAURI_INTERNALS__?.metadata?.currentWindow?.label ?? 'main'
}

/** The VM a console window shows, from its label; null for other windows. */
export function consoleVmIdOf(label: string): string | null {
  return label.startsWith(CONSOLE_WINDOW_PREFIX)
    ? label.slice(CONSOLE_WINDOW_PREFIX.length) || null
    : null
}

/** True inside the Tauri app (false in tests and a plain browser). */
export function inTauri(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
}
