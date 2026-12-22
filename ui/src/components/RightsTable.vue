<script setup lang="ts">
import { computed, ref } from 'vue'

import type { Access, Rights } from '../api/connections'

const props = defineProps<{ rights: Rights }>()

/** More rows would slow the window down. The filter finds the rest. */
const LIMIT = 300
const SIGNS: Record<Access, string> = { no: '–', partly: 'Partly', yes: 'Yes' }

const filter = ref('')
const found = computed(() => {
  const text = filter.value.trim().toLowerCase()
  return props.rights.tables.filter((t) => `${t.database}.${t.name}`.toLowerCase().includes(text))
})
const readable = computed(() => props.rights.tables.filter((t) => t.read !== 'no').length)
const changeable = computed(() => props.rights.tables.filter((t) => t.change !== 'no').length)
</script>

<template>
  <div class="rights">
    <p>
      MySQL {{ rights.serverVersion }}. Reads {{ readable }} and changes {{ changeable }} of
      {{ rights.tables.length }} tables.
      <strong v-if="rights.serverIsReadOnly">The server is read-only.</strong>
    </p>
    <input v-model="filter" type="search" placeholder="Find a table" aria-label="Find a table" />
    <div class="scroll">
      <table>
        <thead>
          <tr>
            <th>Table</th>
            <th>Read</th>
            <th>Change</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="table in found.slice(0, LIMIT)" :key="`${table.database}.${table.name}`">
            <td>
              <span class="muted">{{ table.database }}.</span>{{ table.name }}
              <span v-if="table.isView" class="muted">view</span>
              <div v-if="table.definitionIsHidden" class="muted">
                The login cannot read what this view is made of, so agents see it masked.
              </div>
            </td>
            <td :class="table.read">{{ SIGNS[table.read] }}</td>
            <td :class="table.change">{{ SIGNS[table.change] }}</td>
          </tr>
        </tbody>
      </table>
    </div>
    <p v-if="found.length > LIMIT" class="muted">
      {{ found.length - LIMIT }} more. Type a part of the name to find them.
    </p>
    <p v-else-if="found.length === 0" class="muted">No table matches.</p>
  </div>
</template>

<style scoped>
.rights {
  display: grid;
  gap: 10px;
}

.scroll {
  overflow: auto;
  max-height: 60vh;
}

table {
  width: 100%;
  border-collapse: collapse;
}

th,
td {
  padding: 5px 10px 5px 0;
  border-bottom: 1px solid var(--line);
  text-align: left;
  vertical-align: top;
}

th {
  position: sticky;
  top: 0;
  background: var(--panel);
}

.yes {
  color: var(--good);
}

.no {
  color: var(--muted);
}
</style>
