import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { a11yViolations } from './a11y'
import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'

const commands = vi.hoisted(() => ({
  listVms: vi.fn(),
  vmDrives: vi.fn().mockResolvedValue([]),
  updateVm: vi.fn(),
  renameVm: vi.fn(),
  setVmNotes: vi.fn(),
  addDisk: vi.fn(),
  removeDrive: vi.fn(),
  resizeDisk: vi.fn(),
  qemuCommandPreview: vi.fn(),
  hostInfo: vi.fn().mockResolvedValue(null),
  vmnetStatus: vi.fn(),
  vmnetApply: vi.fn(),
  vmnetInstallBinary: vi.fn(),
  getVmStates: vi.fn().mockResolvedValue([]),
}))
const noop = vi.hoisted(() => ({ listen: vi.fn().mockResolvedValue(() => {}) }))
const dialogOpen = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: dialogOpen }))
vi.mock('../bindings', () => ({
  commands,
  events: {
    vmState: noop,
    vmSerial: noop,
    opProgress: noop,
    libraryChanged: noop,
    vmThumbnail: noop,
    vmMedia: noop,
  },
}))

import VmSettingsPanel from '../components/settings/VmSettingsPanel.vue'
import { randomMac, tagFor, useSettingsStore } from '../stores/settings'
import { useToastsStore } from '../stores/toasts'
import { useVmsStore } from '../stores/vms'

const platform = vi.hoisted(() => ({ mac: true }))
vi.mock('../platform', async (original) => ({
  ...(await original<typeof import('../platform')>()),
  isMac: () => platform.mac,
}))

function config(name = 'Alpine') {
  return {
    schema_version: 1,
    id: 'a',
    name,
    arch: 'x86_64',
    os: 'linux',
    notes: '',
    icon: null,
    system: {
      machine: 'q35',
      cpu_model: 'max',
      cores: 2,
      memory_mib: 2048,
      firmware: 'uefi',
      accel_pref: 'auto',
      tpm: false,
      secure_boot: false,
    },
    drives: [
      { id: 'disk0', kind: 'disk', interface: 'virtio', path: 'disks/disk0.qcow2' },
      { id: 'cd0', kind: 'cdrom', interface: 'sata', path: '/Users/me/alpine.iso' },
    ],
    display: {
      device: 'virtio-vga',
      vnc: false,
      keyboard_layout: 'en-us',
      keyboard_input: 'physical',
    },
    networks: [
      {
        mode: 'user',
        nic_model: 'virtio-net-pci',
        mac: '52:54:00:12:34:56',
        port_forwards: [],
      },
    ],
    shared_dirs: [],
  }
}
const entry = (c = config()) => ({
  path: '/l/a',
  folder_name: c.name,
  error: null,
  last_used: null,
  config: c,
})

const q = (sel: string) => document.querySelector(sel) as HTMLElement
const field = (sel: string) => q(`${sel} input, ${sel} select, textarea${sel}`) as HTMLInputElement
function setValue(sel: string, value: string) {
  const el = field(sel)
  el.value = value
  el.dispatchEvent(new Event(el.tagName === 'SELECT' ? 'change' : 'input'))
  el.dispatchEvent(new Event('blur'))
}
async function openTab(label: string) {
  const tab = [...document.querySelectorAll('[role="tab"]')].find(
    (t) => t.textContent?.replace('(changed)', '').trim() === label,
  )
  ;(tab as HTMLElement).click()
  await flushPromises()
}

let pinia = createPinia()

async function mountPanel() {
  const w = mount(VmSettingsPanel, {
    props: { vmId: 'a' },
    global: { plugins: [pinia] },
    attachTo: document.body,
  })
  await flushPromises()
  return { w, store: useVmsStore() }
}

describe('settings panel', () => {
  beforeEach(() => {
    pinia = createPinia()
    setActivePinia(pinia)
    commands.listVms.mockResolvedValue([entry()])
    commands.updateVm.mockReset()
    commands.renameVm.mockReset()
    commands.hostInfo.mockResolvedValue(null)
  })
  afterEach(() => {
    document.body.innerHTML = ''
    platform.mac = true
  })

  it('on Linux offers Shared and Bridged with wired ports, worded for this computer', async () => {
    platform.mac = false
    const c = config()
    c.networks[0] = {
      ...c.networks[0]!,
      mode: 'vmnet_bridged',
      ...({ bridge_interface: 'enp3s0' } as object),
    }
    commands.listVms.mockResolvedValue([entry(c)])
    commands.vmnetStatus.mockResolvedValue({
      supported: true,
      daemons: [],
      installed_version: null,
      homebrew_binary: null,
      homebrew_version: null,
      brew: null,
      interfaces: [
        {
          device: 'enp3s0',
          name: 'Ethernet (enp3s0)',
          ipv4: '10.1.1.130',
          bridgeable: true,
          note: null,
        },
        {
          device: 'wlp2s0',
          name: 'Wi-Fi (wlp2s0)',
          ipv4: null,
          bridgeable: false,
          note: "Wi-Fi can't be bridged on Linux; use Shared",
        },
      ],
      linux: null,
    })
    await mountPanel()
    await openTab('Network')
    await flushPromises()
    const modes = [...field('[data-test="set-net-mode"]').querySelectorAll('option')].map((o) =>
      o.textContent!.trim(),
    )
    expect(modes).toEqual(['NAT', 'Shared', 'Bridged'])
    const ports = [...field('[data-test="set-bridge-interface"]').querySelectorAll('option')].map(
      (o) => o.textContent!.trim(),
    )
    expect(ports).toEqual([
      'Ethernet (enp3s0)',
      "Wi-Fi (wlp2s0) — Wi-Fi can't be bridged on Linux; use Shared",
    ])
    const setup = q('[data-test="vmnet-status"]').textContent!
    expect(setup).toContain("isn't set up on this computer")
    expect(setup).toContain("you're asked for your password")
    expect(document.querySelector('[data-test="vmnet-unsupported-card"]')).toBeNull()
  })

  it('in the Flatpak offers NAT only and explains a Bridged card', async () => {
    platform.mac = false
    commands.hostInfo.mockResolvedValue({
      resources: { cpu_count: 8, memory_mib: 16384 },
      vmnet: { shared: [], bridged: [], bridge_helper: null },
      swtpm: null,
      kvm: null,
      linux_family: null,
      flatpak: true,
      firmware: { share_dir: '/q', files: [] },
    })
    const c = config()
    c.networks[0] = {
      ...c.networks[0]!,
      mode: 'vmnet_bridged',
      ...({ bridge_interface: 'en0' } as object),
    }
    commands.listVms.mockResolvedValue([entry(c)])
    await mountPanel()
    await useVmsStore().loadHost()
    await openTab('Network')
    const modes = [...field('[data-test="set-net-mode"]').querySelectorAll('option')].map((o) =>
      o.textContent!.trim(),
    )
    expect(modes).toEqual(['NAT', 'Bridged — not available here'])
    expect(q('[data-test="vmnet-unsupported-card"]').textContent).toContain('Flatpak')
    expect(document.querySelector('[data-test="vmnet-enable"]')).toBeNull()
    expect(document.querySelector('[data-test="set-bridge-interface"]')).toBeNull()
  })

  it('has no axe violations on any tab', async () => {
    await mountPanel()
    const found: string[] = []
    const tabs = [...document.querySelectorAll<HTMLElement>('[role="tab"]')]
    for (const tab of tabs) {
      tab.click()
      await flushPromises()
      for (const v of await a11yViolations()) found.push(`${tab.textContent?.trim()}: ${v}`)
    }
    expect(found).toEqual([])
  })

  it('shows the VM and every tab in a vertical list', async () => {
    await mountPanel()
    const tabs = [...document.querySelectorAll('[role="tab"]')].map((t) => t.textContent?.trim())
    expect(tabs).toEqual([
      'General',
      'System',
      'Boot',
      'Drives',
      'Display',
      'Network',
      'Sharing',
      'Advanced',
    ])
    expect(q('[role="tablist"]').getAttribute('aria-orientation')).toBe('vertical')
  })

  it('saves changed hardware and the new name, and stays open', async () => {
    commands.updateVm.mockImplementation(async (c) => entry(c))
    commands.renameVm.mockResolvedValue(entry(config('Alpine 2')))
    await mountPanel()
    expect(q('[data-test="settings-save"]').hasAttribute('disabled')).toBe(true)

    setValue('[data-test="set-name"]', 'Alpine 2')
    await openTab('System')
    setValue('[data-test="set-cores"]', '4')
    await openTab('Drives')
    q('[data-test="eject-cd0"]').click()
    await flushPromises()
    commands.listVms.mockResolvedValue([entry(config('Alpine 2'))])
    q('[data-test="settings-save"]').click()
    await flushPromises()

    const saved = commands.updateVm.mock.calls[0]![0]
    expect(saved.system.cores).toBe(4)
    expect(saved.drives[1].path).toBeNull()
    expect(commands.renameVm).toHaveBeenCalledWith('a', 'Alpine 2')
    expect(useToastsStore().items.at(-1)?.title).toBe('Saved the settings of Alpine')
    expect(useSettingsStore().dirty).toBe(false)
    expect(q('[data-test="settings-panel"]')).not.toBeNull()
  })

  it('reverts the changes', async () => {
    await mountPanel()
    setValue('[data-test="set-name"]', 'Other')
    await flushPromises()
    q('[data-test="settings-revert"]').click()
    await flushPromises()
    expect(field('[data-test="set-name"]').value).toBe('Alpine')
    expect(q('[data-test="settings-save"]').hasAttribute('disabled')).toBe(true)
  })

  it('only renames when only the name changed', async () => {
    commands.renameVm.mockResolvedValue(entry(config('Renamed')))
    await mountPanel()
    setValue('[data-test="set-name"]', 'Renamed')
    await flushPromises()
    q('[data-test="settings-save"]').click()
    await flushPromises()
    expect(commands.updateVm).not.toHaveBeenCalled()
    expect(commands.renameVm).toHaveBeenCalledWith('a', 'Renamed')
  })

  it('shows validation errors inline', async () => {
    commands.updateVm.mockRejectedValue({ kind: 'InvalidConfig', message: 'Too many cores.' })
    await mountPanel()
    await openTab('System')
    setValue('[data-test="set-cores"]', '64')
    await flushPromises()
    q('[data-test="settings-save"]').click()
    await flushPromises()
    expect(q('[data-test="settings-error"]').textContent?.trim()).toBe('Too many cores.')
    expect(useSettingsStore().dirty).toBe(true)
  })

  it('is not dirty until something changes, on any tab', async () => {
    await mountPanel()
    for (const tab of ['System', 'Drives', 'Display', 'Network']) {
      await openTab(tab)
      expect(q('[data-test="settings-save"]').hasAttribute('disabled')).toBe(true)
    }
  })

  it('takes changes made elsewhere unless it is being edited', async () => {
    const { store } = await mountPanel()
    commands.listVms.mockResolvedValue([entry(config('From main'))])
    await store.load()
    await flushPromises()
    expect(field('[data-test="set-name"]').value).toBe('From main')

    setValue('[data-test="set-name"]', 'Mine')
    commands.listVms.mockResolvedValue([entry(config('Again'))])
    await store.load()
    await flushPromises()
    expect(field('[data-test="set-name"]').value).toBe('Mine')
  })

  it('says so when the VM is gone', async () => {
    commands.listVms.mockResolvedValue([])
    await mountPanel()
    expect(q('[data-test="settings-missing"]').textContent).toContain('no longer')
  })

  it('picks an icon and edits the notes', async () => {
    commands.updateVm.mockImplementation(async (c) => entry(c))
    await mountPanel()
    q('[data-test="icon-bsd"]').click()
    setValue('[data-test="set-notes"]', 'root / alpine')
    await flushPromises()
    q('[data-test="settings-save"]').click()
    await flushPromises()
    const saved = commands.updateVm.mock.calls[0]![0]
    expect(saved.icon).toBe('bsd')
    expect(saved.notes).toBe('root / alpine')
  })

  it('offers machine types and CPU models for the architecture', async () => {
    await mountPanel()
    await openTab('System')
    const machines = [...document.querySelectorAll('[data-test="set-machine"] option')].map((o) =>
      o.textContent?.trim(),
    )
    expect(machines).toEqual(['q35 — modern PC (PCIe)', 'pc — older PC (i440FX)'])
    const cpu = field('[data-test="set-cpu"]') as unknown as HTMLSelectElement
    // An x86 VM: `max` is its own choice, every feature.
    expect(cpu.selectedOptions[0]?.textContent).toBe('Every feature (max)')
    expect([...cpu.options].map((o) => o.textContent)).toContain('Best available')
    expect(field('[data-test="set-cores"]').getAttribute('max')).toBe('4') // no host info: 4
  })

  it('saves only the notes while the VM runs', async () => {
    commands.setVmNotes.mockImplementation(async (_id, notes) =>
      entry({ ...config(), notes } as never),
    )
    const { store } = await mountPanel()
    store.applyState({ id: 'a', state: { state: 'running' }, accel: 'tcg' } as never)
    await flushPromises()
    expect((field('[data-test="set-notes"]') as unknown as HTMLTextAreaElement).disabled).toBe(
      false,
    )
    setValue('[data-test="set-notes"]', 'busy compiling')
    await flushPromises()
    q('[data-test="settings-save"]').click()
    await flushPromises()
    expect(commands.setVmNotes).toHaveBeenCalledWith('a', 'busy compiling')
    expect(commands.updateVm).not.toHaveBeenCalled()
  })

  it('sets the keyboard input and the guest layout', async () => {
    commands.updateVm.mockImplementation(async (c) => entry(c))
    await mountPanel()
    await openTab('Display')
    const layout = field('[data-test="set-keyboard-layout"]') as unknown as HTMLSelectElement
    expect(layout.selectedOptions[0]?.textContent?.trim()).toBe('English (US)')
    const german = [...layout.options].findIndex((o) => o.textContent?.trim() === 'German')
    setValue('[data-test="set-keyboard-layout"]', String(german))
    setValue('[data-test="set-keyboard-input"]', '1')
    await flushPromises()
    expect(document.body.textContent).toContain('if the guest’s layout below has it')
    q('[data-test="settings-save"]').click()
    await flushPromises()
    const saved = commands.updateVm.mock.calls[0]![0]
    expect(saved.display.keyboard_layout).toBe('de')
    expect(saved.display.keyboard_input).toBe('characters')
  })

  it('sets the firmware and the boot order', async () => {
    commands.updateVm.mockImplementation(async (c) => entry(c))
    await mountPanel()
    await openTab('Boot')
    expect(field('[data-test="set-firmware"]').textContent).toContain('BIOS')
    const order = () =>
      [...document.querySelectorAll('[data-test="boot-order"] li')].map((li) =>
        li.getAttribute('data-test'),
      )
    expect(order()).toEqual(['boot-disk0', 'boot-cd0'])
    q('[data-test="boot-up-cd0"]').click()
    await flushPromises()
    expect(order()).toEqual(['boot-cd0', 'boot-disk0'])
    expect((q('[data-test="boot-up-cd0"]') as HTMLButtonElement).disabled).toBe(true)

    // Drag and drop does the same.
    const items = document.querySelectorAll('[data-test="boot-order"] li')
    items[0]!.dispatchEvent(new Event('dragstart'))
    items[1]!.dispatchEvent(new Event('drop'))
    await flushPromises()
    expect(order()).toEqual(['boot-disk0', 'boot-cd0'])

    setValue('[data-test="set-firmware"]', '1')
    await flushPromises()
    q('[data-test="settings-save"]').click()
    await flushPromises()
    expect(commands.updateVm.mock.calls[0]![0].system.firmware).toBe('bios')
  })

  it('turns on Secure Boot and the TPM, with hints from the host', async () => {
    commands.hostInfo.mockResolvedValue({
      resources: { cpu_count: 8, memory_mib: 16384 },
      vmnet: { shared: [], bridged: [] },
      swtpm: null,
      firmware: {
        share_dir: '/q',
        files: [
          {
            arch: 'x86_64',
            role: 'secure_code',
            file_name: 'edk2-x86_64-secure-code.fd',
            path: '/q/edk2-x86_64-secure-code.fd',
            optional: true,
          },
        ],
      },
    })
    commands.updateVm.mockImplementation(async (c) => entry(c))
    await mountPanel()
    await useVmsStore().loadHost()
    await openTab('Boot')
    const sw = (name: string) => q(`[data-test="${name}"] [role="switch"]`) as HTMLButtonElement
    expect(sw('set-secure-boot').disabled).toBe(false)
    expect(q('[data-test="secure-boot-hint"]').textContent).toContain('setup mode')
    expect(q('[data-test="tpm-hint"]').textContent).toContain('brew install swtpm')
    sw('set-secure-boot').click()
    sw('set-tpm').click()
    await flushPromises()
    // BIOS has no Secure Boot: switching turns it off.
    setValue('[data-test="set-firmware"]', '1')
    await flushPromises()
    expect(sw('set-secure-boot').getAttribute('aria-checked')).toBe('false')
    expect(sw('set-secure-boot').disabled).toBe(true)
    expect(q('[data-test="secure-boot-hint"]').textContent).toContain('Needs UEFI')
    setValue('[data-test="set-firmware"]', '0')
    await flushPromises()
    sw('set-secure-boot').click()
    await flushPromises()
    q('[data-test="settings-save"]').click()
    await flushPromises()
    const saved = commands.updateVm.mock.calls[0]![0].system
    expect([saved.secure_boot, saved.tpm]).toEqual([true, true])
  })

  it('offers no Secure Boot where the firmware lacks it', async () => {
    commands.hostInfo.mockResolvedValue({
      resources: { cpu_count: 8, memory_mib: 16384 },
      vmnet: { shared: [], bridged: [] },
      swtpm: '/opt/homebrew/bin/swtpm',
      kvm: null,
      linux_family: null,
      flatpak: false,
      firmware: { share_dir: '/q', files: [] },
    })
    await mountPanel()
    await useVmsStore().loadHost()
    await openTab('Boot')
    const sb = q('[data-test="set-secure-boot"] [role="switch"]') as HTMLButtonElement
    expect(sb.disabled).toBe(true)
    expect(q('[data-test="secure-boot-hint"]').textContent).toContain('no Secure Boot firmware')
    expect(q('[data-test="tpm-hint"]').textContent).toContain('needed by Windows 11')
  })

  it('manages CD drives in the draft', async () => {
    commands.updateVm.mockImplementation(async (c) => entry(c))
    await mountPanel()
    await openTab('Drives')
    q('[data-test="add-cd"]').click()
    await flushPromises()
    dialogOpen.mockResolvedValueOnce('/isos/debian.iso')
    q('[data-test="choose-cd1"]').click()
    await flushPromises()
    q('[data-test="remove-cd0"]').click()
    await flushPromises()
    // Disk changes wait until the draft is saved.
    expect(q('[data-test="disk-blocked"]').textContent).toContain('Save or revert')
    expect((q('[data-test="add-disk"]') as HTMLButtonElement).disabled).toBe(true)
    q('[data-test="settings-save"]').click()
    await flushPromises()
    const drives = commands.updateVm.mock.calls[0]![0].drives
    expect(drives.map((d: { id: string }) => d.id)).toEqual(['disk0', 'cd1'])
    expect(drives[1]).toMatchObject({ kind: 'cdrom', interface: 'sata', path: '/isos/debian.iso' })
  })

  it('adds, resizes and removes disks at once', async () => {
    const withDisk = config()
    withDisk.drives.push({
      id: 'disk1',
      kind: 'disk',
      interface: 'nvme',
      path: 'disks/disk1.qcow2',
    })
    commands.addDisk.mockResolvedValue(entry(withDisk))
    commands.resizeDisk.mockResolvedValue(entry(withDisk))
    commands.removeDrive.mockResolvedValue(entry())
    commands.vmDrives.mockResolvedValue([
      {
        drive_id: 'disk0',
        kind: 'disk',
        path: '/x',
        error: null,
        info: { virtual_size: 20 * 1024 ** 3 },
      },
    ])
    const { store } = await mountPanel()
    await store.load()
    await openTab('Drives')
    expect(q('[data-test="set-drive-disk0"]').textContent).toContain('20 GB')

    q('[data-test="add-disk"]').click()
    await flushPromises()
    q('[data-test="add-disk-form"] button[type="submit"]').click()
    await flushPromises()
    expect(commands.addDisk).toHaveBeenCalledWith('a', 'virtio', 32)
    expect(q('[data-test="set-drive-disk1"]')).not.toBeNull()

    q('[data-test="resize-disk0"]').click()
    await flushPromises()
    const size = q('[data-test="resize-form-disk0"] input') as HTMLInputElement
    expect(size.value).toBe('36') // 20 GB + 16
    q('[data-test="resize-form-disk0"] button[type="submit"]').click()
    await flushPromises()
    expect(commands.resizeDisk).toHaveBeenCalledWith('a', 'disk0', 36)

    q('[data-test="remove-disk1"]').click()
    await flushPromises()
    expect(document.body.textContent).toContain('disk1.qcow2 moves to the Trash')
    const confirm = [...document.querySelectorAll('button')].find(
      (b) => b.textContent?.trim() === 'Remove',
    )!
    confirm.click()
    await flushPromises()
    expect(commands.removeDrive).toHaveBeenCalledWith('a', 'disk1')
    expect(q('[data-test="set-drive-disk1"]')).toBeNull()
  })

  it('makes MAC addresses and mount tags', () => {
    expect(randomMac(() => new Uint8Array([1, 0xab, 255]))).toBe('52:54:00:01:ab:ff')
    expect(randomMac()).toMatch(/^52:54:00(:[0-9a-f]{2}){3}$/)
    expect(tagFor('/Users/me/My Projects/', [])).toBe('my-projects')
    expect(tagFor('/src', ['src', 'src-2'])).toBe('src-3')
    expect(tagFor('/', [])).toBe('share')
  })

  it('edits the network: new MAC, port forwards with inline checks', async () => {
    commands.updateVm.mockImplementation(async (c) => entry(c))
    await mountPanel()
    await openTab('Network')
    const before = q('[data-test="set-mac"]').textContent
    q('[data-test="regenerate-mac"]').click()
    await flushPromises()
    expect(q('[data-test="set-mac"]').textContent).not.toBe(before)

    q('[data-test="add-forward"]').click()
    q('[data-test="add-forward"]').click()
    await flushPromises()
    const fw = useSettingsStore().draft!.networks[0].port_forwards
    expect(fw).toEqual([
      { protocol: 'tcp', host_port: 2222, guest_port: 22 },
      { protocol: 'tcp', host_port: 2223, guest_port: 22 },
    ])
    setValue('[data-test="forward-1"] td:nth-child(2)', '2222')
    await flushPromises()
    expect(q('[data-test="forwards"]').textContent).toContain('Host port 2222 (TCP) is used twice.')
    expect(q('[data-test="settings-save"]').hasAttribute('disabled')).toBe(true)
    setValue('[data-test="forward-1"] td:nth-child(2)', '8080')
    setValue('[data-test="forward-1"] td:nth-child(3)', '80')
    await flushPromises()
    q('[data-test="settings-save"]').click()
    await flushPromises()
    const net = commands.updateVm.mock.calls[0]![0].networks[0]
    expect(net.port_forwards[1]).toEqual({ protocol: 'tcp', host_port: 8080, guest_port: 80 })
    expect(net.mac).toMatch(/^52:54:00/)
  })

  it('adds and removes network cards, each with its own MAC and forwards', async () => {
    commands.updateVm.mockImplementation(async (c) => entry(c))
    await mountPanel()
    await openTab('Network')
    expect(document.querySelectorAll('[data-test^="net-card-"]')).toHaveLength(1)
    q('[data-test="add-network"]').click()
    await flushPromises()
    const nets = useSettingsStore().draft!.networks
    expect(nets).toHaveLength(2)
    expect(nets[1].mode).toBe('user')
    expect(nets[1].mac).not.toBe(nets[0].mac)
    // The second card's first forward skips the port the first card uses.
    nets[0].port_forwards.push({ protocol: 'tcp', host_port: 2222, guest_port: 22 })
    q('[data-test="net-card-1"] [data-test="add-forward"]').click()
    await flushPromises()
    expect(nets[1].port_forwards[0].host_port).toBe(2223)
    // The same host port on two cards is refused.
    nets[1].port_forwards[0].host_port = 2222
    await flushPromises()
    expect(q('[data-test="net-card-1"]').textContent).toContain('is used twice')
    expect(q('[data-test="settings-save"]').hasAttribute('disabled')).toBe(true)
    // Bridged: no forwards, the interface field instead.
    setValue('[data-test="net-card-1"] [data-test="set-net-mode"]', '2')
    await flushPromises()
    expect(nets[1].mode).toBe('vmnet_bridged')
    expect(q('[data-test="net-card-1"] [data-test="add-forward"]')).toBeNull()
    expect(q('[data-test="net-card-1"] [data-test="set-bridge-interface"]')).not.toBeNull()
    // Removing every card leaves the VM without a network.
    q('[data-test="remove-net-1"]').click()
    q('[data-test="remove-net-0"]').click()
    await flushPromises()
    expect(useSettingsStore().draft!.networks).toEqual([])
    expect(q('[data-test="no-networks"]')).not.toBeNull()
    q('[data-test="settings-save"]').click()
    await flushPromises()
    expect(commands.updateVm.mock.calls[0]![0].networks).toEqual([])
  })

  it('offers vmnet without a switch, and sets a missing network up in place', async () => {
    const DEF = {
      name: 'default',
      gateway: '192.168.107.1',
      mask: '255.255.255.0',
      dhcp_end: '192.168.107.254',
    }
    const vmnet = (shared: string | null) => ({
      shared: shared ? [{ name: 'default', socket: shared }] : [],
      bridged: [{ interface: 'en0', socket: '/var/run/dev.jellybean.vmnet.bridged.en0' }],
    })
    commands.hostInfo.mockResolvedValue({
      resources: { cpu_count: 8, memory_mib: 16384 },
      vmnet: vmnet(null),
    })
    const status = (shared: boolean) => ({
      supported: true,
      daemons: [
        ...(shared
          ? [
              {
                label: 'dev.jellybean.vmnet.shared.default',
                interface: null,
                shared: DEF,
                socket: '/s',
                bridge: null,
                running: true,
              },
            ]
          : []),
        {
          label: 'dev.jellybean.vmnet.bridged.en0',
          interface: 'en0',
          shared: null,
          socket: '/b',
          bridge: null,
          running: true,
        },
      ],
      installed_version: '1.2.2',
      homebrew_binary: '/opt/homebrew/bin/socket_vmnet',
      homebrew_version: '1.2.2',
      brew: '/opt/homebrew/bin/brew',
      linux: null,
      interfaces: [
        { device: 'en0', name: 'Wi-Fi', ipv4: '10.0.0.2', bridgeable: true, note: null },
        { device: 'en3', name: 'Ethernet', ipv4: null, bridgeable: false, note: 'not connected' },
      ],
    })
    commands.vmnetStatus.mockResolvedValue(status(false))
    commands.vmnetApply.mockImplementation(async () => {
      commands.hostInfo.mockResolvedValue({
        resources: { cpu_count: 8, memory_mib: 16384 },
        vmnet: vmnet('/var/run/dev.jellybean.vmnet.shared.default'),
      })
      return { cancelled: false, status: status(true) }
    })
    commands.updateVm.mockImplementation(async (c) => entry(c))
    await mountPanel()
    await useVmsStore().loadHost()
    await openTab('Network')
    const modes = () =>
      [...field('[data-test="set-net-mode"]').querySelectorAll('option')].map((o) =>
        o.textContent!.trim(),
      )
    expect(q('[data-test="set-net-experimental"]')).toBeNull()
    expect(modes()).toEqual(['NAT', 'Shared (vmnet)', 'Bridged'])

    setValue('[data-test="set-net-mode"]', '1')
    await flushPromises()
    // Not set up yet: no Terminal commands, a button that sets it up; no port forwards.
    expect(q('[data-test="vmnet-status"]').textContent).not.toContain('sudo')
    expect(q('[data-test="add-forward"]')).toBeNull()
    q('[data-test="vmnet-enable"]').click()
    await flushPromises()
    // The bridged network stays; Shared is added.
    expect(commands.vmnetApply).toHaveBeenCalledWith({ shared: [DEF], bridged: ['en0'] })
    expect(q('[data-test="vmnet-status"]').textContent).toContain('Shared network is set up')
    // The card picks its shared network: default (stored as none) or an installed one.
    const shared = [...field('[data-test="set-shared-network"]').querySelectorAll('option')]
    expect(shared.map((o) => o.textContent!.trim())).toEqual(['default'])

    setValue('[data-test="set-net-mode"]', '2')
    await flushPromises()
    // A menu of the Mac's interfaces; en0 has a socket: set up.
    const options = [...field('[data-test="set-bridge-interface"]').querySelectorAll('option')]
    expect(options.map((o) => o.textContent!.trim())).toEqual([
      'Wi-Fi (en0)',
      'Ethernet (en3) — not connected',
    ])
    expect(q('[data-test="vmnet-status"]').textContent).toContain('Bridged to en0 is set up')
    q('[data-test="settings-save"]').click()
    await flushPromises()
    const net = commands.updateVm.mock.calls[0]![0].networks[0]
    expect(net.mode).toBe('vmnet_bridged')
    expect(net.bridge_interface).toBe('en0')
  })

  it('shares folders with checked tags', async () => {
    commands.updateVm.mockImplementation(async (c) => entry(c))
    await mountPanel()
    await openTab('Sharing')
    expect(document.querySelector('[data-test="mount-help"]')).toBeNull()
    dialogOpen.mockResolvedValueOnce('/Users/me/Projects')
    q('[data-test="add-share"]').click()
    await flushPromises()
    expect(q('[data-test="share-0"]').textContent).toContain('/Users/me/Projects')
    setValue('[data-test="share-0"]', 'bad tag!')
    await flushPromises()
    expect(q('[data-test="share-0"]').textContent).toContain('Use 1–31 letters')
    expect(q('[data-test="mount-0"]').textContent).toContain('valid tag first')
    setValue('[data-test="share-0"]', 'proj')
    ;(q('[data-test="share-0"] [role="switch"]') as HTMLButtonElement).click()
    await flushPromises()
    // How to mount it, for this tag, read-only.
    const mount =
      'sudo mkdir -p /mnt/proj && sudo mount -t 9p -o trans=virtio,version=9p2000.L,msize=524288,ro proj /mnt/proj'
    expect(q('[data-test="mount-0"]').textContent).toContain(mount)
    expect(q('[data-test="mount-0"]').textContent).toContain(
      'proj /mnt/proj 9p trans=virtio,version=9p2000.L,msize=524288,nofail,ro 0 0',
    )
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true })
    q('[data-test="copy-mount-0"]').click()
    await flushPromises()
    expect(writeText).toHaveBeenCalledWith(mount)
    expect(q('[data-test="copy-mount-0"]').textContent).toContain('Copied')
    q('[data-test="settings-save"]').click()
    await flushPromises()
    expect(commands.updateVm.mock.calls[0]![0].shared_dirs).toEqual([
      { host_path: '/Users/me/Projects', tag: 'proj', read_only: true },
    ])
  })

  it('previews the QEMU command for the edited settings', async () => {
    vi.useFakeTimers()
    commands.qemuCommandPreview.mockImplementation(async (c) => ({
      binary: '/opt/homebrew/bin/qemu-system-x86_64',
      args: ['-smp', String(c.system.cores), '-name', c.name],
      accel: { accel: 'tcg', native: false, reason: '' },
    }))
    try {
      await mountPanel()
      await openTab('Advanced')
      await flushPromises()
      expect(q('[data-test="preview"]').textContent).toBe(
        '/opt/homebrew/bin/qemu-system-x86_64 \\\n  -smp 2 \\\n  -name Alpine',
      )
      useSettingsStore().draft!.system.cores = 4
      await flushPromises()
      await vi.advanceTimersByTimeAsync(400)
      await flushPromises()
      expect(q('[data-test="preview"]').textContent).toContain('-smp 4')

      commands.qemuCommandPreview.mockRejectedValueOnce({
        kind: 'NotFound',
        message: 'The UEFI firmware was not found.',
      })
      q('[data-test="preview-refresh"]').click()
      await flushPromises()
      expect(q('[data-test="preview-error"]').textContent).toContain('UEFI firmware')
    } finally {
      vi.useRealTimers()
    }
  })

  it('marks changed tabs and checks the name inline', async () => {
    await mountPanel()
    expect(document.querySelectorAll('[data-test="tab-mark"]')).toHaveLength(0)
    setValue('[data-test="set-name"]', '  ')
    await openTab('Network')
    q('[data-test="regenerate-mac"]').click()
    await flushPromises()
    const marked = [...document.querySelectorAll('[role="tab"]')]
      .filter((t) => t.querySelector('[data-test="tab-mark"]'))
      .map((t) => t.firstChild?.textContent?.trim())
    expect(marked).toEqual(['General', 'Network'])
    expect(q('[data-test="settings-status"]').textContent).toContain('Unsaved changes')
    await openTab('General')
    expect(q('[data-test="set-name"]').textContent).toContain('Give the VM a name.')
    expect(q('[data-test="settings-save"]').hasAttribute('disabled')).toBe(true)
  })

  it('saves with Cmd+S', async () => {
    commands.renameVm.mockResolvedValue(entry(config('Keys')))
    await mountPanel()
    setValue('[data-test="set-name"]', 'Keys')
    await flushPromises()
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 's', metaKey: true }))
    await flushPromises()
    expect(commands.renameVm).toHaveBeenCalledWith('a', 'Keys')
  })

  it('is read-only while the VM runs', async () => {
    const { store } = await mountPanel()
    store.applyState({ id: 'a', state: { state: 'running' }, accel: 'tcg' } as never)
    await flushPromises()
    expect(q('[data-test="settings-locked"]').textContent).toContain('Alpine is running')
    expect(field('[data-test="set-name"]').disabled).toBe(true)
    expect(q('[data-test="settings-save"]').hasAttribute('disabled')).toBe(true)
  })
})
