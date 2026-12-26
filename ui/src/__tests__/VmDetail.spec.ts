import { afterEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'

const commands = vi.hoisted(() => ({
  listVms: vi.fn(),
  vmDrives: vi.fn().mockResolvedValue([]),
  startVm: vi.fn().mockResolvedValue(null),
  shutdownVm: vi.fn(),
  pauseVm: vi.fn().mockResolvedValue(null),
  resumeVm: vi.fn().mockResolvedValue(null),
  resetVm: vi.fn().mockResolvedValue(null),
  updateVm: vi.fn(),
  killVm: vi.fn().mockResolvedValue(null),
  openVmLog: vi.fn().mockResolvedValue(null),
  serialTail: vi.fn().mockResolvedValue(null),
  serialUntail: vi.fn().mockResolvedValue(null),
  vmLogs: vi
    .fn()
    .mockResolvedValue([
      { name: 'qemu-20261223-100000.log', started: '2026-12-23T10:00:00Z', size: 9 },
    ]),
  readVmLog: vi.fn().mockResolvedValue({
    text: '# Started\nqemu: warning: x\nok\n',
    truncated: false,
  }),
  hostInfo: vi.fn().mockResolvedValue({
    host_arch: 'aarch64',
    guests: [{ arch: 'x86_64', binary: '/q', accelerators: ['tcg'], native: false }],
  }),
}))
const serialListen = vi.hoisted(() => vi.fn().mockResolvedValue(() => {}))
vi.mock('../bindings', () => ({ commands, events: { vmSerial: { listen: serialListen } } }))
vi.mock('../platform', async (original) => ({
  ...(await original<typeof import('../platform')>()),
  isMac: () => true,
}))

import VmHero from '../components/detail/VmHero.vue'
import VmSpecGrid from '../components/detail/VmSpecGrid.vue'
import VmDetailView from '../views/VmDetailView.vue'
import { useVmsStore } from '../stores/vms'
import { useToastsStore } from '../stores/toasts'
import { a11yViolations } from './a11y'
import { useSettingsStore } from '../stores/settings'
import { useLayoutStore } from '../stores/layout'

describe('VmHero', () => {
  const base = { name: 'Alpine', arch: 'aarch64' as const, os: 'linux' as const }

  it('shows a play button when stopped and a stop button when running', async () => {
    const stopped = mount(VmHero, { props: { ...base, state: 'stopped' } })
    expect(stopped.get('[data-test="hero-power"]').attributes('aria-label')).toBe('Start Alpine')
    expect(stopped.get('[data-test="hero-terminal"]').text()).toContain('stopped')
    expect(stopped.find('[data-test="hero-force-stop"]').exists()).toBe(false)
    expect(stopped.classes()).toContain('hero--arm')
    await stopped.get('[data-test="hero-power"]').trigger('click')
    expect(stopped.emitted('start')).toHaveLength(1)
    // Settings is a tab and a toolbar button, not a hero action.
    expect(stopped.find('[data-test="hero-settings"]').exists()).toBe(false)

    const running = mount(VmHero, { props: { ...base, state: 'running', detail: 'Native · HVF' } })
    const power = running.get('[data-test="hero-power"]')
    expect(power.attributes('aria-label')).toBe('Shut down Alpine')
    expect(running.get('[data-test="hero-terminal"]').text()).toContain('native · hvf')
    expect(running.get('[data-test="hero-terminal"]').text()).toContain('> running · native · hvf')
    expect(running.get('[data-test="hero-terminal"]').text()).toContain('// qemu-system-aarch64')
    expect(running.find('[data-test="live-path"]').exists()).toBe(true)
    expect(stopped.find('[data-test="live-path"]').exists()).toBe(false)
    await power.trigger('click')
    await running.get('[data-test="hero-pause"]').trigger('click')
    await running.get('[data-test="hero-reset"]').trigger('click')
    await running.get('[data-test="hero-force-stop"]').trigger('click')
    expect(running.find('[data-test="hero-settings"]').exists()).toBe(false)
    expect(Object.keys(running.emitted())).toEqual(
      expect.arrayContaining(['stop', 'pause', 'reset', 'force-stop']),
    )
  })

  it('disables the power button while starting and offers Resume when paused', () => {
    const starting = mount(VmHero, { props: { ...base, state: 'starting' } })
    expect(starting.get('[data-test="hero-power"]').attributes('disabled')).toBeDefined()
    expect(starting.find('.hero__spinner').exists()).toBe(true)
    const paused = mount(VmHero, { props: { ...base, state: 'paused', forceStopSuggested: true } })
    expect(paused.find('[data-test="hero-resume"]').exists()).toBe(true)
    expect(paused.find('[data-test="hero-pause"]').exists()).toBe(false)
    expect(paused.get('[data-test="hero-force-stop"]').classes()).toContain('m-button--danger')
  })
})

function cfg(id: string, name: string) {
  return {
    path: `/l/${id}`,
    folder_name: name,
    error: null,
    last_used: null,
    config: {
      id,
      name,
      arch: 'x86_64',
      os: 'linux',
      icon: null,
      notes: '',
      drives: [
        { id: 'disk0', kind: 'disk', interface: 'virtio', path: 'disks/disk0.qcow2' },
        { id: 'cd0', kind: 'cdrom', interface: 'sata', path: '/Users/me/alpine.iso' },
      ],
      system: {
        machine: 'q35',
        cpu_model: 'max',
        cores: 2,
        memory_mib: 2048,
        firmware: 'uefi',
        accel_pref: 'auto',
      },
      networks: [{ mode: 'user', nic_model: 'virtio-net-pci', mac: '', port_forwards: [] }],
      display: { device: 'virtio-vga', vnc: false },
      shared_dirs: [],
    },
  }
}

async function mountDetail(id = 'a') {
  const pinia = createPinia()
  setActivePinia(pinia)
  commands.listVms.mockResolvedValue([cfg('a', 'Debian')])
  await useVmsStore().ensureLoaded()
  const w = mount(VmDetailView, {
    props: { id },
    global: { plugins: [pinia] },
    attachTo: document.body,
  })
  await flushPromises()
  return w
}

describe('VmDetailView', () => {
  afterEach(() => {
    document.body.innerHTML = ''
  })

  it('starts the VM from the hero and reports failures as toasts', async () => {
    const w = await mountDetail()
    await w.get('[data-test="hero-power"]').trigger('click')
    expect(commands.startVm).toHaveBeenCalledWith('a')
    await flushPromises()
    commands.startVm.mockRejectedValueOnce({ kind: 'Busy', message: 'already running' })
    await w.get('[data-test="hero-power"]').trigger('click')
    await flushPromises()
    expect(useToastsStore().items[0]).toMatchObject({
      kind: 'warning',
      title: 'Could not start Debian',
      tag: 'Busy',
    })
    w.unmount()
  })

  it('suggests force stop after a shutdown timeout and asks before force stopping', async () => {
    const w = await mountDetail()
    useVmsStore().applyState({
      id: 'a',
      state: { state: 'running' },
      accel: { accel: 'tcg', native: false, reason: 'x86 on ARM' },
    })
    await flushPromises()
    expect(w.get('[data-test="hero-terminal"]').text()).toContain('emulated · tcg')
    commands.shutdownVm.mockResolvedValueOnce('timed_out')
    await w.get('[data-test="hero-power"]').trigger('click')
    await flushPromises()
    expect(w.get('[data-test="hero-force-stop"]').classes()).toContain('m-button--danger')
    expect(useToastsStore().items[0]?.kind).toBe('warning')

    await w.get('[data-test="hero-force-stop"]').trigger('click')
    const confirm = Array.from(document.querySelectorAll('.m-dialog__footer button')).find((b) =>
      b.textContent?.includes('Force Stop'),
    ) as HTMLButtonElement
    confirm.click()
    await flushPromises()
    expect(commands.killVm).toHaveBeenCalledWith('a')
    w.unmount()
  })

  it('shows the spec grid with a predicted Emulated badge for x86 on ARM', async () => {
    commands.vmDrives.mockResolvedValueOnce([
      {
        drive_id: 'disk0',
        kind: 'disk',
        path: '/l/a/disks/disk0.qcow2',
        error: null,
        info: {
          format: 'qcow2',
          virtual_size: 21474836480,
          actual_size: 1073741824,
          backing_file: null,
          backing_format: null,
        },
      },
    ])
    const w = await mountDetail()
    const grid = w.getComponent(VmSpecGrid)
    expect(grid.get('[data-test="speed-badge"]').text()).toBe('Emulated')
    expect(grid.get('[data-test="speed-badge"]').classes()).toContain('m-badge--warning')
    expect(grid.get('[data-test="spec-cpu"]').text()).toContain('2 cores')
    expect(grid.get('[data-test="spec-memory"]').text()).toBe('2 GB')
    expect(grid.get('[data-test="spec-network"]').text()).toBe('NAT')
    expect(grid.get('[data-test="spec-firmware"]').text()).toBe('UEFI')
    const drives = grid.get('[data-test="spec-drives"]').text()
    expect(drives).toContain('disk0.qcow2')
    expect(drives).toContain('20 GB · VirtIO · 1 GB used')
    expect(drives).toContain('alpine.iso')
    expect(drives).toContain('CD · SATA')
    w.unmount()
  })

  it('lists the port forwards with an SSH hint', async () => {
    const w = await mountDetail()
    const store = useVmsStore()
    const config = store.entryOf('a')!.config!
    config.networks[0].port_forwards = [
      { protocol: 'tcp', host_port: 2222, guest_port: 22 },
      { protocol: 'udp', host_port: 5353, guest_port: 53 },
    ]
    await flushPromises()
    const items = w.getComponent(VmSpecGrid).findAll('[data-test="spec-forwards"] li')
    expect(items.map((i) => i.text())).toEqual(['localhost:2222 → 22TCP', 'localhost:5353 → 53UDP'])
    expect(items[0].attributes('title')).toBe('ssh -p 2222 <user>@localhost')
    expect(w.find('[data-test="spec-network"]').text()).toContain('NAT')
    // A second card shows up too; forwards only work on NAT cards.
    config.networks.push({
      mode: 'vmnet_bridged',
      nic_model: 'virtio-net-pci',
      mac: '52:54:00:00:00:09',
      port_forwards: [],
      bridge_interface: 'en0',
    })
    config.networks[0].mode = 'vmnet_shared'
    await flushPromises()
    expect(w.find('[data-test="spec-network"]').text()).toContain('Shared (vmnet), Bridged (en0)')
    expect(w.find('[data-test="spec-forwards"]').exists()).toBe(false)
    config.networks = []
    await flushPromises()
    expect(w.find('[data-test="spec-network"]').text()).toBe('None')
    w.unmount()
  })

  it('shows the disc that is in the CD drive while the VM runs', async () => {
    const w = await mountDetail()
    const store = useVmsStore()
    store.applyState({ id: 'a', state: { state: 'running' }, accel: null })
    store.applyMedia('a', [{ drive_id: 'cd0', path: '/isos/debian.iso', tray_open: false }])
    await flushPromises()
    const drives = () => w.getComponent(VmSpecGrid).get('[data-test="spec-drives"]').text()
    expect(drives()).toContain('debian.iso')
    expect(drives()).not.toContain('alpine.iso')
    store.applyMedia('a', [{ drive_id: 'cd0', path: null, tray_open: true }])
    await flushPromises()
    expect(drives()).toContain('Tray open')
    store.applyMedia('a', [{ drive_id: 'cd0', path: '/isos/debian.iso', tray_open: true }])
    await flushPromises()
    expect(drives()).toContain('CD · SATA · tray open')
    w.unmount()
  })

  it('shows the crash panel with exit code and log, and opens the full log', async () => {
    const w = await mountDetail()
    expect(w.find('[data-test="crash-panel"]').exists()).toBe(false)
    useVmsStore().applyState({
      id: 'a',
      state: { state: 'crashed', code: 1, last_log_lines: ['qemu: bad drive', 'bye'] },
      accel: null,
    })
    await flushPromises()
    expect(w.get('[data-test="crash-summary"]').text()).toContain('exit code 1')
    expect(w.get('[data-test="crash-log"]').text()).toBe('qemu: bad drive\nbye')
    await w.get('[data-test="crash-open-log"]').trigger('click')
    expect(commands.openVmLog).toHaveBeenCalledWith('a')

    useVmsStore().applyState({
      id: 'a',
      state: { state: 'crashed', code: null, last_log_lines: [] },
      accel: null,
    })
    await flushPromises()
    expect(w.get('[data-test="crash-summary"]').text()).toContain('killed by a signal')

    useVmsStore().applyState({ id: 'a', state: { state: 'starting' }, accel: null })
    await flushPromises()
    expect(w.find('[data-test="crash-panel"]').exists()).toBe(false)
    w.unmount()
  })

  it('tails the serial log only while the Serial tab is open', async () => {
    const w = await mountDetail()
    expect(commands.serialTail).not.toHaveBeenCalled()
    const serialTab = w.findAll('[role="tab"]').find((t) => t.text() === 'Serial')!
    await serialTab.trigger('click')
    await flushPromises()
    expect(commands.serialTail).toHaveBeenCalledWith('a')
    expect(w.find('[data-test="serial-close"]').exists()).toBe(false)
    const overviewTab = w.findAll('[role="tab"]').find((t) => t.text() === 'Overview')!
    await overviewTab.trigger('click')
    await flushPromises()
    expect(commands.serialUntail).toHaveBeenCalledWith('a')
    w.unmount()
  })

  it('has no axe violations on any tab', async () => {
    await mountDetail()
    const found: string[] = []
    const tabs = [
      ...document.querySelectorAll<HTMLElement>('[aria-label="VM sections"] [role="tab"]'),
    ]
    for (const tab of tabs) {
      tab.click()
      await flushPromises()
      for (const v of await a11yViolations()) found.push(`${tab.textContent?.trim()}: ${v}`)
    }
    expect(found).toEqual([])
  })

  it('has the settings as a tab between Overview and Snapshots', async () => {
    const w = await mountDetail()
    const tabs = () => [...document.querySelectorAll('[aria-label="VM sections"] [role="tab"]')]
    expect(tabs().map((t) => t.textContent?.trim())).toEqual([
      'Overview',
      'Settings',
      'Snapshots',
      'Serial',
      'Screen',
      'Logs',
    ])
    ;(tabs()[1] as HTMLElement).click()
    await flushPromises()
    expect(useLayoutStore().detailTab).toBe('settings')
    expect(w.find('[data-test="settings-panel"]').exists()).toBe(true)
    expect(useSettingsStore().vmId).toBe('a')

    // The draft survives a visit to another tab, and the tab stays marked.
    useSettingsStore().draft!.system.cores = 1
    await flushPromises()
    useLayoutStore().setDetailTab('overview')
    await flushPromises()
    expect(w.find('[data-test="settings-panel"]').exists()).toBe(false)
    expect(tabs()[1]!.querySelector('[data-test="tab-mark"]')).not.toBeNull()
    useLayoutStore().setDetailTab('settings')
    await flushPromises()
    expect(useSettingsStore().draft!.system.cores).toBe(1)
    w.unmount()
  })

  it('asks about unsaved settings before going to another page', async () => {
    const w = await mountDetail()
    type Hook = (this: unknown) => boolean | Promise<boolean>
    const guard = (VmDetailView as unknown as { beforeRouteUpdate: Hook }).beforeRouteUpdate
    useLayoutStore().setDetailTab('settings')
    await flushPromises()
    // Nothing changed: go.
    expect(guard.call(w.vm)).toBe(true)

    useSettingsStore().draft!.system.cores = 1
    await flushPromises()
    let answer = guard.call(w.vm) as Promise<boolean>
    await flushPromises()
    expect(document.body.textContent).toContain('Save your changes?')
    ;(document.querySelector('[data-test="leave-cancel"]') as HTMLElement).click()
    expect(await answer).toBe(false)
    expect(useSettingsStore().dirty).toBe(true)

    commands.updateVm.mockImplementation(async (c) => ({ ...cfg('a', 'Debian'), config: c }))
    answer = guard.call(w.vm) as Promise<boolean>
    await flushPromises()
    ;(document.querySelector('[data-test="leave-save"]') as HTMLElement).click()
    expect(await answer).toBe(true)
    expect(commands.updateVm.mock.calls.at(-1)![0].system.cores).toBe(1)

    useSettingsStore().draft!.system.cores = 2
    answer = guard.call(w.vm) as Promise<boolean>
    await flushPromises()
    ;(document.querySelector('[data-test="leave-discard"]') as HTMLElement).click()
    expect(await answer).toBe(true)
    expect(useSettingsStore().dirty).toBe(false)
    w.unmount()
  })

  it('says so when the VM does not exist', async () => {
    const w = await mountDetail('nope')
    expect(w.text()).toContain('VM not found')
    w.unmount()
  })
})
