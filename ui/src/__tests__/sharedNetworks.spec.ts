import { describe, expect, it, vi } from 'vitest'
import { sharedOptions } from '../components/settings/network'
import {
  defaultShared,
  nextShared,
  parseIpv4,
  sameShared,
  sharedProblem,
  sharedProblems,
  subnetText,
  validSharedName,
} from '../sharedNetworks'

const platform = vi.hoisted(() => ({ mac: true }))
vi.mock('../platform', async (original) => ({
  ...(await original<typeof import('../platform')>()),
  isMac: () => platform.mac,
}))

const net = (name: string, gateway: string, mask: string, dhcp_end: string) => ({
  name,
  gateway,
  mask,
  dhcp_end,
})
const lab = net('lab', '10.20.0.1', '255.255.0.0', '10.20.0.200')

// The same cases as `subnets_are_checked` in jellybean-core's vmnet_service tests.
describe('shared networks', () => {
  it('parses addresses and names', () => {
    expect(parseIpv4('192.168.107.1')).toBe(0xc0a86b01)
    expect(parseIpv4(' 10.0.0.1 ')).toBe(0x0a000001)
    for (const bad of ['192.168.1', '1.2.3.256', '1.2.3.x', '', '1..2.3'])
      expect(parseIpv4(bad)).toBeNull()
    expect(validSharedName('lab-2')).toBe(true)
    for (const bad of ['', '-x', 'Lab', 'a b', 'abcdefghijklmnopqrstu'])
      expect(validSharedName(bad)).toBe(false)
  })

  it('checks each subnet like the backend', () => {
    expect(sharedProblem(defaultShared())).toBeNull()
    expect(sharedProblem(lab)).toBeNull()
    expect(subnetText(lab)).toBe('10.20.0.0/16')
    const cases: [ReturnType<typeof net>, string][] = [
      [net('x', '192.168.1', '255.255.255.0', '192.168.1.9'), 'not an IPv4'],
      [net('x', '8.8.8.1', '255.255.255.0', '8.8.8.9'), 'not a private'],
      [net('x', '192.168.9.1', '255.0.255.0', '192.168.9.9'), 'subnet mask'],
      [net('x', '192.168.9.1', '255.255.255.255', '192.168.9.9'), 'subnet mask'],
      [net('x', '192.168.9.0', '255.255.255.0', '192.168.9.9'), 'own or broadcast'],
      [net('x', '192.168.9.10', '255.255.255.0', '192.168.9.5'), 'DHCP range'],
      [net('x', '192.168.9.1', '255.255.255.0', '192.168.9.255'), 'DHCP range'],
      [net('x', '192.168.9.1', '255.255.255.0', '192.168.10.9'), 'DHCP range'],
      [net('Bad', '192.168.9.1', '255.255.255.0', '192.168.9.9'), 'Name'],
    ]
    for (const [spec, part] of cases) expect(sharedProblem(spec)).toContain(part)
  })

  it('flags repeated names and overlapping subnets', () => {
    expect(sharedProblems([defaultShared(), lab])).toEqual({})
    const wide = net('wide', '192.168.0.1', '255.255.0.0', '192.168.0.200')
    expect(sharedProblems([defaultShared(), wide])[1]).toContain('Overlaps "default"')
    const twin = net('lab', '10.30.0.1', '255.255.0.0', '10.30.0.9')
    expect(sharedProblems([lab, twin])[1]).toContain('Another shared network is called "lab"')
  })

  it('suggests the next free network', () => {
    expect(nextShared([])).toEqual(defaultShared())
    const second = nextShared([defaultShared()])
    expect(second).toEqual(net('net2', '192.168.108.1', '255.255.255.0', '192.168.108.254'))
    expect(nextShared([defaultShared(), second]).gateway).toBe('192.168.109.1')
    expect(
      sameShared([lab, defaultShared()], [defaultShared(), { ...lab, gateway: ' 10.20.0.1' }]),
    ).toBe(true)
  })

  it('offers default, the installed networks and the card’s choice', () => {
    expect(sharedOptions([], null)).toEqual([
      { value: 'default', label: 'default — not set up yet' },
    ])
    expect(sharedOptions(['lab', 'default'], 'gone').map((o) => o.label)).toEqual([
      'default',
      'lab',
      'gone — not set up on this Mac',
    ])
  })
})
