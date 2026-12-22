<script setup lang="ts">
import { nextTick, ref, useTemplateRef } from 'vue'

import ConnectionsView from './views/ConnectionsView.vue'
import HistoryView from './views/HistoryView.vue'
import QueryView from './views/QueryView.vue'

type View = 'query' | 'history' | 'connections'
const VIEWS: { view: View; label: string }[] = [
  { view: 'query', label: 'Query' },
  { view: 'history', label: 'History' },
  { view: 'connections', label: 'Connections' },
]

const shown = ref<View>('query')
const query = useTemplateRef('query')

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
    </nav>
    <!-- Kept alive: running statements and their results live there. -->
    <QueryView
      v-show="shown === 'query'"
      ref="query"
      :visible="shown === 'query'"
      @open-connections="shown = 'connections'"
    />
    <div v-if="shown !== 'query'" class="page">
      <HistoryView v-if="shown === 'history'" @open="openQuery" />
      <ConnectionsView v-else />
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

.page {
  overflow: auto;
}
</style>
