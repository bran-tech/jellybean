import { describe, expect, it, vi } from 'vitest'
import { a11yViolations } from './a11y'
import { flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { createMemoryHistory, createRouter } from 'vue-router'

const commands = vi.hoisted(() => ({
  listVms: vi.fn(),
  vmDrives: vi.fn().mockResolvedValue([]),
  hostInfo: vi.fn(),
}))
vi.mock('../bindings', () => ({ commands }))

import HomeView from '../views/HomeView.vue'
import { useLayoutStore } from '../stores/layout'
import { emptyKind } from '../components/shell/emptyKind'
import type { HostInfo_Serialize } from '../bindings'

function host(over: Partial<HostInfo_Serialize>): HostInfo_Serialize {
  return {
    host_arch: 'aarch64',
    os: 'macos',
    os_description: 'macOS 26.2 (25C56)',
    cpu_model: 'Apple M4',
    qemu_found: true,
    version: { major: 10, minor: 1, patch: 0 },
    min_version: { major: 9, minor: 0, patch: 0 },
    version_supported: true,
    install_hint: null,
    warnings: [],
    firmware: {
      share_dir: '/opt/homebrew/share/qemu',
      files: [
        {
          arch: 'aarch64',
          role: 'code',
          file_name: 'edk2-aarch64-code.fd',
          path: '/opt/homebrew/share/qemu/edk2-aarch64-code.fd',
          optional: false,
        },
      ],
    },
    swtpm: '/opt/homebrew/bin/swtpm',
    kvm: null,
    linux_family: null,
    flatpak: false,
    ...over,
  } as HostInfo_Serialize
}

function vm(id: string) {
  return { config: { id, name: id, drives: [] }, path: `/x/${id}`, error: null }
}

async function mountHome() {
  const router = createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: '/', component: HomeView },
      { path: '/library', component: { template: '<p/>' } },
    ],
  })
  const w = mount(HomeView, { global: { plugins: [createPinia(), router] } })
  await flushPromises()
  return { w, router }
}

const noFirmware = {
  share_dir: null,
  files: [
    {
      arch: 'aarch64',
      role: 'code',
      file_name: 'edk2-aarch64-code.fd',
      path: null,
      optional: false,
    },
  ],
} as HostInfo_Serialize['firmware']

describe('emptyKind', () => {
  it('prefers missing setup over an empty library', () => {
    expect(emptyKind(host({ qemu_found: false }), 0)).toBe('no-qemu')
    expect(emptyKind(host({ qemu_found: false }), 3)).toBe('no-qemu')
    expect(emptyKind(host({ version_supported: false }), 2)).toBe('old-qemu')
    expect(emptyKind(host({ firmware: noFirmware }), 2)).toBe('no-firmware')
    expect(emptyKind(host({ swtpm: null }), 0)).toBe('no-vms') // optional
    expect(emptyKind(host({}), 0)).toBe('no-vms')
    expect(emptyKind(null, 0)).toBe('no-vms')
    expect(emptyKind(host({}), 1)).toBeNull()
  })
})

describe('HomeView', () => {
  it('shows "Create your first VM" with the panel art and a terminal line when the library is empty', async () => {
    commands.listVms.mockResolvedValue([])
    commands.hostInfo.mockResolvedValue(host({}))
    const { w, router } = await mountHome()
    expect(w.find('[data-test="empty-no-vms"] .network').exists()).toBe(true)
    expect(w.get('[data-test="empty-terminal"]').text()).toContain('no machines yet')
    await w.get('[data-test="create-first"]').trigger('click')
    expect(useLayoutStore().newVmOpen).toBe(true)
    expect(router.currentRoute.value.path).toBe('/')
  })

  it('shows the setup checklist when QEMU is missing, and checks again', async () => {
    commands.listVms.mockResolvedValue([])
    commands.hostInfo.mockResolvedValue(
      host({ qemu_found: false, install_hint: 'brew install qemu', firmware: noFirmware }),
    )
    const { w } = await mountHome()
    expect(w.get('[data-test="empty-qemu"]').text()).toContain('QEMU is not installed')
    expect(w.get('[data-test="setup-command-qemu"]').text()).toBe('brew install qemu')
    // The firmware comes with QEMU: no separate command yet.
    expect(w.get('[data-test="setup-firmware"]').text()).toContain('Missing')
    expect(w.find('[data-test="setup-command-firmware"]').exists()).toBe(false)
    expect(w.get('[data-test="setup-swtpm"]').text()).toContain('Ready')
    expect(w.text()).toContain('brew.sh')
    commands.hostInfo.mockClear()
    await w.get('[data-test="recheck"]').trigger('click')
    expect(commands.hostInfo).toHaveBeenCalledTimes(1)
  })

  it('asks to reinstall QEMU when its firmware is missing', async () => {
    commands.listVms.mockResolvedValue([vm('a')])
    commands.hostInfo.mockResolvedValue(host({ firmware: noFirmware }))
    const { w } = await mountHome()
    expect(w.get('[data-test="empty-qemu"]').text()).toContain('UEFI firmware is missing')
    expect(w.get('[data-test="setup-firmware"]').text()).toContain('edk2-aarch64-code.fd')
    expect(w.get('[data-test="setup-command-firmware"]').text()).toBe('brew reinstall qemu')
  })

  it('lists optional tools still to install on first run', async () => {
    commands.listVms.mockResolvedValue([])
    commands.hostInfo.mockResolvedValue(host({ swtpm: null }))
    const { w } = await mountHome()
    expect(w.find('[data-test="create-first"]').exists()).toBe(true)
    const rows = w.findAll('[data-test="setup"] li')
    expect(rows.map((r) => r.attributes('data-test'))).toEqual(['setup-swtpm'])
    expect(w.get('[data-test="setup-command-swtpm"]').text()).toBe('brew install swtpm')

    commands.hostInfo.mockResolvedValue(host({}))
    const ready = await mountHome()
    expect(ready.w.find('[data-test="setup"]').exists()).toBe(false)
  })

  it('points to the sidebar when there are VMs', async () => {
    commands.listVms.mockResolvedValue([vm('a'), vm('b')])
    commands.hostInfo.mockResolvedValue(host({}))
    const { w } = await mountHome()
    expect(w.get('[data-test="home-select"]').text()).toContain('2 virtual machines')
  })
})

describe('HomeView accessibility', () => {
  it('has no axe violations in the empty and setup states', async () => {
    const found: string[] = []
    const cases: [string, Partial<HostInfo_Serialize>][] = [
      ['no-vms', {}],
      ['no-qemu', { qemu_found: false, install_hint: 'brew install qemu' }],
      ['old-qemu', { version_supported: false, install_hint: 'brew upgrade qemu' }],
      ['no-firmware', { firmware: noFirmware, swtpm: null }],
    ]
    for (const [name, over] of cases) {
      commands.listVms.mockResolvedValue([])
      commands.hostInfo.mockResolvedValue(host(over))
      const { w } = await mountHome()
      document.body.appendChild(w.element)
      for (const v of await a11yViolations(w.element)) found.push(`${name}: ${v}`)
      w.unmount()
    }
    expect(found).toEqual([])
  })
})
