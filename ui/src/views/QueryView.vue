<script setup lang="ts">
import {
  computed,
  nextTick,
  onBeforeUnmount,
  onMounted,
  ref,
  shallowReactive,
  shallowRef,
  watch,
} from 'vue'

import {
  asSentence,
  checkConnection,
  listConnections,
  toCommandError,
  type Connection,
  type Environment,
} from '../api/connections'
import {
  closeResult,
  confirmQuery,
  editorStructure,
  loadTabs,
  moreRows,
  prepareQuery,
  rejectQuery,
  saveCsv,
  saveTabs,
  stopQuery,
  type Cell,
  type Confirmation,
  type Finished,
  type NoConnection,
  type QueryRequest,
  type Structure,
} from '../api/query'
import ConfirmChange from '../components/ConfirmChange.vue'
import DatabaseChoice from '../components/DatabaseChoice.vue'
import EditorTabs from '../components/EditorTabs.vue'
import EnvironmentSwitch from '../components/EnvironmentSwitch.vue'
import ProfileMissing from '../components/ProfileMissing.vue'
import ProfilePicker from '../components/ProfilePicker.vue'
import ResultTable from '../components/ResultTable.vue'
import SqlEditor from '../components/SqlEditor.vue'
import TargetLine from '../components/TargetLine.vue'

const props = defineProps<{ visible: boolean }>()
const emit = defineEmits<{ openConnections: [] }>()

/** What the lower half of a tab shows. */
type Panel =
  | { kind: 'empty' }
  | { kind: 'running'; run: string; since: number; stopping: boolean }
  | { kind: 'confirm'; confirmation: Confirmation }
  | { kind: 'chooseDatabase'; databases: string[] }
  | { kind: 'noConnection'; reason: NoConnection }
  | { kind: 'refused'; reason: string }
  | { kind: 'finished'; run: string; result: Finished }

interface Asked {
  text: string
  environment: Environment
  profile: string
}

interface Tab {
  key: number
  title: string
  text: string
  panel: Panel
  /** The last one, to repeat it with an answer of the user. */
  request: QueryRequest | null
  /** What the user saw when they ran it. A question about anything else is not theirs. */
  asked: Asked | null
  /** The last answer of the user, only to offer it first the next time. */
  lastDatabase: string | null
  /** Rows are many, so Vue does not look into them. */
  rows: Cell[][]
  hasMore: boolean
  /** The server gives no more rows, although there are some. */
  isClosed: boolean
  loadingMore: boolean
  message: string
}

const tabs = ref<Tab[]>([])
const active = ref(0)
const editors = new Map<number, InstanceType<typeof SqlEditor>>()
const environment = ref<Environment>('prod')
const profile = ref('')
const connections = shallowRef<Connection[]>([])
const structure = shallowRef<Structure>({})
const error = ref('')
const checking = ref(false)
const now = ref(Date.now())
const loaded = ref(false)

const tab = computed(() => tabs.value.find((tab) => tab.key === active.value))
const place = computed(() => (environment.value === 'prod' ? 'Prod' : 'Local'))
const listed = computed(() =>
  tabs.value.map(({ key, title, panel }) => ({ key, title, running: panel.kind === 'running' })),
)

let lastKey = 0
function add(title: string, text: string): Tab {
  // Shallow: the panel and the rows are replaced, never changed inside.
  const added = shallowReactive<Tab>({
    key: ++lastKey,
    title,
    text,
    panel: { kind: 'empty' },
    request: null,
    asked: null,
    lastDatabase: null,
    rows: [],
    hasMore: false,
    isClosed: false,
    loadingMore: false,
    message: '',
  })
  tabs.value.push(added)
  return added
}

/** `Query 3` when `Query 1` and `Query 2` are there. */
function newTitle() {
  const taken = new Set(tabs.value.map((tab) => tab.title))
  let number = 1
  while (taken.has(`Query ${number}`)) number++
  return `Query ${number}`
}

function open(text: string) {
  active.value = add(newTitle(), text).key
}
defineExpose({ open })

function close(key: number) {
  const index = tabs.value.findIndex((tab) => tab.key === key)
  const closed = tabs.value[index]
  if (!closed) return
  leave(closed)
  tabs.value.splice(index, 1)
  editors.delete(key)
  if (tabs.value.length === 0) open('')
  else if (active.value === key) active.value = tabs.value[Math.max(0, index - 1)]!.key
}

/** The tab does not show its result or its question any more. */
function leave(tab: Tab) {
  const { panel } = tab
  if (panel.kind === 'running' || panel.kind === 'finished') quietly(closeResult(panel.run))
  if (panel.kind === 'confirm') quietly(rejectQuery(panel.confirmation.id))
  tab.rows = []
  tab.hasMore = false
  tab.isClosed = false
  tab.message = ''
}

/** Nothing depends on the answer, but an error must not disappear. */
function quietly(work: Promise<unknown>) {
  work.catch((failure: unknown) => (error.value = toCommandError(failure).message))
}

/** What the storage holds, as far as this view knows. */
let stored = ''
const state = () => tabs.value.map(({ title, text }) => ({ title, text }))
let isUnread = false

onMounted(async () => {
  try {
    const saved = await loadTabs()
    for (const { title, text } of saved.tabs) add(title, text)
    active.value = tabs.value[saved.active]?.key ?? 0
  } catch (failure) {
    isUnread = true
    error.value = toCommandError(failure).message
  }
  if (tabs.value.length === 0) open('')
  if (!tab.value) active.value = tabs.value[0]!.key
  stored = JSON.stringify([state(), active.value])
  loaded.value = true
})

watch(active, async (key) => {
  await nextTick()
  editors.get(key)?.focus()
})

let saving: ReturnType<typeof setTimeout> | undefined
watch([state, active], ([saved]) => {
  const now = JSON.stringify([saved, active.value])
  if (!loaded.value || now === stored) return
  // The tabs of the user are still in the storage. Empty ones must not replace them.
  if (isUnread && saved.every(({ text }) => text.trim() === '')) return
  stored = now
  clearTimeout(saving)
  const index = tabs.value.findIndex((tab) => tab.key === active.value)
  saving = setTimeout(() => quietly(saveTabs({ tabs: saved, active: Math.max(0, index) })), 300)
})

// Connections may have changed on their own screen.
let isFirst = true
watch(
  () => props.visible,
  async (visible) => {
    if (!visible) return
    await loadConnections()
    if (isFirst) environment.value = connections.value[0]?.settings.environment ?? 'prod'
    isFirst = false
    await loadStructure()
  },
  { immediate: true },
)
watch(environment, () => {
  profile.value = ''
  return loadStructure()
})

async function loadConnections() {
  try {
    connections.value = await listConnections()
    const ids = connections.value.map((c) => c.settings.id)
    if (profile.value && !ids.includes(profile.value)) profile.value = ''
  } catch (failure) {
    error.value = toCommandError(failure).message
  }
}

async function loadStructure() {
  const asked = environment.value
  try {
    const found = await editorStructure(asked)
    if (asked === environment.value) structure.value = found
  } catch (failure) {
    error.value = toCommandError(failure).message
  }
}

const clock = setInterval(() => (now.value = Date.now()), 200)
onBeforeUnmount(() => clearInterval(clock))
function seconds(since: number) {
  return Math.max(0, (now.value - since) / 1000).toFixed(1)
}

function run() {
  const current = tab.value
  const editor = editors.get(active.value)
  if (!current || !editor || current.panel.kind === 'running') return
  const { text, cursor, selection } = editor.current()
  current.asked = { text, environment: environment.value, profile: profile.value }
  return ask(current, {
    run: '',
    text,
    cursor,
    selection,
    environment: environment.value,
    profile: profile.value || null,
    database: null,
  })
}

/** Runs the same statement again with an answer of the user. */
function again(tab: Tab, answer: Partial<QueryRequest>) {
  if (tab.request) return ask(tab, { ...tab.request, ...answer })
}

function start(tab: Tab): string {
  leave(tab)
  const run = crypto.randomUUID()
  tab.panel = { kind: 'running', run, since: Date.now(), stopping: false }
  return run
}

/** Whether the tab still waits for this run. It may have been closed. */
function waitsFor(tab: Tab, run: string) {
  return tab.panel.kind === 'running' && tab.panel.run === run && tabs.value.includes(tab)
}

/** Whether the user still sees what they have run. */
function isCurrent({ asked, text }: Tab) {
  return (
    asked?.text === text &&
    asked.environment === environment.value &&
    asked.profile === profile.value
  )
}

// The answer would run something else than the user sees.
watch([() => tabs.value.map(({ text }) => text), environment, profile], () => {
  for (const tab of tabs.value) {
    const isAsking = ['chooseDatabase', 'noConnection'].includes(tab.panel.kind)
    if (isAsking && !isCurrent(tab)) cancel(tab)
  }
})

async function ask(tab: Tab, request: QueryRequest) {
  const run = start(tab)
  tab.request = { ...request, run }
  tab.lastDatabase = request.database ?? tab.lastDatabase
  try {
    const prepared = await prepareQuery({ ...request, run })
    if (!waitsFor(tab, run)) {
      if (prepared.kind === 'confirm') quietly(rejectQuery(prepared.confirmation.id))
      return
    }
    if (prepared.kind === 'finished') return show(tab, run, prepared.result)
    if (prepared.kind !== 'refused' && prepared.kind !== 'confirm' && !isCurrent(tab)) {
      const reason = 'the statement or its connection was changed meanwhile: run it again'
      tab.panel = { kind: 'refused', reason }
      return
    }
    switch (prepared.kind) {
      case 'unknownTables':
      case 'notCovered':
      case 'pickProfile':
        tab.panel = { kind: 'noConnection', reason: prepared }
        return
      default:
        tab.panel = prepared
    }
  } catch (failure) {
    if (waitsFor(tab, run)) tab.panel = { kind: 'refused', reason: toCommandError(failure).message }
  }
}

async function confirm(tab: Tab, confirmation: Confirmation) {
  // Not a rejection: the confirmation is about to be used.
  tab.panel = { kind: 'empty' }
  const run = start(tab)
  try {
    const result = await confirmQuery(confirmation.id, run)
    if (waitsFor(tab, run)) show(tab, run, result)
  } catch (failure) {
    if (waitsFor(tab, run)) tab.panel = { kind: 'refused', reason: toCommandError(failure).message }
  }
}

function cancel(tab: Tab) {
  leave(tab)
  tab.panel = { kind: 'empty' }
}

function show(tab: Tab, run: string, result: Finished) {
  if (result.outcome.kind === 'rows') {
    tab.rows = result.outcome.rows
    tab.hasMore = result.outcome.hasMore
  }
  tab.panel = { kind: 'finished', run, result }
}

function stop(tab: Tab) {
  if (tab.panel.kind !== 'running') return
  tab.panel = { ...tab.panel, stopping: true }
  quietly(stopQuery(tab.panel.run))
}

async function more(tab: Tab, run: string) {
  tab.loadingMore = true
  tab.message = ''
  const isShown = () => tab.panel.kind === 'finished' && tab.panel.run === run
  try {
    const page = await moreRows(run)
    if (isShown()) {
      tab.rows = [...tab.rows, ...page.rows]
      tab.hasMore = page.hasMore
    }
  } catch (failure) {
    if (isShown()) {
      tab.message = toCommandError(failure).message
      tab.isClosed = true
    }
  }
  tab.loadingMore = false
}

async function save(tab: Tab, run: string) {
  try {
    const path = await saveCsv(run)
    if (path) tab.message = `Saved to ${path}`
  } catch (failure) {
    tab.message = toCommandError(failure).message
  }
}

/** Reads the rights of every connection here again and repeats the statement. */
async function recheck(tab: Tab) {
  checking.value = true
  const { request, panel } = tab
  const asked = tab.request?.environment ?? environment.value
  const here = connections.value.filter((c) => c.settings.environment === asked)
  const failures: string[] = []
  await Promise.all(
    here.map(({ settings }) =>
      checkConnection(settings.id).catch((failure: unknown) => {
        failures.push(`${settings.name}: ${toCommandError(failure).message}`)
      }),
    ),
  )
  error.value = failures.join('. ')
  await loadConnections()
  await loadStructure()
  checking.value = false
  // Meanwhile the user can have run something else here. Repeating that would stop it, and could
  // make a change twice.
  if (tab.request === request && tab.panel === panel && tabs.value.includes(tab)) {
    return again(tab, {})
  }
}

function rowCount(tab: Tab) {
  const count = tab.rows.length.toLocaleString('en')
  if (tab.rows.length === 1 && !tab.hasMore) return '1 row'
  return tab.hasMore ? `First ${count} rows` : `${count} rows`
}

const RECHECKS = {
  changed: 'The rights were read again and have changed. Run the query once more.',
  same: 'The rights were read again and are the same.',
  failed: 'The rights could not be read again.',
}

const editorRef = (key: number) => (editor: unknown) => {
  if (editor) editors.set(key, editor as InstanceType<typeof SqlEditor>)
}
</script>

<template>
  <main :class="environment">
    <header>
      <EnvironmentSwitch v-model="environment" />
      <ProfilePicker v-model="profile" :connections="connections" :environment="environment" />
      <button
        v-if="tab?.panel.kind !== 'running'"
        class="run"
        title="Ctrl+Enter"
        :disabled="!tab"
        @click="run"
      >
        Run on {{ place }}
      </button>
      <button v-else class="danger" :disabled="tab.panel.stopping" @click="stop(tab)">
        {{ tab.panel.stopping ? 'Stopping…' : 'Stop' }}
      </button>
      <span class="muted">Ctrl+Enter runs the selection or the statement at the cursor.</span>
    </header>
    <p v-if="error" class="error" role="alert">
      {{ error }} <button @click="error = ''">Dismiss</button>
    </p>
    <EditorTabs
      :tabs="listed"
      :active="active"
      @select="active = $event"
      @close="close"
      @add="open('')"
    />
    <div class="editors">
      <SqlEditor
        v-for="{ key, text } in tabs"
        v-show="key === active"
        :key="key"
        :ref="editorRef(key)"
        :text="text"
        :structure="structure"
        @change="tabs.find((tab) => tab.key === key)!.text = $event"
        @run="run"
      />
    </div>

    <section v-if="tab" class="panel" aria-label="Result">
      <p v-if="connections.length === 0 && loaded && tab.panel.kind === 'empty'">
        There is no connection yet.
        <button class="primary" @click="emit('openConnections')">Add a connection</button>
      </p>
      <p v-else-if="tab.panel.kind === 'empty'" class="muted">Results appear here.</p>
      <p v-else-if="tab.panel.kind === 'running'">
        {{ tab.panel.stopping ? 'Stopping' : 'Running' }} for {{ seconds(tab.panel.since) }} s…
      </p>
      <template v-else-if="tab.panel.kind === 'refused'">
        <h2>Nothing has run</h2>
        <p class="error" role="alert">{{ asSentence(tab.panel.reason) }}</p>
      </template>
      <DatabaseChoice
        v-else-if="tab.panel.kind === 'chooseDatabase'"
        :key="tab.key"
        :databases="tab.panel.databases"
        :last="tab.lastDatabase"
        @choose="again(tab, { database: $event })"
      />
      <ProfileMissing
        v-else-if="tab.panel.kind === 'noConnection'"
        :reason="tab.panel.reason"
        :environment="tab.request?.environment ?? environment"
        :connections="connections"
        :busy="checking"
        @pick="again(tab, { profile: $event })"
        @recheck="recheck(tab)"
        @open-connections="emit('openConnections')"
      />
      <template v-else-if="tab.panel.kind === 'confirm'">
        <!-- Behind another view nobody would see it, and it would still lock the window. -->
        <ConfirmChange
          v-if="visible"
          :key="tab.panel.confirmation.id"
          :confirmation="tab.panel.confirmation"
          @confirm="confirm(tab, tab.panel.confirmation)"
          @cancel="cancel(tab)"
        />
      </template>
      <template v-else>
        <div class="summary" role="status">
          <template v-if="tab.panel.result.outcome.kind === 'rows'">
            <strong>{{ rowCount(tab) }}</strong>
            <button
              v-if="tab.hasMore && !tab.isClosed"
              :disabled="tab.loadingMore"
              @click="more(tab, tab.panel.run)"
            >
              {{ tab.loadingMore ? 'Loading…' : 'Load 1,000 more' }}
            </button>
            <button v-if="tab.rows.length > 0" @click="save(tab, tab.panel.run)">
              Save as CSV
            </button>
          </template>
          <strong v-else-if="tab.panel.result.outcome.kind === 'done'" class="done">
            Done. Rows affected: {{ tab.panel.result.outcome.affected.toLocaleString('en') }}
          </strong>
          <strong v-else-if="tab.panel.result.outcome.kind === 'stopped'">Stopped</strong>
          <strong v-else-if="tab.panel.result.outcome.kind === 'unknown'" class="unknown">
            Result unknown
          </strong>
          <strong v-else class="error">Failed</strong>
          <span class="muted">{{ (tab.panel.result.tookMs / 1000).toFixed(2) }} s</span>
          <TargetLine :target="tab.panel.result.target" />
        </div>
        <p v-if="tab.message" role="status">{{ tab.message }}</p>

        <template v-if="tab.panel.result.outcome.kind === 'rows'">
          <p v-if="tab.panel.result.outcome.leftOut" class="muted">
            The server sent more than this. Only the first 1,000 rows of its first result are kept.
          </p>
          <ResultTable
            :key="tab.panel.run"
            class="table"
            :run="tab.panel.run"
            :columns="tab.panel.result.outcome.columns"
            :rows="tab.rows"
          />
        </template>
        <p v-else-if="tab.panel.result.outcome.kind === 'done'">
          {{ tab.panel.result.outcome.info }}
        </p>
        <p v-else-if="tab.panel.result.outcome.kind === 'stopped'">
          The server has stopped the statement.
        </p>
        <p v-else-if="tab.panel.result.outcome.kind === 'unknown'" class="unknown" role="alert">
          {{ asSentence(tab.panel.result.outcome.message) }}
        </p>
        <template v-else>
          <p class="error" role="alert">{{ asSentence(tab.panel.result.outcome.message) }}</p>
          <p v-if="tab.panel.result.outcome.recheck">
            {{ RECHECKS[tab.panel.result.outcome.recheck] }}
          </p>
        </template>
      </template>
    </section>
  </main>
</template>

<style scoped>
main {
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-width: 0;
  min-height: 0;
  padding: 10px 16px;
  border-top: 5px solid var(--good);
}

main.prod {
  border-top-color: var(--prod);
}

header {
  display: flex;
  flex-wrap: wrap;
  gap: 12px;
  align-items: center;
}

.run {
  border-color: var(--good);
  background: var(--good);
  color: var(--on-good);
  font-weight: 600;
}

.prod .run {
  border-color: var(--prod);
  background: var(--prod);
  color: var(--on-prod);
}

.editors {
  flex: 2 1 0;
  min-height: 120px;
  border: 1px solid var(--line);
  border-radius: 6px;
  overflow: hidden;
}

.panel {
  flex: 3 1 0;
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-height: 160px;
  overflow: auto;
}

.summary {
  display: flex;
  flex-wrap: wrap;
  gap: 6px 12px;
  align-items: center;
}

.table {
  flex: 1;
}

.done {
  color: var(--good);
}

.unknown {
  color: var(--prod);
}
</style>
