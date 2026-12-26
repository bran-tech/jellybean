<template>
  <section v-if="net" class="card" :data-test="`net-card-${index}`">
    <header class="card__head">
      <h3 class="card__title">
        Card {{ index + 1 }}
        <span class="card__summary">{{ summary }}</span>
      </h3>
      <MIconButton
        :label="`Remove card ${index + 1}`"
        size="sm"
        :disabled="locked"
        :data-test="`remove-net-${index}`"
        @click="removeNetwork(index)"
      >
        <Trash2 />
      </MIconButton>
    </header>
    <div class="tab__grid">
      <MSelect
        v-model="net.mode"
        label="Network"
        :options="networkOptions"
        :disabled="locked"
        :hint="modeHint"
        data-test="set-net-mode"
      />
      <MSelect
        v-model="net.nic_model"
        label="Card model"
        :options="nics"
        :disabled="locked"
        hint="VirtIO is fastest; Intel cards suit guests without VirtIO drivers."
        data-test="set-nic"
      />
    </div>
    <MSelect
      v-if="supported && net.mode === 'vmnet_shared'"
      :model-value="net.shared_network || 'default'"
      label="Shared network"
      :options="sharedNetworks"
      :disabled="locked"
      hint="Add networks with their own subnet in Preferences → Network."
      data-test="set-shared-network"
      @update:model-value="setShared"
    />
    <MSelect
      v-else-if="supported && net.mode === 'vmnet_bridged' && interfaces.length"
      :model-value="net.bridge_interface ?? ''"
      label="Bridge to"
      :options="interfaces"
      :disabled="locked"
      :hint="
        mac
          ? 'The Mac network the guest joins. Only connected interfaces can be bridged.'
          : 'The wired port the guest joins. Only connected Ethernet ports can be bridged.'
      "
      data-test="set-bridge-interface"
      @update:model-value="setInterface"
    />
    <MTextInput
      v-else-if="supported && net.mode === 'vmnet_bridged'"
      :model-value="net.bridge_interface ?? ''"
      label="Bridge to interface"
      :placeholder="mac ? 'en0' : 'enp3s0'"
      :hint="
        mac
          ? 'The Mac interface to join, like en0 (Wi-Fi or Ethernet).'
          : 'The wired port to join, like enp3s0 (Ethernet only).'
      "
      :disabled="locked"
      :maxlength="15"
      data-test="set-bridge-interface"
      @update:model-value="setInterface"
    />
    <p
      v-if="!supported && vmnet"
      class="network__issue"
      role="alert"
      data-test="vmnet-unsupported-card"
    >
      {{ unsupported }} Switch this card to NAT to start the VM here.
    </p>
    <section
      v-else-if="vmnet"
      class="tab__readonly network__vmnet"
      :class="{ 'network__vmnet--missing': !vmnet.ready }"
      data-test="vmnet-status"
    >
      <span v-if="vmnet.ready" class="tab__hint">
        <template v-if="mac">
          {{ vmnet.name }} is set up: the VM connects to <code>{{ vmnet.socket }}</code>.
        </template>
        <template v-else>
          {{ vmnet.name }} is set up: the VM joins the bridge <code>{{ vmnet.socket }}</code>.
        </template>
      </span>
      <template v-else>
        <span class="tab__hint">
          The {{ vmnet.name }} network isn't set up on {{ mac ? 'this Mac' : 'this computer' }} yet,
          so the VM can't start with this card. Jellybean sets it up for you;
          {{ mac ? 'macOS asks' : "you're asked" }} for your password once.
        </span>
        <div class="network__setup">
          <MButton size="sm" :disabled="!!busy" data-test="vmnet-enable" @click="enableHere">
            {{ busy ? 'Setting up…' : `Set up ${vmnet.name}` }}
          </MButton>
          <MButton size="sm" variant="ghost" data-test="vmnet-prefs" @click="openNetworkPrefs">
            Preferences → Network
          </MButton>
        </div>
        <span v-if="netNotice" class="tab__hint">{{ netNotice }}</span>
        <span v-if="netError" class="network__issue" role="alert">{{ netError }}</span>
      </template>
    </section>
    <div class="tab__readonly">
      <span class="tab__label">MAC address</span>
      <span class="network__mac">
        <code data-test="set-mac">{{ net.mac }}</code>
        <MButton
          size="sm"
          variant="ghost"
          :disabled="locked"
          data-test="regenerate-mac"
          @click="regenerateMac(index)"
        >
          <template #icon><RefreshCw /></template>
          New address
        </MButton>
      </span>
      <span v-if="issues[`mac-${index}`]" class="network__issue" role="alert">
        {{ issues[`mac-${index}`] }}
      </span>
      <span v-else class="tab__hint">Kept stable so the guest keeps its IP address.</span>
    </div>

    <section v-if="net.mode === 'user'" class="tab__readonly">
      <h4 class="tab__label">Port forwarding</h4>
      <span class="tab__hint">
        Reach a service in the guest from {{ mac ? 'your Mac' : 'this computer' }} at
        <code>localhost:&lt;host port&gt;</code>. Forwarded ports listen on
        {{ mac ? 'this Mac' : 'this computer' }} only, never on your network.
      </span>
      <table v-if="net.port_forwards.length" class="forwards" data-test="forwards">
        <thead>
          <tr>
            <th scope="col">Protocol</th>
            <th scope="col">Host port</th>
            <th scope="col">Guest port</th>
            <th scope="col"><span class="visually-hidden">Remove</span></th>
          </tr>
        </thead>
        <tbody>
          <template v-for="(forward, i) in net.port_forwards" :key="i">
            <tr :data-test="`forward-${i}`">
              <td>
                <MSelect
                  v-model="forward.protocol"
                  :aria-label="`Protocol of forward ${i + 1}`"
                  :options="protocols"
                  :disabled="locked"
                />
              </td>
              <td>
                <MNumberInput
                  v-model="forward.host_port"
                  :aria-label="`Host port of forward ${i + 1}`"
                  :min="1"
                  :max="65535"
                  :disabled="locked"
                />
              </td>
              <td>
                <MNumberInput
                  v-model="forward.guest_port"
                  :aria-label="`Guest port of forward ${i + 1}`"
                  :min="1"
                  :max="65535"
                  :disabled="locked"
                />
              </td>
              <td>
                <MIconButton
                  :label="`Remove forward ${i + 1}`"
                  size="sm"
                  :disabled="locked"
                  @click="removeForward(index, i)"
                >
                  <Trash2 />
                </MIconButton>
              </td>
            </tr>
            <tr v-if="issues[`forward-${index}-${i}`]" class="forwards__issue">
              <td colspan="4" role="alert">{{ issues[`forward-${index}-${i}`] }}</td>
            </tr>
          </template>
        </tbody>
      </table>
      <div>
        <MButton size="sm" :disabled="locked" data-test="add-forward" @click="addForward(index)">
          <template #icon><Plus /></template>
          Add forward
        </MButton>
      </div>
    </section>
  </section>
</template>

<script lang="ts">
import { defineComponent } from 'vue'
import { mapActions, mapState } from 'pinia'
import { Plus, RefreshCw, Trash2 } from 'lucide-vue-next'
import type { NetworkConfig_Serialize } from '../../../bindings'
import { useLayoutStore } from '../../../stores/layout'
import { useNetworkStore } from '../../../stores/network'
import { useSettingsStore } from '../../../stores/settings'
import { useVmsStore } from '../../../stores/vms'
import MButton from '../../ui/MButton.vue'
import MIconButton from '../../ui/MIconButton.vue'
import MNumberInput from '../../ui/MNumberInput.vue'
import MSelect from '../../ui/MSelect.vue'
import MTextInput from '../../ui/MTextInput.vue'
import {
  cardLabel,
  interfaceOptions,
  networkHint,
  networkOptions,
  VMNET_UNSUPPORTED,
  sharedOptions,
  vmnetStatus,
  type VmnetStatus,
} from '../network'
import { nicOptions, type Option } from '../options'
import { isMac } from '../../../platform'

/** One network card of the draft: mode, model, MAC, and port forwards or the vmnet status. */
export default defineComponent({
  name: 'NetworkCardEditor',
  components: {
    MButton,
    MIconButton,
    MNumberInput,
    MSelect,
    MTextInput,
    Plus,
    RefreshCw,
    Trash2,
  },
  props: {
    /** The card's index in `draft.networks`. */
    index: { type: Number, required: true },
  },
  data() {
    return {
      /** Texts and the bridge's shape: socket_vmnet on macOS, a host bridge on Linux. */
      mac: isMac(),
      unsupported: VMNET_UNSUPPORTED,
      protocols: [
        { value: 'tcp', label: 'TCP' },
        { value: 'udp', label: 'UDP' },
      ],
    }
  },
  computed: {
    ...mapState(useSettingsStore, ['draft', 'locked', 'issues']),
    ...mapState(useVmsStore, ['hostInfo']),
    ...mapState(useNetworkStore, {
      netStatus: 'status',
      busy: 'busy',
      netError: 'error',
      netNotice: 'notice',
      sharedNames: 'sharedNames',
    }),
    /** Shared and Bridged can be set up here (everywhere but the Flatpak). */
    supported(): boolean {
      return this.mac || !this.hostInfo?.flatpak
    },
    net(): NetworkConfig_Serialize | null {
      return this.draft?.networks[this.index] ?? null
    },
    summary(): string {
      return this.net ? cardLabel(this.net) : ''
    },
    networkOptions(): Option[] {
      return networkOptions(this.supported, this.net?.mode)
    },
    modeHint(): string {
      return this.net ? networkHint(this.net.mode, this.supported) : ''
    },
    vmnet(): VmnetStatus | null {
      return this.net ? vmnetStatus(this.net, this.hostInfo?.vmnet ?? null) : null
    },
    /** Empty until Preferences → Network's status has loaded (then a text field shows). */
    interfaces(): Option[] {
      const list = this.netStatus?.interfaces ?? []
      return list.length ? interfaceOptions(list, this.net?.bridge_interface ?? null) : []
    },
    sharedNetworks(): Option[] {
      return sharedOptions(this.sharedNames, this.net?.shared_network ?? null)
    },
    nics(): Option[] {
      return this.net ? nicOptions(this.net.nic_model) : []
    },
  },
  watch: {
    /** Bridged mode starts on the first interface vmnet can bridge (usually en0, Wi-Fi). */
    'net.mode'(mode: string) {
      if (mode === 'vmnet_bridged' && this.net && !this.net.bridge_interface)
        this.net.bridge_interface =
          this.netStatus?.interfaces.find((i) => i.bridgeable)?.device ??
          this.hostInfo?.vmnet.bridged[0]?.interface ??
          'en0'
    },
  },
  mounted() {
    // The interfaces to bridge to come from Preferences → Network's status.
    if (!this.netStatus) void this.loadNetworks()
  },
  methods: {
    ...mapActions(useSettingsStore, [
      'regenerateMac',
      'addForward',
      'removeForward',
      'removeNetwork',
    ]),
    ...mapActions(useNetworkStore, { loadNetworks: 'load', enable: 'enable' }),
    /** `default` is stored as no name, so older files and new cards read the same. */
    setShared(value: string | number) {
      if (!this.net) return
      const name = String(value)
      this.net.shared_network = name === 'default' ? undefined : name
    },
    setInterface(value: string | number) {
      if (this.net) this.net.bridge_interface = String(value).trim()
    },
    /** Sets up this card's network (Homebrew install if needed, then one password dialog). */
    async enableHere() {
      if (this.vmnet) await this.enable([this.vmnet.key])
    },
    openNetworkPrefs() {
      useLayoutStore().openPrefs(true, 'network')
    },
  },
})
</script>

<style src="./tab.css" scoped></style>
<style scoped>
.card {
  display: flex;
  flex-direction: column;
  gap: var(--space-4);
  padding: var(--space-4);
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
}
.card__head {
  display: flex;
  align-items: center;
  justify-content: space-between;
}
.card__title {
  margin: 0;
  font-size: var(--text-base);
  font-weight: var(--weight-semibold, 600);
}
.card__summary {
  margin-left: var(--space-2);
  color: var(--text-muted);
  font-weight: var(--weight-regular, 400);
}
.network__issue {
  color: var(--danger);
  font-size: var(--text-sm);
}
.network__vmnet {
  padding: var(--space-3) var(--space-4);
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
}
.network__vmnet--missing {
  background: var(--warning-soft);
}
.network__setup {
  display: flex;
  align-items: flex-start;
  gap: var(--space-3);
}
.network__mac {
  display: flex;
  align-items: center;
  gap: var(--space-3);
}
.forwards {
  border-collapse: collapse;
  margin: var(--space-2) 0;
}
.forwards th {
  padding: 0 var(--space-3) var(--space-1) 0;
  color: var(--text-muted);
  font-size: var(--text-sm);
  font-weight: var(--weight-medium);
  text-align: left;
}
.forwards td {
  padding: 0 var(--space-3) var(--space-2) 0;
}
.forwards td :deep(.m-field),
.forwards td :deep(select),
.forwards td :deep(input) {
  width: 120px;
}
.forwards__issue td {
  padding-top: 0;
  color: var(--danger);
  font-size: var(--text-sm);
}
.visually-hidden {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip: rect(0 0 0 0);
}
</style>
