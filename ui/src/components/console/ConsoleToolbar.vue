<template>
  <div class="console-toolbar" role="toolbar" aria-label="Console">
    <div class="console-toolbar__group" role="group" aria-label="Power">
      <MIconButton
        ref="powerButton"
        label="Power"
        size="sm"
        :disabled="!active"
        data-test="power"
        @click="openPower"
      >
        <Power :size="16" />
      </MIconButton>
      <MIconButton
        v-if="state === 'paused'"
        label="Resume"
        size="sm"
        data-test="resume"
        @click="run('resume')"
      >
        <Play :size="16" />
      </MIconButton>
      <MIconButton
        v-else
        label="Pause"
        size="sm"
        :disabled="state !== 'running'"
        data-test="pause"
        @click="run('pause')"
      >
        <Pause :size="16" />
      </MIconButton>
      <MIconButton
        label="Send Ctrl+Alt+Del"
        size="sm"
        :disabled="!screen"
        data-test="ctrl-alt-del"
        @click="$emit('ctrlAltDel')"
      >
        <span class="console-toolbar__text">{{ keys.ctrlAltDel }}</span>
      </MIconButton>
      <MIconButton
        label="Send keys"
        size="sm"
        :disabled="!screen"
        data-test="send-keys"
        @click="openKeys"
      >
        <KeyboardIcon :size="16" />
      </MIconButton>
      <MIconButton
        :label="mediaTitle"
        size="sm"
        :disabled="!mediaItems.length"
        data-test="media"
        @click="openMedia"
      >
        <Disc3 :size="16" />
      </MIconButton>
      <span
        v-if="mediaText"
        class="console-toolbar__disc"
        :title="mediaTitle"
        data-test="media-summary"
        >{{ mediaText }}</span
      >
      <MIconButton
        label="Save screenshot…"
        size="sm"
        :disabled="!screen"
        data-test="screenshot"
        @click="screenshot"
      >
        <CameraIcon :size="16" />
      </MIconButton>
    </div>
    <span class="console-toolbar__sep" aria-hidden="true" />
    <span v-if="captured" class="console-toolbar__hint" data-test="release-hint">
      Press {{ keys.release }} to release the mouse
    </span>
    <MIconButton
      v-else
      :label="`Capture mouse (release with ${keys.release})`"
      size="sm"
      :disabled="!screen"
      data-test="capture"
      @click="$emit('capture')"
    >
      <MousePointer2 :size="16" />
    </MIconButton>
    <span class="console-toolbar__sep" aria-hidden="true" />
    <span
      v-if="resolution"
      class="console-toolbar__resolution"
      :title="resolutionTitle"
      data-test="resolution"
    >
      {{ resolution }}
    </span>
    <div class="console-toolbar__group" role="group" aria-label="Scaling">
      <MIconButton
        label="Fit to window"
        size="sm"
        toggle
        :active="scale === 'fit'"
        data-test="scale-fit"
        @click="setScale('fit')"
      >
        <Shrink :size="16" />
      </MIconButton>
      <MIconButton
        label="Actual size (1:1)"
        size="sm"
        toggle
        :active="scale === 'actual'"
        data-test="scale-actual"
        @click="setScale('actual')"
      >
        <span class="console-toolbar__text">1:1</span>
      </MIconButton>
      <MIconButton
        :label="fullscreen ? 'Exit full screen' : 'Full screen'"
        size="sm"
        toggle
        :active="fullscreen"
        data-test="fullscreen"
        @click="toggleFullscreen"
      >
        <Minimize v-if="fullscreen" :size="16" />
        <Maximize v-else :size="16" />
      </MIconButton>
    </div>
    <span class="console-toolbar__sep" aria-hidden="true" />
    <MIconButton
      label="Settings…"
      size="sm"
      data-test="console-settings"
      @click="openSettings(vmId)"
    >
      <SlidersHorizontal :size="16" />
    </MIconButton>

    <MMenu
      :open="powerOpen"
      :items="powerItems"
      :x="menuPos.x"
      :y="menuPos.y"
      aria-label="Power"
      @select="onPower"
      @close="powerOpen = false"
    />
    <MMenu
      :open="keysOpen"
      :items="keyItems"
      :x="menuPos.x"
      :y="menuPos.y"
      aria-label="Send keys"
      @select="onKeys"
      @close="keysOpen = false"
    />
    <MMenu
      :open="mediaOpen"
      :items="mediaItems"
      :x="menuPos.x"
      :y="menuPos.y"
      aria-label="CD/DVD"
      @select="onMedia"
      @close="mediaOpen = false"
    />
    <MConfirmDialog
      :open="confirmingForce"
      :title="`Force stop ${name}?`"
      message="The VM ends at once, like pulling the plug. Unsaved work in it is lost."
      confirm-label="Force Stop"
      danger
      @confirm="forceStop"
      @cancel="confirmingForce = false"
    />
  </div>
</template>

<script lang="ts">
import { defineComponent, type PropType } from 'vue'
import { mapActions, mapState } from 'pinia'
import { save } from '@tauri-apps/plugin-dialog'
import {
  Camera as CameraIcon,
  Disc3,
  Keyboard as KeyboardIcon,
  Maximize,
  Minimize,
  MousePointer2,
  Pause,
  Play,
  Power,
  Shrink,
  SlidersHorizontal,
} from 'lucide-vue-next'
import MConfirmDialog from '../ui/MConfirmDialog.vue'
import MIconButton from '../ui/MIconButton.vue'
import MMenu, { type MenuItem } from '../ui/MMenu.vue'
import { call } from '../../api'
import { commands } from '../../bindings'
import { attempt } from '../../notify'
import { keyLabel } from '../../platform'
import { useConsoleStore } from '../../stores/console'
import { useLayoutStore } from '../../stores/layout'
import { useToastsStore } from '../../stores/toasts'
import { discLabel, type CdDrive } from '../../media'
import { isActive, type RunState } from '../../stores/vms'
import { chooseAndInsertMedia, ejectMedia, runVmAction, type RunAction } from '../../vmActions'
import {
  mediaMenuItems,
  mediaSummary,
  parseMediaAction,
  powerMenuItems,
  screenshotName,
  type PowerAction,
} from './consoleToolbar'
import { KEY_COMBOS, type Key } from './sendKeys'

/** The console window's controls, on its title bar. */
export default defineComponent({
  name: 'ConsoleToolbar',
  components: {
    CameraIcon,
    Disc3,
    KeyboardIcon,
    Maximize,
    MConfirmDialog,
    MIconButton,
    Minimize,
    MMenu,
    MousePointer2,
    Pause,
    Play,
    Power,
    Shrink,
    SlidersHorizontal,
  },
  props: {
    vmId: { type: String, required: true },
    name: { type: String, required: true },
    state: { type: String as PropType<RunState>, required: true },
    /** The screen is connected (Ctrl+Alt+Del and screenshots need it). */
    screen: { type: Boolean, default: false },
    /** The mouse is captured by the screen. */
    captured: { type: Boolean, default: false },
    /** The guest's screen size, e.g. "1280×720" (empty while unknown). */
    resolution: { type: String, default: '' },
    /** The VM's CD drives with what is in them now; they get the disc menu. */
    cds: { type: Array as PropType<CdDrive[]>, default: () => [] },
  },
  emits: {
    ctrlAltDel: () => true,
    capture: () => true,
    /** Send this key combination to the guest. */
    sendKeys: (keys: Key[]) => Array.isArray(keys),
    /** Type the Mac clipboard's text as key presses. */
    typeClipboard: () => true,
  },
  data() {
    return {
      powerOpen: false,
      keysOpen: false,
      mediaOpen: false,
      menuPos: { x: 0, y: 0 },
      confirmingForce: false,
    }
  },
  computed: {
    /** Key labels as this platform spells them. */
    keys(): { ctrlAltDel: string; release: string } {
      return { ctrlAltDel: keyLabel('⌃⌥⌦'), release: keyLabel('⌃⌥') }
    },
    ...mapState(useConsoleStore, ['scale', 'fullscreen']),
    active(): boolean {
      return isActive(this.state)
    },
    resolutionTitle(): string {
      return this.scale === 'fit'
        ? 'Guest resolution. In Fit mode the guest follows the window when its display can (VirtIO GPU).'
        : 'Guest resolution'
    },
    keyItems(): MenuItem[] {
      return [
        { id: 'type-clipboard', label: 'Type Clipboard' },
        { id: 'sep-type', separator: true },
        ...KEY_COMBOS.map((c) => ({ id: c.id, label: c.label })),
      ]
    },
    powerItems(): MenuItem[] {
      return powerMenuItems(this.state)
    },
    mediaItems(): MenuItem[] {
      return mediaMenuItems(this.cds)
    },
    mediaText(): string {
      return mediaSummary(this.cds)
    },
    mediaTitle(): string {
      if (!this.cds.length) return 'CD/DVD (this VM has no CD drive)'
      return `CD/DVD: ${this.cds.map((c) => discLabel(c)).join(', ')}`
    },
  },
  methods: {
    ...mapActions(useConsoleStore, ['setScale', 'setFullscreen']),
    ...mapActions(useLayoutStore, ['openSettings']),
    toggleFullscreen() {
      this.setFullscreen(!this.fullscreen)
    },
    placeMenu(event: MouseEvent) {
      const el = (event.currentTarget as HTMLElement | null)?.getBoundingClientRect()
      this.menuPos = { x: el?.left ?? 0, y: el ? el.bottom + 4 : 0 }
    },
    openPower(event: MouseEvent) {
      this.placeMenu(event)
      this.powerOpen = true
    },
    openKeys(event: MouseEvent) {
      this.placeMenu(event)
      this.keysOpen = true
    },
    openMedia(event: MouseEvent) {
      this.placeMenu(event)
      this.mediaOpen = true
    },
    async onMedia(id: string) {
      this.mediaOpen = false
      const m = parseMediaAction(id)
      if (!m) return
      if (m.action === 'insert') await chooseAndInsertMedia(this.vmId, this.name, m.driveId)
      else await ejectMedia(this.vmId, this.name, m.driveId)
    },
    onKeys(id: string) {
      this.keysOpen = false
      if (id === 'type-clipboard') {
        this.$emit('typeClipboard')
        return
      }
      const combo = KEY_COMBOS.find((c) => c.id === id)
      if (combo) this.$emit('sendKeys', combo.keys)
    },
    async onPower(id: string) {
      this.powerOpen = false
      const action = id as PowerAction
      if (action === 'forceStop') this.confirmingForce = true
      else await this.run(action)
    },
    async run(action: RunAction) {
      await runVmAction(action, this.vmId, this.name)
    },
    async forceStop() {
      this.confirmingForce = false
      await this.run('forceStop')
    },
    async screenshot() {
      let path: string | null = null
      try {
        path = await save({
          defaultPath: screenshotName(this.name),
          filters: [{ name: 'PNG image', extensions: ['png'] }],
        })
      } catch {
        path = null
      }
      if (!path) return
      const file = path
      const done = await attempt(`Could not save a screenshot of ${this.name}`, async () => {
        await call(commands.screenshotVm, this.vmId, file)
        return true
      })
      if (done) {
        useToastsStore().push({
          kind: 'success',
          title: 'Screenshot saved',
          message: file.split(/[\\/]/).pop() ?? file,
        })
      }
    },
  },
})
</script>

<style scoped>
.console-toolbar {
  display: flex;
  align-items: center;
  gap: var(--space-1);
}
.console-toolbar__group {
  display: flex;
  align-items: center;
  gap: 2px;
}
.console-toolbar__sep {
  width: 1px;
  height: 18px;
  margin: 0 var(--space-1);
  background: currentcolor;
  opacity: 0.3;
}
/* Icon buttons on the tinted bar take its text colour. */
.console-toolbar :deep(.m-icon-button) {
  color: inherit;
  opacity: 0.85;
}
.console-toolbar :deep(.m-icon-button:disabled) {
  opacity: 0.4;
}
.console-toolbar :deep(.m-icon-button:not(:disabled):hover),
.console-toolbar :deep(.m-icon-button--active) {
  background: rgb(255 255 255 / 18%);
  color: inherit;
  opacity: 1;
}
.console-toolbar__hint {
  padding: 2px 8px;
  border-radius: var(--radius-md);
  background: rgb(0 0 0 / 22%);
  font-size: var(--text-xs);
  font-weight: 600;
  white-space: nowrap;
}
.console-toolbar__resolution {
  margin-right: var(--space-1);
  font-family: var(--font-mono);
  font-size: var(--text-xs);
  opacity: 0.85;
  white-space: nowrap;
}
.console-toolbar__disc {
  max-width: 16ch;
  overflow: hidden;
  font-size: var(--text-xs);
  opacity: 0.85;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.console-toolbar__text {
  font-size: var(--text-xs);
  font-weight: 600;
  white-space: nowrap;
}
</style>
