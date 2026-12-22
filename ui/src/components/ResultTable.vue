<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, useTemplateRef } from 'vue'

import { toCommandError } from '../api/connections'
import { cellText, copyCells, type Cell } from '../api/query'

const props = defineProps<{ run: string; columns: string[]; rows: Cell[][] }>()

const ROW_HEIGHT = 26
/** Rows drawn above and below the visible part. */
const SPARE = 10
/** Column widths come from the first rows. */
const MEASURED = 100

const scroller = useTemplateRef('scroller')
const top = ref(0)
const height = ref(600)
/** Where the selection started and where it ends, as row and column. */
const anchor = ref<[number, number] | null>(null)
const focus = ref<[number, number] | null>(null)
const opened = shallowRef<{ name: string; cell: Cell } | null>(null)
const message = ref('')

const first = computed(() => Math.max(0, Math.floor(top.value / ROW_HEIGHT) - SPARE))
const count = computed(() => Math.ceil(height.value / ROW_HEIGHT) + 2 * SPARE)
const visible = computed(() => props.rows.slice(first.value, first.value + count.value))
const widths = computed(() => {
  const measured = props.rows.slice(0, MEASURED)
  const columns = props.columns.map((name, column) => {
    const lengths = measured.map((row) => shown(row[column] ?? null).length)
    const longest = lengths.reduce((a, b) => Math.max(a, b), name.length)
    return `${Math.min(Math.max(longest, 4), 40) + 3}ch`
  })
  return `${String(props.rows.length).length + 3}ch ${columns.join(' ')}`
})
const area = computed(() => {
  if (!anchor.value || !focus.value) return null
  const [a, b] = [anchor.value, focus.value]
  return {
    rows: [Math.min(a[0], b[0]), Math.max(a[0], b[0])] as [number, number],
    columns: [Math.min(a[1], b[1]), Math.max(a[1], b[1])] as [number, number],
  }
})

let watcher: ResizeObserver | null = null
onMounted(() => {
  watcher = new ResizeObserver(([entry]) => {
    if (entry) height.value = entry.contentRect.height
  })
  watcher.observe(scroller.value!)
  window.addEventListener('mouseup', release)
})
onBeforeUnmount(() => {
  watcher?.disconnect()
  window.removeEventListener('mouseup', release)
})

function shown(cell: Cell): string {
  if (cell === null) return 'NULL'
  return typeof cell === 'string' ? cell : `${cell.start}…`
}

function isSelected(row: number, column: number) {
  const found = area.value
  return (
    found !== null &&
    row >= found.rows[0] &&
    row <= found.rows[1] &&
    column >= found.columns[0] &&
    column <= found.columns[1]
  )
}

let pressed = false
function press(event: MouseEvent, row: number, column: number) {
  if (event.button !== 0) return
  pressed = true
  focus.value = [row, column]
  if (!event.shiftKey || !anchor.value) anchor.value = [row, column]
}

function drag(row: number, column: number) {
  if (pressed) focus.value = [row, column]
}

function release() {
  pressed = false
}

function selectRow(event: MouseEvent, row: number) {
  if (!event.shiftKey || !anchor.value) anchor.value = [row, 0]
  else anchor.value = [anchor.value[0], 0]
  focus.value = [row, props.columns.length - 1]
}

function selectAll() {
  anchor.value = [0, 0]
  focus.value = [props.rows.length - 1, props.columns.length - 1]
}

const STEPS: Record<string, [number, number]> = {
  ArrowUp: [-1, 0],
  ArrowDown: [1, 0],
  ArrowLeft: [0, -1],
  ArrowRight: [0, 1],
}

function key(event: KeyboardEvent) {
  const step = STEPS[event.key]
  if (step && focus.value) {
    const last = [props.rows.length - 1, props.columns.length - 1] as const
    const row = Math.min(Math.max(focus.value[0] + step[0], 0), last[0])
    const column = Math.min(Math.max(focus.value[1] + step[1], 0), last[1])
    focus.value = [row, column]
    if (!event.shiftKey) anchor.value = [row, column]
    follow(row)
  } else if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'a') {
    selectAll()
  } else if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'c') {
    void copy()
  } else if (event.key === 'Enter' && focus.value) {
    void open(...focus.value)
  } else {
    return
  }
  event.preventDefault()
}

/** Keeps the row in sight. The header covers the first one. */
function follow(row: number) {
  const box = scroller.value
  if (!box) return
  const start = row * ROW_HEIGHT
  if (start < box.scrollTop) box.scrollTop = start
  const end = start + 2 * ROW_HEIGHT
  if (end > box.scrollTop + box.clientHeight) box.scrollTop = end - box.clientHeight
}

async function copy() {
  const found = area.value
  if (!found) return
  try {
    await copyCells(props.run, found.rows, found.columns)
    const cells = (found.rows[1] - found.rows[0] + 1) * (found.columns[1] - found.columns[0] + 1)
    message.value = cells === 1 ? 'Copied 1 cell' : `Copied ${cells} cells`
  } catch (failure) {
    message.value = toCommandError(failure).message
  }
}

async function open(row: number, column: number) {
  const name = props.columns[column] ?? ''
  const cell = props.rows[row]?.[column] ?? null
  if (cell === null || typeof cell === 'string') {
    opened.value = { name, cell }
    return
  }
  try {
    opened.value = { name, cell: await cellText(props.run, row, column) }
  } catch (failure) {
    message.value = toCommandError(failure).message
  }
}
</script>

<template>
  <div class="result">
    <div
      ref="scroller"
      class="scroller"
      role="grid"
      aria-label="Rows"
      :aria-rowcount="rows.length"
      tabindex="0"
      :style="{ '--widths': widths }"
      @scroll="top = ($event.target as HTMLElement).scrollTop"
      @keydown="key"
    >
      <div class="row head" role="row">
        <button class="number" aria-label="Select all rows" @click="selectAll">#</button>
        <span v-for="(name, column) in columns" :key="column" role="columnheader" :title="name">
          {{ name }}
        </span>
      </div>
      <div class="body" :style="{ height: `${rows.length * ROW_HEIGHT}px` }">
        <div class="part" :style="{ top: `${first * ROW_HEIGHT}px` }">
          <div v-for="(row, index) in visible" :key="first + index" class="row" role="row">
            <span class="number" role="rowheader" @click="selectRow($event, first + index)">
              {{ first + index + 1 }}
            </span>
            <span
              v-for="(cell, column) in row"
              :key="column"
              role="gridcell"
              :class="{ missing: cell === null, selected: isSelected(first + index, column) }"
              @mousedown="press($event, first + index, column)"
              @mouseenter="drag(first + index, column)"
              @dblclick="open(first + index, column)"
              >{{ shown(cell) }}</span
            >
          </div>
        </div>
      </div>
    </div>
    <p v-if="rows.length === 0" class="muted">The query found no rows.</p>
    <p v-else class="muted" role="status">
      {{ message || 'Select cells and press Ctrl+C to copy. Double-click a cell to read all of it.' }}
    </p>
    <div v-if="opened" class="opened" role="dialog" :aria-label="opened.name">
      <header>
        <strong>{{ opened.name }}</strong>
        <span v-if="opened.cell !== null && typeof opened.cell !== 'string'" class="muted">
          The first {{ opened.cell.start.length.toLocaleString('en') }} of
          {{ opened.cell.length.toLocaleString('en') }} characters. Copy the cell to get all of it.
        </span>
        <button @click="opened = null">Close</button>
      </header>
      <pre :class="{ missing: opened.cell === null }">{{
        opened.cell !== null && typeof opened.cell !== 'string' ? opened.cell.start : shown(opened.cell)
      }}</pre>
    </div>
  </div>
</template>

<style scoped>
.result {
  display: grid;
  grid-template-rows: minmax(100px, 1fr) auto minmax(0, auto);
  gap: 4px;
  height: 100%;
  min-height: 0;
}

.scroller {
  overflow: auto;
  border: 1px solid var(--line);
  border-radius: 6px;
  background: var(--panel);
  font: 13px/25px var(--mono);
  user-select: none;
}

.row {
  display: grid;
  grid-template-columns: var(--widths);
  width: max-content;
  height: 26px;
}

.row > * {
  padding: 0 8px;
  border: 0;
  border-right: 1px solid var(--line);
  border-bottom: 1px solid var(--line);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  background: var(--panel);
}

.head {
  position: sticky;
  top: 0;
  z-index: 1;
  font-weight: 600;
}

.head > * {
  background: var(--soft);
}

.body {
  position: relative;
}

.part {
  position: absolute;
}

.row > .number {
  border-radius: 0;
  background: var(--soft);
  color: var(--muted);
  font: inherit;
  text-align: right;
  cursor: pointer;
}

.missing {
  color: var(--muted);
  font-style: italic;
}

.row > .selected {
  background: var(--selected);
}

.opened {
  display: grid;
  grid-template-rows: auto minmax(0, 1fr);
  max-height: 180px;
  gap: 6px;
  padding: 8px;
  border: 1px solid var(--line);
  border-radius: 6px;
  background: var(--panel);
}

.opened header {
  display: flex;
  gap: 12px;
  align-items: center;
}

.opened button {
  margin-left: auto;
}

pre {
  margin: 0;
  background: var(--panel);
  overflow: auto;
  font: 13px/1.5 var(--mono);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
</style>
