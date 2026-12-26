import { describe, expect, it, vi } from 'vitest'
import type { NetworkConfig_Serialize } from '../bindings'
import {
  cardLabel,
  defaultNicModel,
  interfaceOptions,
  networkOptions,
  networkHint,
  vmnetStatus,
} from '../components/settings/network'

const platform = vi.hoisted(() => ({ mac: true }))
vi.mock('../platform', async (original) => ({
  ...(await original<typeof import('../platform')>()),
  isMac: () => platform.mac,
}))

const net = (over: Partial<NetworkConfig_Serialize>): NetworkConfig_Serialize => ({
  mode: 'user',
  nic_model: 'virtio-net-pci',
  mac: '52:54:00:00:00:01',
  port_forwards: [],
  ...over,
})

describe('network options', () => {
  it('offers every mode on macOS, vmnet included', () => {
    expect(networkOptions(true).map((x) => x.value)).toEqual([
      'user',
      'vmnet_shared',
      'vmnet_bridged',
    ])
  })

  it('offers every mode on Linux too, with Linux wording', () => {
    expect(networkOptions(true, undefined, false)).toEqual([
      { value: 'user', label: 'NAT' },
      { value: 'vmnet_shared', label: 'Shared' },
      { value: 'vmnet_bridged', label: 'Bridged' },
    ])
    expect(networkHint('user', true, false)).toContain('through this computer')
    expect(networkHint('vmnet_bridged', true, false)).toContain('wired network')
    expect(networkHint('vmnet_shared', true, true)).toContain('your Mac can reach')
  })

  it('offers only NAT where they cannot be set up (Flatpak), keeping a mode a card has', () => {
    expect(networkOptions(false).map((x) => x.value)).toEqual(['user'])
    expect(networkOptions(false, 'vmnet_bridged')).toEqual([
      { value: 'user', label: 'NAT' },
      { value: 'vmnet_bridged', label: 'Bridged — not available here' },
    ])
    expect(networkHint('vmnet_shared', false)).toContain('from the Flatpak')
  })

  it('names Linux bridges like jellybean-core', () => {
    const info = { shared: [], bridged: [], bridge_helper: null }
    expect(vmnetStatus(net({ mode: 'vmnet_shared' }), info, false)?.socket).toBe('jb-default')
    expect(
      vmnetStatus(net({ mode: 'vmnet_bridged', bridge_interface: 'enx0050b6aabbcc' }), info, false)
        ?.socket,
    ).toBe('jbbr-50b6aabbcc')
  })

  it('labels a card in one line', () => {
    expect(cardLabel(net({}))).toBe('NAT')
    expect(cardLabel(net({ mode: 'vmnet_shared' }))).toBe('Shared (vmnet)')
    expect(cardLabel(net({ mode: 'vmnet_shared', shared_network: 'lab' }))).toBe('Shared (lab)')
    expect(cardLabel(net({ mode: 'vmnet_bridged', bridge_interface: 'en0' }))).toBe('Bridged (en0)')
    expect(defaultNicModel('x86_64', 'windows')).toBe('e1000e')
    expect(defaultNicModel('aarch64', 'windows')).toBe('virtio-net-pci')
  })

  it('reports whether the network a vmnet card needs is set up', () => {
    expect(vmnetStatus(net({}), null)).toBeNull()
    const missing = vmnetStatus(net({ mode: 'vmnet_shared' }), { shared: [], bridged: [] })!
    expect(missing).toEqual({
      ready: false,
      socket: '/var/run/dev.jellybean.vmnet.shared.default',
      key: 'shared:default',
      name: 'Shared network',
    })
    const sockets = {
      shared: [
        { name: 'default', socket: '/usr/local/var/run/socket_vmnet' },
        { name: 'lab', socket: '/var/run/dev.jellybean.vmnet.shared.lab' },
      ],
      bridged: [],
    }
    const ready = vmnetStatus(net({ mode: 'vmnet_shared' }), sockets)!
    expect(ready.ready).toBe(true)
    expect(ready.socket).toBe('/usr/local/var/run/socket_vmnet')
    const lab = vmnetStatus(net({ mode: 'vmnet_shared', shared_network: 'lab' }), sockets)!
    expect(lab).toEqual({
      ready: true,
      socket: '/var/run/dev.jellybean.vmnet.shared.lab',
      key: 'shared:lab',
      name: 'Shared network lab',
    })
    expect(vmnetStatus(net({ mode: 'vmnet_shared', shared_network: 'x' }), sockets)!.ready).toBe(
      false,
    )
    const info = { shared: [], bridged: [{ interface: 'en0', socket: '/x/en0' }] }
    const en1 = vmnetStatus(net({ mode: 'vmnet_bridged', bridge_interface: 'en1' }), info)!
    expect(en1).toEqual({
      ready: false,
      socket: '/var/run/dev.jellybean.vmnet.bridged.en1',
      key: 'en1',
      name: 'Bridged to en1',
    })
    expect(vmnetStatus(net({ mode: 'vmnet_bridged', bridge_interface: 'en0' }), info)!.ready).toBe(
      true,
    )
  })

  it('offers the interfaces to bridge to, keeping the current one', () => {
    const list = [
      { device: 'en0', name: 'Wi-Fi', ipv4: '10.0.0.2', bridgeable: true, note: null },
      {
        device: 'en3',
        name: 'Ethernet Adapter (en3)',
        ipv4: null,
        bridgeable: false,
        note: 'not connected',
      },
    ]
    expect(interfaceOptions(list, 'en0')).toEqual([
      { value: 'en0', label: 'Wi-Fi (en0)' },
      { value: 'en3', label: 'Ethernet Adapter (en3) — not connected' },
    ])
    expect(interfaceOptions(list, 'en7').at(-1)).toEqual({
      value: 'en7',
      label: 'en7 — not on this Mac now',
    })
  })
})
