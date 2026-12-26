<template>
  <div
    class="shell"
    :class="{
      'shell--mac': mac,
      'shell--narrow': narrow,
      'shell--no-sidebar': narrow || sidebarHidden,
    }"
  >
    <div
      v-if="narrow && overlayOpen"
      class="shell__scrim"
      data-test="scrim"
      @click="toggleOverlay(false)"
    />
    <aside
      v-show="sidebarVisible"
      class="sidebar"
      :class="{ 'sidebar--overlay': narrow }"
      :style="{ width: `${sidebarWidth}px` }"
      data-theme="dark"
      data-test="sidebar"
    >
      <div class="sidebar__titlebar" data-tauri-drag-region>
        <AppMark v-if="!mac" :size="20" />
      </div>
      <nav class="sidebar__nav" aria-label="Sidebar">
        <VmSidebarList ref="vmList" />
        <template v-if="isDev">
          <p class="sidebar__heading">Development</p>
          <router-link to="/gallery">Component gallery</router-link>
        </template>
      </nav>
      <OpsIndicator />
      <footer class="sidebar__footer">
        <img :src="beansImage" alt="" class="sidebar__beans" data-test="sidebar-beans" />
        <button type="button" class="sidebar__about" data-test="open-prefs" @click="openPrefs()">
          <Settings aria-hidden="true" />
          Preferences
        </button>
        <button type="button" class="sidebar__about" data-test="about-host" @click="openHost()">
          <Info aria-hidden="true" />
          About this host
        </button>
        <span>Jellybean {{ versionLabel }}</span>
      </footer>
      <SidebarResizer
        v-if="!narrow"
        :width="sidebarWidth"
        :min="sidebarMin"
        :max="sidebarMax"
        :default-width="sidebarDefault"
        @update:width="setSidebarWidth"
      />
    </aside>
    <div class="pane">
      <AppToolbar
        :title="pageTitle"
        :vm-state="selectedState"
        :vm-external="selected?.external ?? false"
        @new-vm="newVm"
        @import-archive="importArchive"
        @add-existing="addExisting"
        @vm-action="runToolbarAction"
      >
        <template #lead>
          <MIconButton
            v-if="narrow || sidebarHidden"
            label="Show sidebar"
            toggle
            :active="sidebarVisible"
            data-test="sidebar-toggle"
            @click="toggleSidebar()"
          >
            <PanelLeft />
          </MIconButton>
        </template>
      </AppToolbar>
      <main class="content">
        <router-view />
      </main>
    </div>
    <NewVmFlow />
    <CloneDialog />
    <HostDialog :open="hostOpen" @update:open="openHost" />
    <PreferencesDialog :open="prefsOpen" @update:open="openPrefs" />
    <CommandPalette v-model:open="paletteOpen" :commands="paletteCommands" />
    <ShortcutsDialog v-model:open="shortcutsOpen" />
    <NetworkSetupDialog />
    <MToastStack />
  </div>
</template>

<script lang="ts">
import { defineComponent } from 'vue'
import { mapActions, mapState } from 'pinia'
import { useAppStore } from './stores/app'
import AppMark from './components/art/AppMark.vue'
import beansImage from './assets/jellybeans.png'
import AppToolbar from './components/shell/AppToolbar.vue'
import SidebarResizer from './components/shell/SidebarResizer.vue'
import VmSidebarList from './components/sidebar/VmSidebarList.vue'
import type { VmAction } from './components/sidebar/vmMenu'
import { useVmsStore } from './stores/vms'
import { useStatsStore } from './stores/stats'
import MIconButton from './components/ui/MIconButton.vue'
import { Info, PanelLeft, Settings } from 'lucide-vue-next'
import PreferencesDialog from './components/prefs/PreferencesDialog.vue'
import NetworkSetupDialog from './components/shell/NetworkSetupDialog.vue'
import { usePrefsStore } from './stores/prefs'
import HostDialog from './components/shell/HostDialog.vue'
import CommandPalette from './components/shell/CommandPalette.vue'
import ShortcutsDialog from './components/shell/ShortcutsDialog.vue'
import { paletteCommands, type PaletteCommand } from './palette'
import NewVmFlow from './components/wizard/NewVmFlow.vue'
import CloneDialog from './components/shell/CloneDialog.vue'
import OpsIndicator from './components/shell/OpsIndicator.vue'
import { SIDEBAR_DEFAULT, SIDEBAR_MAX, SIDEBAR_MIN, useLayoutStore } from './stores/layout'
import MToastStack from './components/ui/MToastStack.vue'
import { events } from './bindings'
import { chooseAndAddExisting, chooseAndImportVm, runVmAction, type RunAction } from './vmActions'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { syncVmMenu } from './vmState'
import { inTauri, isMac } from './platform'
import type { DotState } from './components/ui/MStatusDot.vue'

const PAGE_TITLES: Record<string, string> = {
  home: 'Virtual Machines',
  gallery: 'Component gallery',
  vm: 'Virtual Machine',
}

export default defineComponent({
  name: 'App',
  components: {
    AppMark,
    AppToolbar,
    CommandPalette,
    HostDialog,
    Info,
    MIconButton,
    MToastStack,
    NewVmFlow,
    CloneDialog,
    OpsIndicator,
    PanelLeft,
    PreferencesDialog,
    NetworkSetupDialog,
    ShortcutsDialog,
    SidebarResizer,
    Settings,
    VmSidebarList,
  },
  data() {
    return {
      unlistenShowSettings: null as (() => void) | null,
      unlistenMenu: null as (() => void) | null,
      unlistenFocus: null as (() => void) | null,
      shortcutsOpen: false,
      beansImage,
      isDev: import.meta.env.DEV,
      mac: isMac(),
      sidebarMin: SIDEBAR_MIN,
      sidebarMax: SIDEBAR_MAX,
      sidebarDefault: SIDEBAR_DEFAULT,
      paletteOpen: false,
    }
  },
  computed: {
    ...mapState(useAppStore, ['versionLabel']),
    ...mapState(useLayoutStore, [
      'sidebarWidth',
      'narrow',
      'overlayOpen',
      'sidebarVisible',
      'sidebarHidden',
      'hostOpen',
      'prefsOpen',
      'pendingVmPage',
    ]),
    ...mapState(useVmsStore, ['runOf', 'selectedId', 'selected', 'vms']),
    paletteCommands(): PaletteCommand[] {
      const vms = this.vms.flatMap((e) =>
        e.config
          ? [{ id: e.config.id, name: e.config.name, state: this.runOf(e.config.id).state.state }]
          : [],
      )
      return paletteCommands(vms, {
        openVm: (id) => void this.$router.push({ name: 'vm', params: { id } }),
        start: (id, name) => void runVmAction('start', id, name),
        stop: (id, name) => void runVmAction('stop', id, name),
        console: (id) => void this.openConsole(id),
        settings: (id) => void this.openSettings(id),
        newVm: () => this.openNewVm(),
        importArchive: () => void this.importArchive(),
        addExisting: () => void this.addExisting(),
        preferences: () => this.openPrefs(),
        aboutHost: () => this.openHost(),
      })
    },
    selectedName(): string | null {
      return this.selected?.config?.name ?? null
    },
    selectedState(): DotState | null {
      return this.selectedName && this.selectedId ? this.runOf(this.selectedId).state.state : null
    },
    pageTitle(): string {
      if (this.selectedName) return this.selectedName
      return PAGE_TITLES[String(this.$route.name ?? '')] ?? 'Jellybean'
    },
  },
  watch: {
    selectedState: {
      immediate: true,
      handler(state: DotState | null) {
        void syncVmMenu(state)
      },
    },
    /** Edit Settings… asked for a VM page (its Settings tab is already chosen). */
    pendingVmPage(id: string | null) {
      if (!id) return
      this.clearPendingVmPage()
      void this.$router.push({ name: 'vm', params: { id } })
    },
    $route: {
      immediate: true,
      handler() {
        this.toggleOverlay(false)
      },
    },
  },
  created() {
    window.addEventListener('resize', this.onResize)
    window.addEventListener('keydown', this.onShortcut)
    this.onResize()
    void this.initPrefs()
    void this.loadAppVersion()
    void this.ensureLibrary()
    void this.subscribeVms()
    void this.subscribeStats()
    void this.loadThumbs()
    // A console window's Settings button.
    try {
      events.showVmSettings
        .listen((e) => void this.openSettings(e.payload.id))
        .then((un) => (this.unlistenShowSettings = un))
        .catch(() => {})
      events.menuAction
        .listen((e) => void this.onMenu(e.payload.action))
        .then((un) => (this.unlistenMenu = un))
        .catch(() => {})
      getCurrentWindow()
        .onFocusChanged((e) => {
          if (e.payload) void syncVmMenu(this.selectedState)
        })
        .then((un) => (this.unlistenFocus = un))
        .catch(() => {})
    } catch {
      // Not in Tauri (tests, browser preview).
    }
  },
  unmounted() {
    this.unlistenShowSettings?.()
    this.unlistenMenu?.()
    this.unlistenFocus?.()
    window.removeEventListener('resize', this.onResize)
    window.removeEventListener('keydown', this.onShortcut)
    this.unsubscribeVms()
    this.unsubscribeStats()
  },
  methods: {
    ...mapActions(useAppStore, ['loadAppVersion']),
    ...mapActions(usePrefsStore, { initPrefs: 'init' }),
    ...mapActions(useVmsStore, { subscribeVms: 'subscribe', unsubscribeVms: 'unsubscribe' }),
    ...mapActions(useStatsStore, { subscribeStats: 'subscribe', unsubscribeStats: 'unsubscribe' }),
    ...mapActions(useVmsStore, { ensureLibrary: 'ensureLoaded' }),
    ...mapActions(useVmsStore, ['loadThumbs']),
    ...mapActions(useLayoutStore, [
      'setSidebarWidth',
      'setWindowWidth',
      'toggleOverlay',
      'toggleSidebar',
      'openNewVm',
      'openHost',
      'openPrefs',
      'openSettings',
      'openConsole',
      'clearPendingVmPage',
    ]),
    onResize() {
      this.setWindowWidth(window.innerWidth)
    },
    /**
     * Escape closes the sidebar overlay of a narrow window. ⌘, and ⌘K work here outside the
     * app (browser preview, tests); in the app the menu bar has them.
     */
    onShortcut(event: KeyboardEvent) {
      if (event.key === 'Escape' && this.narrow && this.overlayOpen && !event.defaultPrevented) {
        this.toggleOverlay(false)
        return
      }
      if (inTauri()) return
      if (!(event.metaKey || event.ctrlKey) || event.altKey || event.shiftKey) return
      if (event.key === ',') {
        event.preventDefault()
        this.openPrefs()
      } else if (event.key.toLowerCase() === 'k') {
        event.preventDefault()
        this.paletteOpen = !this.paletteOpen
      }
    },
    /** A menu bar item (see src-tauri/src/menu.rs). */
    async onMenu(action: string) {
      const id = this.selectedId
      const name = this.selectedName ?? 'VM'
      switch (action) {
        case 'app.preferences':
          return this.openPrefs()
        case 'file.new':
          return this.openNewVm()
        case 'file.import':
          return this.importArchive()
        case 'file.addExisting':
          return this.addExisting()
        case 'vm.start':
        case 'vm.stop':
        case 'vm.pause':
        case 'vm.resume':
          if (id) await runVmAction(action.slice(3) as RunAction, id, name)
          return
        case 'vm.console':
          return this.openConsole(id)
        case 'vm.settings':
          return this.openSettings(id)
        case 'view.palette':
          this.paletteOpen = !this.paletteOpen
          return
        case 'view.sidebar':
          return this.toggleSidebar()
        case 'view.fullscreen': {
          // Off macOS (F11): the window itself goes full screen.
          const win = getCurrentWindow()
          return win.setFullscreen(!(await win.isFullscreen()))
        }
        case 'help.shortcuts':
          this.shortcutsOpen = true
          return
        case 'help.host':
          return this.openHost()
      }
    },
    /** A toolbar VM button: the same action as the sidebar's context menu item. */
    runToolbarAction(action: VmAction) {
      ;(this.$refs.vmList as InstanceType<typeof VmSidebarList> | undefined)?.runOnSelected(action)
    },
    newVm() {
      this.openNewVm()
    },
    async addExisting() {
      const id = await chooseAndAddExisting()
      if (id) await this.$router.push({ name: 'vm', params: { id } })
    },
    async importArchive() {
      const id = await chooseAndImportVm()
      if (id) await this.$router.push({ name: 'vm', params: { id } })
    },
  },
})
</script>

<style scoped>
/* The window buttons sit over the top-left corner: without the sidebar, the toolbar makes room. */
.shell--mac.shell--no-sidebar .pane :deep(.toolbar) {
  padding-left: 84px;
}
.shell {
  --toolbar-height: 52px;
  display: flex;
  height: 100%;
}
.sidebar {
  position: relative;
  display: flex;
  flex-direction: column;
  flex: none;
  /* The design system's brand panel: near-black in both themes (dark tokens inside). */
  border-right: 1px solid var(--panel-edge);
  background: var(--panel);
  color: var(--panel-text);
  user-select: none;
  -webkit-user-select: none;
}
.sidebar--overlay {
  position: fixed;
  top: 0;
  bottom: 0;
  left: 0;
  z-index: var(--z-dropdown);
  box-shadow: var(--shadow-lg);
}
.shell__scrim {
  position: fixed;
  inset: 0;
  z-index: var(--z-dropdown);
  background: var(--overlay);
}
.sidebar__titlebar {
  display: flex;
  align-items: center;
  height: var(--toolbar-height);
  padding: 0 var(--space-4);
  flex: none;
}
.sidebar__nav {
  display: flex;
  flex-direction: column;
  gap: 2px;
  padding: 0 var(--space-2);
  flex: 1;
  overflow: auto;
}
.sidebar__nav a {
  padding: 6px var(--space-3);
  border-radius: var(--radius-md);
  color: var(--text);
  text-decoration: none;
  font-size: var(--text-base);
}
.sidebar__nav a:hover {
  background: var(--surface-hover);
}
.sidebar__nav a.router-link-exact-active {
  background: var(--surface-active);
  font-weight: var(--weight-semibold);
}
.sidebar__heading {
  margin: var(--space-4) var(--space-3) var(--space-1);
  font-size: var(--text-xs);
  font-weight: var(--weight-semibold);
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--text-faint);
}
.sidebar__footer {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 2px;
  padding: var(--space-2) var(--space-4) var(--space-3);
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.sidebar__beans {
  display: block;
  width: 100%;
  max-width: 176px;
  height: auto;
  margin: 0 0 var(--space-2);
  pointer-events: none;
}
.sidebar__about {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  margin-left: calc(var(--space-2) * -1);
  padding: 4px var(--space-2);
  border: none;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text-muted);
  font: inherit;
  font-size: var(--text-sm);
  cursor: pointer;
}
.sidebar__about:hover {
  background: var(--surface-hover);
  color: var(--text);
}
.sidebar__about svg {
  width: 14px;
  height: 14px;
}
.pane {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-width: 0;
}
.content {
  flex: 1;
  padding: var(--space-6) var(--space-8);
  overflow: auto;
}
</style>
