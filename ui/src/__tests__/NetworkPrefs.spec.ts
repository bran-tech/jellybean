import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import type { NetworkConfig_Serialize, VmnetServiceStatus_Serialize } from '../bindings'

const m = vi.hoisted(() => ({
  vmnetStatus: vi.fn(),
  vmnetApply: vi.fn(),
  vmnetUninstall: vi.fn(),
  vmnetInstallBinary: vi.fn(),
  vmnetSockets: vi.fn(),
  hostInfo: vi.fn(),
}))
vi.mock('../bindings', () => ({ commands: m, events: {} }))

import NetworkPrefs from '../components/prefs/NetworkPrefs.vue'
import NetworkSetupDialog from '../components/shell/NetworkSetupDialog.vue'
import {
  installedDesired,
  missingNetworks,
  networkRows,
  sameDesired,
  useNetworkStore,
} from '../stores/network'

const platform = vi.hoisted(() => ({ mac: true }))
vi.mock('../platform', async (original) => ({
  ...(await original<typeof import('../platform')>()),
  isMac: () => platform.mac,
}))

enableAutoUnmount(afterEach)

const wifi = { device: 'en0', name: 'Wi-Fi', ipv4: '10.1.1.120', bridgeable: true, note: null }
const eth = {
  device: 'en3',
  name: 'Ethernet Adapter (en3)',
  ipv4: null,
  bridgeable: false,
  note: 'not connected',
}

function status(over: Partial<VmnetServiceStatus_Serialize> = {}): VmnetServiceStatus_Serialize {
  return {
    supported: true,
    daemons: [],
    installed_version: null,
    homebrew_binary: '/opt/homebrew/Cellar/socket_vmnet/1.2.2/bin/socket_vmnet',
    homebrew_version: '1.2.2',
    brew: '/opt/homebrew/bin/brew',
    linux: null,
    interfaces: [wifi, eth],
    ...over,
  }
}

const DEF = {
  name: 'default',
  gateway: '192.168.107.1',
  mask: '255.255.255.0',
  dhcp_end: '192.168.107.254',
}
const LAB = { name: 'lab', gateway: '10.20.0.1', mask: '255.255.0.0', dhcp_end: '10.20.0.200' }

/** A bridged daemon for `iface`; `null` is the `default` shared network. */
const daemon = (iface: string | null, running = true) => ({
  label: iface ? `dev.jellybean.vmnet.bridged.${iface}` : 'dev.jellybean.vmnet.shared.default',
  interface: iface,
  shared: iface ? null : { ...DEF },
  socket: '/var/run/x',
  bridge: null,
  running,
})
const sharedDaemon = (spec: typeof LAB, running = true) => ({
  label: `dev.jellybean.vmnet.shared.${spec.name}`,
  interface: null,
  shared: { ...spec },
  socket: '/var/run/x',
  bridge: null,
  running,
})
const noSockets = { shared: [], bridged: [] }

const q = (sel: string) => document.querySelector(sel) as HTMLElement
const toggle = (key: string) =>
  q(`[data-test="vmnet-row-${key}"] [role="switch"]`) as HTMLButtonElement

async function mountPrefs() {
  const w = mount(NetworkPrefs, { attachTo: document.body })
  await flushPromises()
  return w
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
  m.hostInfo.mockResolvedValue({ resources: { cpu_count: 8, memory_mib: 16384 } })
})

describe('network rows', () => {
  it('lists the interfaces and bridged networks whose interface is gone', () => {
    const rows = networkRows(status({ daemons: [daemon(null), daemon('en5', false)] }))
    expect(rows.map((r) => [r.key, r.title, r.installed, r.running, r.available])).toEqual([
      ['en0', 'Bridged to Wi-Fi (en0)', false, false, true],
      ['en3', 'Bridged to Ethernet Adapter (en3)', false, false, false],
      ['en5', 'Bridged to en5', true, false, true],
    ])
    expect(rows[0].detail).toContain('10.1.1.120')
    expect(rows[1].detail).toBe('Not connected.')
  })

  it('compares wishes regardless of order', () => {
    const s = status({
      daemons: [daemon('en1'), sharedDaemon(LAB), daemon(null), daemon('en0')],
    })
    expect(installedDesired(s)).toEqual({ shared: [LAB, DEF], bridged: ['en0', 'en1'] })
    expect(sameDesired({ shared: [DEF, LAB], bridged: ['en1', 'en0'] }, installedDesired(s))).toBe(
      true,
    )
    expect(sameDesired({ shared: [DEF], bridged: ['en0', 'en1'] }, installedDesired(s))).toBe(false)
    const changed = { ...LAB, dhcp_end: '10.20.0.100' }
    expect(
      sameDesired({ shared: [DEF, changed], bridged: ['en0', 'en1'] }, installedDesired(s)),
    ).toBe(false)
  })
})

describe('Preferences → Network', () => {
  it('applies every switched network with one password dialog', async () => {
    m.vmnetStatus.mockResolvedValue(status())
    m.vmnetApply.mockImplementation(async () => ({
      cancelled: false,
      status: status({ installed_version: '1.2.2', daemons: [daemon(null), daemon('en0')] }),
    }))
    await mountPrefs()
    expect(q('[data-test="vmnet-binary"]').textContent).toContain('1.2.2 found in Homebrew')
    // An interface vmnet can't bridge can't be switched on.
    expect(toggle('en3').disabled).toBe(true)
    expect(q('[data-test="vmnet-apply"]').hasAttribute('disabled')).toBe(true)
    expect(q('[data-test="vmnet-no-shared"]')).not.toBeNull()
    q('[data-test="shared-add"]').click()
    toggle('en0').click()
    await flushPromises()
    expect(q('[data-test="vmnet-apply"]').hasAttribute('disabled')).toBe(false)
    q('[data-test="vmnet-apply"]').click()
    await flushPromises()
    expect(m.vmnetApply).toHaveBeenCalledTimes(1)
    expect(m.vmnetApply).toHaveBeenCalledWith({ shared: [DEF], bridged: ['en0'] })
    expect(q('[data-test="vmnet-shared-0"]').textContent).toContain('Running')
    // Now installed: the switches match, both run, and VM settings get fresh host info.
    expect(q('[data-test="vmnet-row-en0"]').textContent).toContain('Running')
    expect(q('[data-test="vmnet-apply"]').hasAttribute('disabled')).toBe(true)
    expect(m.hostInfo).toHaveBeenCalled()
    expect(q('[data-test="vmnet-remove"]')).not.toBeNull()
  })

  it('says so when the password dialog is cancelled', async () => {
    m.vmnetStatus.mockResolvedValue(status())
    m.vmnetApply.mockResolvedValue({ cancelled: true, status: status() })
    await mountPrefs()
    toggle('en0').click()
    await flushPromises()
    q('[data-test="vmnet-apply"]').click()
    await flushPromises()
    expect(q('[data-test="vmnet-notice"]').textContent).toContain('Cancelled')
    expect(q('[data-test="vmnet-error"]')).toBeNull()
    expect(m.hostInfo).not.toHaveBeenCalled()
  })

  it('installs socket_vmnet with Homebrew when it is missing', async () => {
    m.vmnetStatus.mockResolvedValue(status({ homebrew_binary: null, homebrew_version: null }))
    m.vmnetInstallBinary.mockResolvedValue(status())
    await mountPrefs()
    expect(toggle('en0').disabled).toBe(true)
    expect(q('[data-test="shared-add"]').hasAttribute('disabled')).toBe(true)
    q('[data-test="vmnet-install"]').click()
    await flushPromises()
    expect(m.vmnetInstallBinary).toHaveBeenCalled()
    expect(q('[data-test="vmnet-install"]')).toBeNull()
    expect(toggle('en0').disabled).toBe(false)
  })

  it('shows errors and removes everything after confirming', async () => {
    m.vmnetStatus.mockResolvedValue(status({ installed_version: '1.2.2', daemons: [daemon(null)] }))
    m.vmnetApply.mockRejectedValueOnce({ kind: 'Qemu', message: 'launchd did not start it' })
    await mountPrefs()
    toggle('en0').click()
    await flushPromises()
    q('[data-test="vmnet-apply"]').click()
    await flushPromises()
    expect(q('[data-test="vmnet-error"]').textContent).toContain('launchd did not start it')

    m.vmnetApply.mockResolvedValueOnce({ cancelled: false, status: status() })
    q('[data-test="vmnet-remove"]').click()
    await flushPromises()
    const confirm = [...document.querySelectorAll('button')].find(
      (b) => b.textContent?.trim() === 'Remove',
    )!
    confirm.click()
    await flushPromises()
    expect(m.vmnetApply).toHaveBeenLastCalledWith({ shared: [], bridged: [] })
    expect(useNetworkStore().status!.daemons).toEqual([])
  })

  it('adds, edits and removes shared networks; bad subnets block Apply', async () => {
    m.vmnetStatus.mockResolvedValue(status({ installed_version: '1.2.2', daemons: [daemon(null)] }))
    m.vmnetApply.mockResolvedValue({
      cancelled: false,
      status: status({ installed_version: '1.2.2', daemons: [daemon(null), sharedDaemon(LAB)] }),
    })
    const w = await mountPrefs()
    expect(q('[data-test="vmnet-shared-0"]').textContent).toContain('Running')
    expect(q('[data-test="vmnet-shared-0"]').textContent).toContain(
      '192.168.107.0/24, DHCP up to 192.168.107.254',
    )
    // A new one gets the next free name and /24.
    q('[data-test="shared-add"]').click()
    await flushPromises()
    const second = w.find('[data-test="vmnet-shared-1"]')
    expect(second.text()).toContain('New')
    expect((second.find('[data-test="shared-name"] input').element as HTMLInputElement).value).toBe(
      'net2',
    )
    expect(
      (second.find('[data-test="shared-gateway"] input').element as HTMLInputElement).value,
    ).toBe('192.168.108.1')
    // Overlapping the default network: explained, and Apply stays off.
    await second.find('[data-test="shared-gateway"] input').setValue('192.168.107.50')
    await second.find('[data-test="shared-dhcp-end"] input').setValue('192.168.107.200')
    expect(q('[data-test="shared-issue-1"]').textContent).toContain('Overlaps "default"')
    expect(q('[data-test="vmnet-apply"]').hasAttribute('disabled')).toBe(true)
    await second.find('[data-test="shared-dhcp-end"] input').setValue('nope')
    await second.find('[data-test="shared-gateway"] input').setValue('10.20.0.1')
    expect(q('[data-test="shared-issue-1"]').textContent).toContain('not an IPv4 address')
    await second.find('[data-test="shared-name"] input').setValue('lab')
    await second.find('[data-test="shared-mask"] input').setValue('255.255.0.0')
    await second.find('[data-test="shared-dhcp-end"] input').setValue(' 10.20.0.200 ')
    expect(q('[data-test="shared-issue-1"]')).toBeNull()
    q('[data-test="vmnet-apply"]').click()
    await flushPromises()
    expect(m.vmnetApply).toHaveBeenLastCalledWith({ shared: [DEF, LAB], bridged: [] })
    // Removing one is a change too.
    q('[data-test="shared-remove-0"]').click()
    await flushPromises()
    expect(q('[data-test="vmnet-apply"]').hasAttribute('disabled')).toBe(false)
    q('[data-test="vmnet-revert"]').click()
    await flushPromises()
    expect(w.findAll('[data-test^="vmnet-shared-"]')).toHaveLength(2)
  })

  it('explains NAT, Shared and Bridged in the help tooltip', async () => {
    m.vmnetStatus.mockResolvedValue(status())
    await mountPrefs()
    expect(q('[data-test="vmnet-help-text"]')).toBeNull()
    q('[data-test="vmnet-help"]').dispatchEvent(new FocusEvent('focusin', { bubbles: true }))
    await new Promise((r) => setTimeout(r, 200))
    await flushPromises()
    const text = q('[data-test="vmnet-help-text"]').textContent!
    for (const word of ['NAT', 'Shared', 'Bridged', 'from your router', 'Which one?'])
      expect(text).toContain(word)
  })

  it('explains that vmnet needs macOS', async () => {
    m.vmnetStatus.mockResolvedValue(status({ supported: false }))
    await mountPrefs()
    expect(q('[data-test="vmnet-unsupported"]')).not.toBeNull()
    expect(q('[data-test="vmnet-rows"]')).toBeNull()
  })
})

const card = (
  mode: 'user' | 'vmnet_shared' | 'vmnet_bridged',
  iface?: string,
): NetworkConfig_Serialize => ({
  mode,
  nic_model: 'virtio-net-pci',
  mac: '52:54:00:00:00:01',
  port_forwards: [],
  bridge_interface: mode === 'vmnet_bridged' ? iface : undefined,
  shared_network: mode === 'vmnet_shared' ? iface : undefined,
})

describe('setting networks up before a start', () => {
  it('finds the networks a VM needs that have no socket', () => {
    const info = {
      shared: [{ name: 'lab', socket: '/l' }],
      bridged: [{ interface: 'en0', socket: '/s' }],
    }
    expect(
      missingNetworks(
        [
          card('user'),
          card('vmnet_bridged', 'en0'),
          card('vmnet_shared'),
          card('vmnet_shared', 'default'),
          card('vmnet_shared', 'lab'),
          card('vmnet_shared', 'other'),
        ],
        info,
      ),
    ).toEqual([
      { key: 'shared:default', title: 'Shared network' },
      { key: 'shared:other', title: 'Shared network other' },
    ])
    expect(missingNetworks([card('vmnet_bridged', 'en1')], info)).toEqual([
      { key: 'en1', title: 'Bridged to en1' },
    ])
  })

  it('off macOS never asks: the start itself explains', async () => {
    platform.mac = false
    try {
      mount(NetworkSetupDialog, { attachTo: document.body })
      const go = useNetworkStore().ensureFor('Debian', [card('vmnet_shared')])
      await flushPromises()
      expect(q('[data-test="network-setup"]')).toBeNull()
      expect(await go).toBe(true)
      expect(m.vmnetSockets).not.toHaveBeenCalled()
    } finally {
      platform.mac = true
    }
  })

  it('asks, sets them up with one password, then lets the start go on', async () => {
    m.vmnetSockets.mockResolvedValue(noSockets)
    m.vmnetStatus.mockResolvedValue(status())
    m.vmnetApply.mockResolvedValue({
      cancelled: false,
      status: status({ installed_version: '1.2.2', daemons: [daemon(null), daemon('en0')] }),
    })
    mount(NetworkSetupDialog, { attachTo: document.body })
    const store = useNetworkStore()
    const go = store.ensureFor('Debian', [card('vmnet_shared'), card('vmnet_bridged', 'en0')])
    await flushPromises()
    expect(q('[data-test="network-setup"]').textContent).toContain('Debian uses networks')
    expect(q('[data-test="network-setup"]').textContent).toContain('Bridged to en0')
    q('[data-test="network-setup-confirm"]').click()
    await flushPromises()
    expect(m.vmnetApply).toHaveBeenCalledWith({ shared: [DEF], bridged: ['en0'] })
    expect(await go).toBe(true)
    expect(q('[data-test="network-setup"]')).toBeNull()
  })

  it('stays open when the password dialog is cancelled; Cancel stops the start', async () => {
    m.vmnetSockets.mockResolvedValue(noSockets)
    m.vmnetStatus.mockResolvedValue(status())
    m.vmnetApply.mockResolvedValue({ cancelled: true, status: status() })
    mount(NetworkSetupDialog, { attachTo: document.body })
    const go = useNetworkStore().ensureFor('Debian', [card('vmnet_shared')])
    await flushPromises()
    q('[data-test="network-setup-confirm"]').click()
    await flushPromises()
    expect(q('[data-test="network-setup-notice"]').textContent).toContain('Cancelled')
    const cancel = [...document.querySelectorAll('button')].find(
      (b) => b.textContent?.trim() === 'Cancel',
    )!
    cancel.click()
    expect(await go).toBe(false)
  })

  it('asks nothing when the networks are there or the VM has none', async () => {
    m.vmnetSockets.mockResolvedValue({ shared: [{ name: 'default', socket: '/s' }], bridged: [] })
    const store = useNetworkStore()
    expect(await store.ensureFor('A', [card('user')])).toBe(true)
    expect(m.vmnetSockets).not.toHaveBeenCalled()
    expect(await store.ensureFor('A', [card('vmnet_shared')])).toBe(true)
    expect(store.setup).toBeNull()
  })

  it('cannot invent a named shared network: it points to Preferences', async () => {
    m.vmnetSockets.mockResolvedValue(noSockets)
    m.vmnetStatus.mockResolvedValue(status())
    mount(NetworkSetupDialog, { attachTo: document.body })
    const go = useNetworkStore().ensureFor('Debian', [card('vmnet_shared', 'lab')])
    await flushPromises()
    q('[data-test="network-setup-confirm"]').click()
    await flushPromises()
    expect(m.vmnetApply).not.toHaveBeenCalled()
    expect(q('[data-test="network-setup"]').textContent).toContain('Preferences → Network')
    useNetworkStore().cancelSetup()
    expect(await go).toBe(false)
  })
})
