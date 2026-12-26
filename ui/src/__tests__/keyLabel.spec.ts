import { describe, expect, it, vi, afterEach } from 'vitest'
import { mount } from '@vue/test-utils'
import { fileManagerName, keyLabel } from '../platform'
import { vmMenuItems } from '../components/sidebar/vmMenu'
import ShortcutsDialog from '../components/shell/ShortcutsDialog.vue'

describe('keyLabel', () => {
  it('keeps Mac labels on macOS', () => {
    expect(keyLabel('⇧⌘O', true)).toBe('⇧⌘O')
  })

  it('spells shortcuts out elsewhere, ⌘ as Ctrl', () => {
    const cases: [string, string][] = [
      ['⌘K', 'Ctrl+K'],
      ['⇧⌘O', 'Ctrl+Shift+O'],
      ['⌥⌘P', 'Ctrl+Alt+P'],
      ['⌘,', 'Ctrl+,'],
      ['⌃⌥', 'Ctrl+Alt'],
      ['⌃⌥⌦', 'Ctrl+Alt+Del'],
      ['↩', 'Enter'],
      ['⌫', 'Backspace'],
      ['↑ ↓', '↑ ↓'],
    ]
    for (const [mac, other] of cases) expect(keyLabel(mac, false), mac).toBe(other)
  })
})

describe('ShortcutsDialog', () => {
  afterEach(() => vi.unstubAllGlobals())

  const kbds = (mac: boolean) => {
    vi.stubGlobal('navigator', {
      ...navigator,
      userAgent: mac ? 'Mozilla/5.0 (Macintosh)' : 'Mozilla/5.0 (X11; Linux x86_64)',
    })
    const w = mount(ShortcutsDialog, {
      props: { open: true },
      global: { stubs: { MDialog: { template: '<div><slot /></div>' } } },
    })
    return w.findAll('kbd').map((k) => k.text())
  }

  it('shows Ctrl shortcuts and the Linux keys off macOS', () => {
    const linux = kbds(false)
    expect(linux).toContain('Ctrl+K')
    expect(linux).toContain('Ctrl+B') // sidebar
    expect(linux).toContain('F11') // full screen
    expect(linux.some((k) => /[⌘⌥⇧⌃]/.test(k))).toBe(false)
  })

  it('shows the Mac symbols on macOS', () => {
    const mac = kbds(true)
    expect(mac).toContain('⌘K')
    expect(mac).toContain('⌃⌘S')
    expect(mac).not.toContain('F11')
  })
})

describe('file manager name', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('is Finder on macOS only, also in the VM menu', () => {
    expect(fileManagerName(true)).toBe('Finder')
    expect(fileManagerName(false)).toBe('File Manager')
    vi.stubGlobal('navigator', { ...navigator, userAgent: 'Mozilla/5.0 (X11; Linux x86_64)' })
    const item = vmMenuItems('stopped').find((i) => i.id === 'finder')
    expect(item?.label).toBe('Show in File Manager')
  })
})
