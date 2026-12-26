<template>
  <div
    class="console"
    :class="[
      `console--${archTone}`,
      { 'console--fullscreen': fullscreen, 'console--bar-shown': barShown },
    ]"
    data-test="console-window"
    @mousemove.capture="onPointer"
  >
    <header
      class="console__titlebar"
      :class="{ 'console__titlebar--mac': mac }"
      data-tauri-drag-region
      @mouseleave="barShown = false"
    >
      <OsIcon v-if="config" :os="config.os" :icon="config.icon" :size="20" />
      <span class="console__name" data-tauri-drag-region data-test="console-name">
        {{ config?.name ?? 'VM' }}
      </span>
      <span class="console__arch" data-tauri-drag-region>{{ archShort }}</span>
      <span class="console__state" data-tauri-drag-region data-test="console-state">
        {{ stateText }}
      </span>
      <div class="console__tabs" role="tablist" aria-label="Console view">
        <button
          v-for="tab in tabs"
          :key="tab.id"
          type="button"
          role="tab"
          class="console__tab"
          :class="{ 'console__tab--active': view === tab.id }"
          :aria-selected="view === tab.id"
          :data-test="`tab-${tab.id}`"
          @click="showView(tab.id)"
        >
          {{ tab.label }}
        </button>
      </div>
      <span class="console__spacer" data-tauri-drag-region />
      <ConsoleToolbar
        v-if="config"
        :vm-id="vmId"
        :name="config.name"
        :state="runState"
        :screen="screenConnected"
        :captured="captured"
        :resolution="screenConnected ? resolution : ''"
        :cds="cdDrivesOf(vmId)"
        @ctrl-alt-del="sendCtrlAltDel"
        @capture="captureMouse"
        @send-keys="sendKeys"
        @type-clipboard="typeClipboard"
      />
    </header>

    <main class="console__screen">
      <p v-if="!loaded" class="console__message">Loading…</p>
      <p v-else-if="!config" class="console__message" data-test="console-missing">
        This VM is no longer in the library.
      </p>
      <div v-else-if="!active" class="console__message" data-test="console-stopped">
        <p>{{ config.name }} is {{ stateText.toLowerCase() }}.</p>
        <MButton variant="primary" data-test="console-start" @click="start">Start</MButton>
      </div>
      <template v-else>
        <div v-show="view === 'screen'" class="console__pane" data-test="pane-screen">
          <p v-if="!config.display.vnc" class="console__message" data-test="console-headless">
            {{ config.name }} runs without a screen. Use the Terminal tab for its serial console, or
            turn on “Screen over VNC” in its Display settings.
          </p>
          <VncConsole
            v-else-if="access"
            ref="vnc"
            :key="screenKey"
            :url="screenUrl"
            :password="access.password"
            :scale="scale"
            :keyboard-input="config.display.keyboard_input ?? 'physical'"
            :keyboard-layout="config.display.keyboard_layout ?? 'en-us'"
            @auth-failed="onAuthFailed"
            @status="vncStatus = $event"
            @captured="captured = $event"
            @resolution="resolution = `${$event.width}×${$event.height}`"
          />
          <p v-else class="console__message" data-test="console-waiting">Waiting for the screen…</p>
        </div>
        <SerialTerminal
          v-if="terminalOpened"
          v-show="view === 'terminal'"
          ref="terminal"
          :vm-id="vmId"
        />
      </template>
    </main>
    <NetworkSetupDialog />
    <MToastStack />

    <MDialog
      :open="askingClose"
      :title="`Keep ${config?.name ?? 'the VM'} running?`"
      size="sm"
      @update:open="askingClose = $event"
    >
      <p class="console__ask">
        Closing the console doesn't stop the VM. It can keep running in the background; open its
        console again from the VM menu.
      </p>
      <template #footer>
        <MButton variant="ghost" data-test="close-cancel" @click="askingClose = false">
          Cancel
        </MButton>
        <span class="console__spacer" />
        <MButton data-test="close-shutdown" @click="shutDownAndClose">Shut Down</MButton>
        <MButton variant="primary" data-autofocus data-test="close-keep" @click="closeWindow">
          Keep Running
        </MButton>
      </template>
    </MDialog>
  </div>
</template>

<script lang="ts">
import { defineComponent } from 'vue'
import { mapState } from 'pinia'
import { getCurrentWindow } from '@tauri-apps/api/window'
import OsIcon from './components/art/OsIcon.vue'
import ConsoleToolbar from './components/console/ConsoleToolbar.vue'
import SerialTerminal from './components/console/SerialTerminal.vue'
import VncConsole, { type VncStatus } from './components/console/VncConsole.vue'
import type { Key } from './components/console/sendKeys'
import MButton from './components/ui/MButton.vue'
import MDialog from './components/ui/MDialog.vue'
import MToastStack from './components/ui/MToastStack.vue'
import NetworkSetupDialog from './components/shell/NetworkSetupDialog.vue'
import { call } from './api'
import { commands, events, type ConsoleAccess } from './bindings'
import { isMac } from './platform'
import { useConsoleStore } from './stores/console'
import { isActive, useVmsStore, type VmConfig } from './stores/vms'
import { runVmAction, type RunAction } from './vmActions'
import { STATE_LABEL, syncVmMenu } from './vmState'
import { useLayoutStore } from './stores/layout'
import type { DotState } from './components/ui/MStatusDot.vue'
import { usePrefsStore } from './stores/prefs'

type ConsoleView = 'screen' | 'terminal'

/** A VM's console window: its screen under a title bar tinted with the architecture colour. */
export default defineComponent({
  name: 'ConsoleApp',
  components: {
    ConsoleToolbar,
    OsIcon,
    MButton,
    MDialog,
    MToastStack,
    NetworkSetupDialog,
    SerialTerminal,
    VncConsole,
  },
  props: {
    vmId: { type: String, required: true },
  },
  data() {
    return {
      mac: isMac(),
      /** Port and password of the screen, once the VM serves it. */
      access: null as ConsoleAccess | null,
      /** Bumped to reconnect from scratch. */
      screenKey: 0,
      accessTimer: undefined as ReturnType<typeof setTimeout> | undefined,
      unlistenResize: null as null | (() => void),
      vncStatus: 'connecting' as VncStatus,
      /** In full screen the title bar shows only while the pointer is at the top. */
      barShown: false,
      askingClose: false,
      captured: false,
      resolution: '',
      /** The pane shown: the guest screen or the serial terminal. */
      view: 'screen' as ConsoleView,
      /** The terminal stays mounted (and attached) once opened, until the VM stops. */
      terminalOpened: false,
      tabs: [
        { id: 'screen', label: 'Screen' },
        { id: 'terminal', label: 'Terminal' },
      ] as { id: ConsoleView; label: string }[],
      closing: false,
      unlistenClose: null as null | (() => void),
      unlistenMenu: null as null | (() => void),
      unlistenFocus: null as null | (() => void),
    }
  },
  computed: {
    ...mapState(useVmsStore, ['loaded', 'entryOf', 'runOf', 'cdDrivesOf']),
    ...mapState(useConsoleStore, ['scale', 'fullscreen']),
    config(): VmConfig | null {
      return this.entryOf(this.vmId)?.config ?? null
    },
    archTone(): 'arm' | 'x86' {
      return this.config?.arch === 'x86_64' ? 'x86' : 'arm'
    },
    archShort(): string {
      return this.config?.arch === 'x86_64' ? 'x86' : 'ARM'
    },
    runState() {
      return this.runOf(this.vmId).state.state
    },
    active(): boolean {
      return isActive(this.runState)
    },
    stateText(): string {
      return STATE_LABEL[this.runState]
    },
    /** The VM runs with a screen: fetch its access and show it. */
    wantsScreen(): boolean {
      return !!this.config?.display.vnc && this.active
    },
    screenConnected(): boolean {
      return !!this.access && this.vncStatus === 'connected'
    },
    screenUrl(): string {
      return `ws://127.0.0.1:${this.access?.websocket ?? 0}`
    },
  },
  watch: {
    runState: {
      immediate: true,
      handler(state: DotState) {
        void syncVmMenu(state)
      },
    },
    /** A fresh run starts on the screen (the terminal for VMs without one). */
    active: {
      handler(active: boolean) {
        this.terminalOpened = false
        if (active) this.showView(this.config?.display.vnc === false ? 'terminal' : 'screen')
      },
      immediate: true,
    },
    fullscreen(on: boolean) {
      void this.applyFullscreen(on)
    },
    wantsScreen: {
      handler(wanted: boolean) {
        clearTimeout(this.accessTimer)
        this.access = null
        this.vncStatus = 'connecting'
        this.captured = false
        if (wanted) void this.fetchAccess()
      },
      immediate: true,
    },
    'config.name': {
      handler(name: string | undefined) {
        if (name) this.setTitle(`${name} — Jellybean`)
      },
      immediate: true,
    },
  },
  created() {
    useConsoleStore().load(this.vmId)
    // The theme chosen in Preferences.
    void usePrefsStore().init()
  },
  async mounted() {
    if (this.fullscreen) void this.applyFullscreen(true)
    await this.followFullscreen()
    await this.guardClose()
    await this.followMenu()
    const vms = useVmsStore()
    void vms.subscribe()
    await vms.ensureLoaded()
  },
  beforeUnmount() {
    this.unlistenResize?.()
    this.unlistenClose?.()
    this.unlistenMenu?.()
    this.unlistenFocus?.()
    clearTimeout(this.accessTimer)
    useVmsStore().unsubscribe()
  },
  methods: {
    /** Asks for the screen's port and password until the VM has them (QMP sets the
     * password a moment after QEMU starts). */
    async fetchAccess() {
      clearTimeout(this.accessTimer)
      let access: ConsoleAccess | null = null
      try {
        access = await call(commands.consoleAccess, this.vmId)
      } catch {
        access = null
      }
      if (!this.wantsScreen) return
      if (access) this.access = access
      else this.accessTimer = setTimeout(() => void this.fetchAccess(), 500)
    },
    /** Closing the window of a running VM asks whether to keep it running. */
    async guardClose() {
      try {
        this.unlistenClose = await getCurrentWindow().onCloseRequested((event) => {
          if (this.closing || !this.active) return
          event.preventDefault()
          this.askingClose = true
        })
      } catch {
        // Not in Tauri (browser preview, tests).
      }
    },
    closeWindow() {
      this.askingClose = false
      this.closing = true
      try {
        void getCurrentWindow()
          .destroy()
          .catch(() => {})
      } catch {
        // Not in Tauri.
      }
    },
    /** Asks the guest to power off (the main window follows it), then closes. */
    shutDownAndClose() {
      if (this.config) void runVmAction('stop', this.vmId, this.config.name)
      this.closeWindow()
    },
    showView(view: ConsoleView) {
      this.view = view
      if (view === 'terminal') {
        this.terminalOpened = true
        void this.$nextTick(() =>
          (this.$refs.terminal as InstanceType<typeof SerialTerminal> | undefined)?.focus(),
        )
      } else {
        ;(this.$refs.vnc as InstanceType<typeof VncConsole> | undefined)?.focus()
      }
    },
    captureMouse() {
      void (this.$refs.vnc as InstanceType<typeof VncConsole> | undefined)?.captureMouse()
    },
    sendKeys(keys: Key[]) {
      ;(this.$refs.vnc as InstanceType<typeof VncConsole> | undefined)?.sendKeys(keys)
    },
    typeClipboard() {
      void (this.$refs.vnc as InstanceType<typeof VncConsole> | undefined)?.typeClipboard()
    },
    sendCtrlAltDel() {
      ;(this.$refs.vnc as InstanceType<typeof VncConsole> | undefined)?.sendCtrlAltDel()
    },
    /** Full screen: reveal the bar when the pointer reaches the top edge. */
    onPointer(event: MouseEvent) {
      if (!this.fullscreen) return
      if (event.clientY <= 4) this.barShown = true
    },
    /** The password changes with every boot (and adoption): fetch it again. */
    onAuthFailed() {
      this.access = null
      this.screenKey++
      this.accessTimer = setTimeout(() => void this.fetchAccess(), 1000)
    },
    /** VM menu items act on this window's VM while it is focused. */
    async followMenu() {
      try {
        this.unlistenMenu = await events.menuAction.listen(
          (e) => void this.onMenu(e.payload.action),
        )
        this.unlistenFocus = await getCurrentWindow().onFocusChanged((e) => {
          if (e.payload) void syncVmMenu(this.runState)
        })
      } catch {
        // Not in Tauri.
      }
    },
    async onMenu(action: string) {
      const name = this.config?.name ?? 'VM'
      switch (action) {
        case 'vm.start':
        case 'vm.stop':
        case 'vm.pause':
        case 'vm.resume':
          await runVmAction(action.slice(3) as RunAction, this.vmId, name)
          break
        case 'vm.settings':
          await useLayoutStore().openSettings(this.vmId)
          break
        case 'view.fullscreen':
          // Off macOS (F11): the same full screen as the toolbar's button.
          useConsoleStore().setFullscreen(!this.fullscreen)
          break
        default:
          break
      }
    },
    async start() {
      if (this.config) await runVmAction('start', this.vmId, this.config.name)
    },
    async applyFullscreen(on: boolean) {
      try {
        const win = getCurrentWindow()
        if ((await win.isFullscreen()) !== on) await win.setFullscreen(on)
      } catch {
        // Not in Tauri (browser preview, tests).
      }
    },
    /** Leaving full screen with the window controls or Esc updates the toolbar too. */
    async followFullscreen() {
      try {
        const win = getCurrentWindow()
        this.unlistenResize = await win.onResized(async () => {
          const on = await win.isFullscreen()
          const store = useConsoleStore()
          if (on !== store.fullscreen) store.setFullscreen(on)
        })
      } catch {
        // Not in Tauri.
      }
    },
    setTitle(title: string) {
      document.title = title
      try {
        void getCurrentWindow()
          .setTitle(title)
          .catch(() => {})
      } catch {
        // Not in Tauri (browser preview, tests).
      }
    },
  },
})
</script>

<style scoped>
.console {
  --tint: var(--accent-arm);
  --tint-text: var(--accent-arm-text);

  display: flex;
  flex-direction: column;
  height: 100vh;
  background: #000;
}
.console--x86 {
  --tint: var(--accent-x86);
  --tint-text: var(--accent-x86-text);
}
.console__titlebar {
  display: flex;
  flex: none;
  align-items: center;
  gap: var(--space-2);
  height: 40px;
  padding: 0 var(--space-3);
  background: var(--tint);
  color: var(--tint-text);
  font-size: var(--text-sm);
  user-select: none;
  -webkit-user-select: none;
}
/* Room for the traffic lights. */
.console__titlebar--mac {
  padding-left: 84px;
}
.console--fullscreen .console__titlebar {
  position: absolute;
  z-index: 10;
  top: 0;
  right: 0;
  left: 0;
  padding-left: var(--space-3);
  box-shadow: 0 2px 12px rgb(0 0 0 / 35%);
  transform: translateY(-100%);
  transition: transform var(--duration-fast) var(--ease);
}
.console--fullscreen.console--bar-shown .console__titlebar {
  transform: none;
}
.console__tabs {
  display: flex;
  gap: 2px;
  margin-left: var(--space-3);
  padding: 2px;
  border-radius: var(--radius-md);
  background: rgb(0 0 0 / 18%);
}
.console__tab {
  padding: 2px 10px;
  border: none;
  border-radius: calc(var(--radius-md) - 2px);
  background: transparent;
  color: inherit;
  font: inherit;
  font-size: var(--text-xs);
  opacity: 0.8;
  cursor: pointer;
}
.console__tab--active {
  background: rgb(255 255 255 / 22%);
  font-weight: 600;
  opacity: 1;
}
.console__tab:focus-visible {
  outline: 2px solid currentcolor;
  outline-offset: 1px;
}
.console__pane {
  display: flex;
  flex: 1;
  min-width: 0;
  min-height: 0;
}
.console__name {
  overflow: hidden;
  font-weight: 600;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.console__arch {
  padding: 0 6px;
  border: 1px solid currentcolor;
  border-radius: 4px;
  font-size: var(--text-xs);
  opacity: 0.85;
}
.console__state {
  opacity: 0.85;
}
.console__spacer {
  flex: 1;
  align-self: stretch;
}
.console__screen {
  position: relative;
  display: flex;
  flex: 1;
  min-height: 0;
}
.console__message {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: var(--space-3);
  margin: auto;
  max-width: 420px;
  color: #c9c9cf;
  text-align: center;
}
.console__ask {
  margin: 0;
}
.console__message p {
  margin: 0;
}
</style>
