<template>
  <div class="vm-list-wrap">
    <div class="vm-list__tools">
      <label class="vm-list__search">
        <SearchIcon class="vm-list__search-icon" aria-hidden="true" />
        <input
          :value="vmQuery"
          type="search"
          placeholder="Search"
          aria-label="Search VMs by name, OS or architecture"
          data-test="vm-search"
          @input="setVmQuery(($event.target as HTMLInputElement).value)"
          @keydown.esc="setVmQuery('')"
          @keydown.down.prevent="focusList"
        />
      </label>
      <MIconButton
        size="sm"
        :label="`Sort by ${sortLabels[vmSort]}`"
        data-test="vm-sort"
        @click="openSortMenu"
      >
        <ArrowDownUp />
      </MIconButton>
    </div>
    <MMenu
      :open="sortMenu.open"
      :x="sortMenu.x"
      :y="sortMenu.y"
      :items="sortItems"
      aria-label="Sort VMs"
      @select="setVmSort($event as VmSort)"
      @close="sortMenu.open = false"
    />
    <MMenu
      :open="contextMenu.open"
      :x="contextMenu.x"
      :y="contextMenu.y"
      :items="contextItems"
      :aria-label="contextRow ? `Actions for ${contextRow.name}` : undefined"
      data-test="vm-context-menu"
      @select="onContextSelect"
      @close="contextMenu.open = false"
    />
    <MConfirmDialog
      :open="deleting !== null"
      :title="deleteTitle"
      :message="deleteText"
      :confirm-label="deleting?.external ? 'Remove' : 'Move to Trash'"
      danger
      :busy="deleteBusy"
      @confirm="confirmDelete"
      @cancel="deleting = null"
    />
    <p v-if="!loaded" class="vm-list__note">Loading…</p>
    <p v-else-if="allRows.length === 0" class="vm-list__note">No VMs yet</p>
    <p v-else-if="rows.length === 0" class="vm-list__note" data-test="vm-no-match">
      No VMs match “{{ vmQuery }}”
    </p>
    <div
      v-show="rows.length > 0"
      ref="list"
      class="vm-list"
      role="listbox"
      aria-label="Virtual machines"
      tabindex="0"
      :aria-activedescendant="selectedRow ? itemDomId(selectedRow) : undefined"
      data-test="vm-list"
      @keydown="onListKeydown"
    >
      <VmListItem
        v-for="row in rows"
        :id="itemDomId(row)"
        :key="row.key"
        :name="row.name"
        :arch="row.arch"
        :os="row.os"
        :icon="row.icon"
        :state="row.state"
        :error="row.error"
        :thumb="row.id ? (thumbs[row.id] ?? null) : null"
        :cpu="row.cpu ?? null"
        :selected="row.id !== null && row.id === selectedId"
        :data-test="`vm-item-${row.key}`"
        @click="select(row)"
        @contextmenu.prevent="openContextMenu($event, row)"
      />
    </div>
  </div>
</template>

<script lang="ts">
import { deleteMessage } from '../../vmDelete'
import { defineComponent } from 'vue'
import { mapActions, mapState } from 'pinia'
import { ArrowDownUp, Search as SearchIcon } from 'lucide-vue-next'
import { useLayoutStore } from '../../stores/layout'
import { useVmsStore } from '../../stores/vms'
import { cpuShare, useStatsStore } from '../../stores/stats'
import MIconButton from '../ui/MIconButton.vue'
import MConfirmDialog from '../ui/MConfirmDialog.vue'
import MMenu, { type MenuItem } from '../ui/MMenu.vue'
import { attempt } from '../../notify'
import {
  chooseAndAttachIso,
  chooseAndExport,
  chooseAndImportDisk,
  runVmAction,
} from '../../vmActions'
import { useToastsStore } from '../../stores/toasts'
import { brokenExternalMenuItems, vmMenuItems, type VmAction } from './vmMenu'
import VmListItem from './VmListItem.vue'
import { SORT_LABELS, filterAndSort, type VmRow, type VmSort } from './vmListModel'
import { fileManagerName } from '../../platform'

/** The sidebar's VM list with search and sort. The selected VM is the one in the route (`/vm/:id`). */
export default defineComponent({
  name: 'VmSidebarList',
  components: { ArrowDownUp, MConfirmDialog, MIconButton, MMenu, SearchIcon, VmListItem },
  data() {
    return {
      sortLabels: SORT_LABELS,
      sortMenu: { open: false, x: 0, y: 0 },
      contextMenu: { open: false, x: 0, y: 0 },
      contextRow: null as VmRow | null,
      deleting: null as VmRow | null,
      deleteBusy: false,
    }
  },
  computed: {
    ...mapState(useVmsStore, [
      'vms',
      'loaded',
      'runOf',
      'selectedId',
      'entryOf',
      'drives',
      'thumbs',
    ]),
    ...mapState(useStatsStore, ['latestOf']),
    deleteTitle(): string {
      if (!this.deleting) return ''
      return this.deleting.external
        ? `Remove “${this.deleting.name}” from Jellybean?`
        : `Move “${this.deleting.name}” to the Trash?`
    },
    deleteText(): string {
      if (this.deleting?.external) {
        return `Jellybean forgets this VM. Its folder stays where it is (${this.deleting.path}); add it again with Import → Add Existing VM….`
      }
      const entry = this.deleting?.id ? this.entryOf(this.deleting.id) : undefined
      return entry ? deleteMessage(entry, this.vms, this.drives) : ''
    },
    ...mapState(useLayoutStore, ['vmSort', 'vmQuery']),
    allRows(): VmRow[] {
      return this.vms.map((entry): VmRow => {
        const c = entry.config
        if (!c) {
          return {
            key: entry.path,
            id: null,
            name: entry.folder_name,
            arch: 'x86_64',
            os: 'other',
            icon: null,
            state: 'stopped',
            error: entry.error ?? 'This VM could not be read.',
            lastUsed: null,
            path: entry.path,
            external: entry.external,
          }
        }
        return {
          key: c.id,
          id: c.id,
          name: c.name,
          arch: c.arch,
          os: c.os,
          icon: c.icon,
          state: this.runOf(c.id).state.state,
          error: null,
          lastUsed: entry.last_used,
          cpu: this.cpuOf(c.id, c.system.cores),
          path: entry.path,
          external: entry.external,
        }
      })
    },
    rows(): VmRow[] {
      return filterAndSort(this.allRows, this.vmQuery, this.vmSort)
    },
    /** Rows that can be selected (readable bundles), in display order. */
    selectableRows(): VmRow[] {
      return this.rows.filter((r) => r.id !== null)
    },
    selectedRow(): VmRow | null {
      return this.rows.find((r) => r.id !== null && r.id === this.selectedId) ?? null
    },
    contextItems(): MenuItem[] {
      const row = this.contextRow
      if (!row) return []
      return row.id ? vmMenuItems(row.state, row.external) : brokenExternalMenuItems()
    },
    sortItems(): MenuItem[] {
      return (Object.keys(SORT_LABELS) as VmSort[]).map((id) => ({
        id,
        label: `Sort by ${SORT_LABELS[id]}`,
        checked: id === this.vmSort,
      }))
    },
  },
  methods: {
    /** The VM's latest CPU use in percent of its cores, or null without a sample. */
    cpuOf(id: string, cores: number): number | null {
      const s = this.latestOf(id)
      return s ? cpuShare(s.cpu, cores) : null
    },
    ...mapActions(useLayoutStore, [
      'setVmSort',
      'setVmQuery',
      'openSettings',
      'openConsole',
      'openClone',
    ]),
    select(row: VmRow) {
      if (row.id && row.id !== this.selectedId) void this.$router.push(`/vm/${row.id}`)
    },
    ...mapActions(useVmsStore, ['forget', 'remove', 'showInFinder']),
    ...mapActions(useToastsStore, { toast: 'push' }),
    itemDomId(row: VmRow): string {
      return `vm-option-${row.id ?? row.key.replace(/[^a-zA-Z0-9_-]/g, '_')}`
    },
    focusList() {
      ;(this.$refs.list as HTMLElement | undefined)?.focus()
      if (!this.selectedRow && this.selectableRows[0]) this.select(this.selectableRows[0])
    },
    /** ↑/↓ (and Home/End) move the selection, Enter starts, ⌫/Delete asks to move to the Trash. */
    onListKeydown(event: KeyboardEvent) {
      const list = this.selectableRows
      if (list.length === 0) return
      const current = this.selectedRow ? list.indexOf(this.selectedRow) : -1
      const row = this.selectedRow
      let next: number | null = null
      switch (event.key) {
        case 'ArrowDown':
          next = current < 0 ? 0 : Math.min(list.length - 1, current + 1)
          break
        case 'ArrowUp':
          next = current < 0 ? list.length - 1 : Math.max(0, current - 1)
          break
        case 'Home':
          next = 0
          break
        case 'End':
          next = list.length - 1
          break
        case 'Enter':
          if (row && (row.state === 'stopped' || row.state === 'crashed')) {
            void this.runAction('start', row)
          }
          break
        case 'Backspace':
        case 'Delete':
          if (row && (row.state === 'stopped' || row.state === 'crashed')) {
            void this.runAction('delete', row)
          }
          break
        default:
          return
      }
      event.preventDefault()
      if (next !== null && list[next]) {
        this.select(list[next])
        void this.$nextTick(() =>
          document
            .getElementById(this.itemDomId(list[next]!))
            ?.scrollIntoView?.({ block: 'nearest' }),
        )
      }
    },
    openContextMenu(event: MouseEvent, row: VmRow) {
      if (!row.id && !row.external) return
      this.contextRow = row
      this.contextMenu = { open: true, x: event.clientX, y: event.clientY }
    },
    onContextSelect(id: string) {
      if (this.contextRow) void this.runAction(id as VmAction, this.contextRow)
    },
    /** Runs `action` on the selected VM (the toolbar's VM buttons), even if search hides it. */
    runOnSelected(action: VmAction) {
      const row = this.allRows.find((r) => r.id !== null && r.id === this.selectedId)
      if (row) void this.runAction(action, row)
    },
    /** Runs a VM action from the context menu or the keyboard; failures become toasts. */
    async runAction(action: VmAction, row: VmRow) {
      if (action === 'forget' || (action === 'delete' && row.external)) {
        this.deleting = row
        return
      }
      const id = row.id
      if (!id) return
      switch (action) {
        case 'start':
        case 'stop':
        case 'pause':
        case 'resume':
          await runVmAction(action, id, row.name)
          break
        case 'console':
          await this.openConsole(id)
          break
        case 'edit':
          this.openSettings(id)
          break
        case 'clone':
          this.openClone(id)
          break
        case 'attachIso':
        case 'importDisk': {
          const config = this.entryOf(id)?.config
          if (!config) break
          if (action === 'attachIso') await chooseAndAttachIso(config)
          else await chooseAndImportDisk(config)
          break
        }
        case 'export':
          await chooseAndExport(id, row.name)
          break
        case 'finder':
          await attempt(`Could not show ${row.name} in ${fileManagerName()}`, () =>
            this.showInFinder(id),
          )
          break
        case 'delete':
          this.deleting = row
          break
        default:
          break
      }
    },
    async confirmDelete() {
      const row = this.deleting
      if (row?.external && row.path) {
        const path = row.path
        this.deleteBusy = true
        const wasSelected = !!row.id && this.selectedId === row.id
        const done = await attempt(`Could not remove ${row.name}`, async () => {
          await this.forget(path)
          return true
        })
        if (done) {
          if (wasSelected) void this.$router.push('/')
          this.toast({ kind: 'success', title: `Removed “${row.name}” from Jellybean` })
        }
        this.deleteBusy = false
        this.deleting = null
        return
      }
      if (!row?.id) return
      const id = row.id
      this.deleteBusy = true
      const wasSelected = this.selectedId === id
      const done = await attempt(`Could not delete ${row.name}`, async () => {
        await this.remove(id)
        return true
      })
      if (done) {
        if (wasSelected) void this.$router.push('/')
        this.toast({ kind: 'success', title: `Moved “${row.name}” to the Trash` })
      }
      this.deleteBusy = false
      this.deleting = null
    },
    openSortMenu(event: MouseEvent) {
      const rect = (event.currentTarget as HTMLElement).getBoundingClientRect()
      this.sortMenu = { open: true, x: rect.left, y: rect.bottom + 4 }
    },
  },
})
</script>

<style scoped>
.vm-list__tools {
  display: flex;
  align-items: center;
  gap: var(--space-1);
  padding: 0 0 var(--space-2);
}
.vm-list__search {
  position: relative;
  display: flex;
  align-items: center;
  flex: 1;
  min-width: 0;
}
.vm-list__search-icon {
  position: absolute;
  left: 8px;
  width: 14px;
  height: 14px;
  color: var(--text-faint);
  pointer-events: none;
}
.vm-list__search input {
  width: 100%;
  height: 28px;
  padding: 0 var(--space-2) 0 28px;
  border: 1px solid transparent;
  border-radius: var(--radius-md);
  background: var(--surface-active);
  color: var(--text);
  font: inherit;
  font-size: var(--text-base);
}
.vm-list__search input::placeholder {
  color: var(--text-faint);
}
.vm-list__search input:focus-visible {
  outline: none;
  border-color: var(--accent);
  box-shadow: var(--focus-ring);
}
.vm-list:focus {
  outline: none;
}
.vm-list:focus-visible :deep(.vm-item--selected) {
  box-shadow: inset 0 0 0 2px var(--accent);
}
.vm-list {
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.vm-list__note {
  margin: var(--space-2) var(--space-3);
  font-size: var(--text-sm);
  color: var(--text-faint);
}
</style>
