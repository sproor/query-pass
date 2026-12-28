<script setup lang="ts">
import { nextTick, onBeforeUnmount, ref, useTemplateRef, type Ref } from 'vue'

import { askAgain, unaskedAgents, type UnaskedAgent } from './api/approval'
import { maskingOffFor, turnMaskingOff, turnMaskingOn } from './api/masking'
import SafeText from './components/SafeText.vue'
import { minutes } from './text'
import ActivityLogView from './views/ActivityLogView.vue'
import ConnectionsView from './views/ConnectionsView.vue'
import HistoryView from './views/HistoryView.vue'
import MaskingView from './views/MaskingView.vue'
import QueryView from './views/QueryView.vue'

type View = 'query' | 'history' | 'connections' | 'agents' | 'masking'
const VIEWS: { view: View; label: string }[] = [
  { view: 'query', label: 'Query' },
  { view: 'history', label: 'History' },
  { view: 'connections', label: 'Connections' },
  { view: 'agents', label: 'Agents' },
  { view: 'masking', label: 'Masking' },
]

const shown = ref<View>('query')
const query = useTemplateRef('query')

/** Milliseconds until masking comes back, or `null` if it is on. */
const offFor = ref<number | null>(null)
/** Agents that read `Prod` without a question. */
const unasked = ref<UnaskedAgent[]>([])
/** Each by itself: a failure of one must not hide what the other has to say. */
async function show<T>(state: Ref<T>, load: () => Promise<T>) {
  try {
    state.value = await load()
  } catch {
    // The next try comes in a second.
  }
}
async function loadState() {
  await Promise.all([show(offFor, maskingOffFor), show(unasked, unaskedAgents)])
}
void loadState()
const clock = setInterval(loadState, 1000)
onBeforeUnmount(() => clearInterval(clock))

async function turn(change: () => Promise<void>) {
  await change()
  await loadState()
}

async function openQuery(sql: string) {
  shown.value = 'query'
  await nextTick()
  query.value?.open(sql)
}
</script>

<template>
  <div class="app">
    <nav aria-label="Main">
      <button
        v-for="{ view, label } in VIEWS"
        :key="view"
        :aria-current="shown === view ? 'page' : undefined"
        @click="shown = view"
      >
        {{ label }}
      </button>
      <p v-if="offFor !== null" class="off" role="status">
        Agents see REAL personal data for {{ minutes(offFor) }}
        <button @click="turn(turnMaskingOn)">Hide it now</button>
      </p>
    </nav>
    <!-- Kept alive: running statements and their results live there. -->
    <QueryView
      v-show="shown === 'query'"
      ref="query"
      :visible="shown === 'query'"
      @open-connections="shown = 'connections'"
    />
    <div v-show="shown !== 'query'" class="page">
      <!-- What the user has entered there but not saved must not disappear. -->
      <KeepAlive :include="['ConnectionsView', 'MaskingView']">
        <HistoryView v-if="shown === 'history'" @open="openQuery" />
        <ConnectionsView v-else-if="shown === 'connections'" />
        <ActivityLogView v-else-if="shown === 'agents'" />
        <MaskingView
          v-else-if="shown === 'masking'"
          :off-for="offFor"
          @turn-off="turn(turnMaskingOff)"
          @turn-on="turn(turnMaskingOn)"
        />
      </KeepAlive>
    </div>
    <!-- At the bottom, so that “Run” and the tabs do not move under the mouse. -->
    <aside v-if="unasked.length > 0" class="unasked" role="status">
      <ul>
        <li v-for="(agent, index) in unasked" :key="index">
          “<SafeText :text="agent.agent" is-name />” may read {{ agent.connection }} without asking
          you. Time left: {{ minutes(agent.leftMs) }}
        </li>
      </ul>
      <button @click="turn(askAgain)">Ask me again</button>
    </aside>
  </div>
</template>

<style scoped>
.app {
  display: grid;
  grid-template: auto minmax(0, 1fr) auto / minmax(0, 1fr);
  height: 100%;
}

nav {
  display: flex;
  gap: 4px;
  padding: 6px 16px;
  border-bottom: 1px solid var(--line);
  background: var(--panel);
}

nav button {
  border: 0;
  background: none;
}

nav [aria-current] {
  background: var(--soft);
  font-weight: 600;
}

.off {
  display: flex;
  gap: 8px;
  align-items: center;
  margin-left: auto;
  color: var(--danger);
  font-weight: 600;
}

.off button {
  border: 1px solid currentColor;
}

.unasked {
  display: flex;
  gap: 12px;
  align-items: center;
  padding: 6px 16px;
  border-top: 1px solid var(--line);
  background: var(--panel);
  color: var(--prod);
  font-weight: 600;
}

/* Agents choose their names, and the button has to stay in sight. */
.unasked ul {
  min-width: 0;
  max-height: 6em;
  margin: 0;
  padding: 0;
  overflow: auto;
  overflow-wrap: anywhere;
  list-style: none;
}

.unasked button {
  flex: none;
  border: 1px solid currentColor;
}

.page {
  overflow: auto;
  /* Without a background of its own WebKit draws the text here bolder. */
  background: var(--page);
}
</style>
