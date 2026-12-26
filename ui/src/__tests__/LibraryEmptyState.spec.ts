import { afterEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import LibraryEmptyState from '../components/shell/LibraryEmptyState.vue'
import VmListItem from '../components/sidebar/VmListItem.vue'
import { setupBlocked, setupItems, type SetupItem } from '../components/shell/setupChecks'
import type { HostInfo_Serialize } from '../bindings'

const ITEMS: SetupItem[] = [
  {
    id: 'qemu',
    title: 'QEMU',
    status: 'old',
    required: true,
    detail: 'Version 8.2.1 is too old; Jellybean needs 9.0 or later.',
    command: 'brew upgrade qemu',
  },
  {
    id: 'firmware',
    title: 'UEFI firmware',
    status: 'ok',
    required: true,
    detail: 'x',
    command: null,
  },
  {
    id: 'swtpm',
    title: 'swtpm (optional)',
    status: 'missing',
    required: false,
    detail: 'Only Windows 11 needs it.',
    command: null,
  },
]

describe('setupItems', () => {
  const base = {
    os: 'macos',
    os_description: 'macOS 26.2 (25C56)',
    cpu_model: 'Apple M4',
    qemu_found: true,
    version: { major: 10, minor: 1, patch: 0 },
    min_version: { major: 9, minor: 0, patch: 0 },
    version_supported: true,
    install_hint: null,
    firmware: { share_dir: '/fw', files: [] },
    swtpm: '/bin/swtpm',
    kvm: null,
  } as unknown as HostInfo_Serialize

  it('says what is ready', () => {
    const items = setupItems(base)
    expect(items.map((i) => [i.id, i.status])).toEqual([
      ['qemu', 'ok'],
      ['firmware', 'ok'],
      ['swtpm', 'ok'],
    ])
    expect(items[0]!.detail).toBe('Version 10.1.0')
    expect(setupBlocked(items)).toBe(false)
  })

  it('gives install commands, with fallbacks off macOS', () => {
    const old = setupItems({
      ...base,
      version_supported: false,
      version: { major: 8, minor: 2, patch: 1 },
    })
    expect(old[0]).toMatchObject({ status: 'old', command: 'brew upgrade qemu' })
    expect(old[0]!.detail).toContain('8.2.1 is too old')
    expect(setupBlocked(old)).toBe(true)
    const linux = setupItems({ ...base, os: 'linux', qemu_found: false, swtpm: null })
    expect(linux[0]).toMatchObject({ status: 'missing', command: null })
    expect(linux[2]).toMatchObject({ status: 'missing', required: false, command: null })
    // Only the optional swtpm missing: VMs can still run.
    expect(setupBlocked(setupItems({ ...base, swtpm: null }))).toBe(false)
  })
})

describe('LibraryEmptyState', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('explains an old QEMU and copies the upgrade command', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } })
    const w = mount(LibraryEmptyState, { props: { kind: 'old-qemu', setup: ITEMS } })
    expect(w.text()).toContain('QEMU needs an update')
    expect(w.get('[data-test="setup-qemu"]').text()).toContain('Too old')
    expect(w.get('[data-test="setup-swtpm"]').text()).toContain('Not installed')
    await w.get('[data-test="setup-copy-qemu"]').trigger('click')
    await flushPromises()
    expect(writeText).toHaveBeenCalledWith('brew upgrade qemu')
    expect(w.get('[data-test="setup-copy-qemu"]').text()).toContain('Copied')
    expect(w.text()).toContain('brew.sh')
  })

  it('leaves out the Homebrew hint when no command uses it', () => {
    const items = ITEMS.map((i) => ({ ...i, command: null }))
    const w = mount(LibraryEmptyState, { props: { kind: 'no-qemu', setup: items } })
    expect(w.text()).not.toContain('brew.sh')
  })

  it('emits create and recheck', async () => {
    const empty = mount(LibraryEmptyState, { props: { kind: 'no-vms' } })
    await empty.get('[data-test="create-first"]').trigger('click')
    expect(empty.emitted('create')).toHaveLength(1)
    expect(empty.find('[data-test="setup"]').exists()).toBe(false)
    const qemu = mount(LibraryEmptyState, {
      props: { kind: 'no-qemu', setup: ITEMS, checking: true },
    })
    expect(qemu.get('[data-test="recheck"]').attributes('aria-busy')).toBe('true')
    const idle = mount(LibraryEmptyState, { props: { kind: 'no-qemu', setup: ITEMS } })
    await idle.get('[data-test="recheck"]').trigger('click')
    expect(idle.emitted('recheck')).toHaveLength(1)
  })
})

describe('VmListItem states', () => {
  it.each([
    ['stopped', 'Stopped', 'm-status-dot--neutral'],
    ['starting', 'Starting…', 'm-status-dot--warning'],
    ['running', 'Running', 'm-status-dot--success'],
    ['paused', 'Paused', 'm-status-dot--warning'],
    ['stopping', 'Shutting down…', 'm-status-dot--warning'],
    ['crashed', 'Crashed', 'm-status-dot--danger'],
  ] as const)('%s shows "%s"', (state, label, dot) => {
    const w = mount(VmListItem, { props: { name: 'x', state } })
    expect(w.get('.vm-item__state').text()).toBe(label)
    expect(w.get('[data-test="dot"]').classes()).toContain(dot)
    expect(w.get('[data-test="dot"]').attributes('aria-label')).toBe(label)
  })
})
