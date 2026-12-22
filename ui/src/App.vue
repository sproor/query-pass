<script setup lang="ts">
import { nextTick, onBeforeUnmount, ref, useTemplateRef } from 'vue'

import { maskingOffFor, turnMaskingOff, turnMaskingOn } from './api/masking'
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
async function loadMasking() {
  try {
    offFor.value = await maskingOffFor()
  } catch {
    // The next try comes in a second.
  }
}
void loadMasking()
const clock = setInterval(loadMasking, 1000)
onBeforeUnmount(() => clearInterval(clock))

async function turn(change: () => Promise<void>) {
  await change()
  await loadMasking()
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
  </div>
</template>

<style scoped>
.app {
  display: grid;
  grid-template: auto minmax(0, 1fr) / minmax(0, 1fr);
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

.page {
  overflow: auto;
  /* Without a background of its own WebKit draws the text here bolder. */
  background: var(--page);
}
</style>
