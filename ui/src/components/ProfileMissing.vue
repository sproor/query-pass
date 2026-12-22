<script setup lang="ts">
import { computed } from 'vue'

import { asSentence, type Connection, type Environment } from '../api/connections'
import type { NoConnection } from '../api/query'

const props = defineProps<{
  reason: NoConnection
  environment: Environment
  connections: Connection[]
  busy: boolean
}>()
const emit = defineEmits<{ pick: [id: string]; recheck: []; openConnections: [] }>()

const place = computed(() => (props.environment === 'prod' ? 'Prod' : 'Local'))
const here = computed(() =>
  props.connections.filter((c) => c.settings.environment === props.environment),
)
const unchecked = computed(() => ('unchecked' in props.reason ? props.reason.unchecked : []))
</script>

<template>
  <section>
    <template v-if="here.length === 0">
      <h2>There is no {{ place }} connection yet</h2>
      <button class="primary" @click="emit('openConnections')">Add a connection</button>
    </template>

    <template v-else-if="reason.kind === 'pickProfile'">
      <template v-if="reason.reason">
        <h2>The app cannot read this statement</h2>
        <p class="error">{{ asSentence(reason.reason) }}</p>
        <p>
          If it is a typo, correct it. If it is valid MySQL, pick the connection for it. You will
          see the statement once more before it runs.
        </p>
      </template>
      <template v-else>
        <h2>Pick the connection for this statement</h2>
        <p>
          The app cannot tell which tables it needs. You will see the statement once more before it
          runs.
        </p>
      </template>
      <div class="choices">
        <button v-for="{ settings } in here" :key="settings.id" @click="emit('pick', settings.id)">
          {{ settings.name }}
          <span class="muted">{{ settings.user }}@{{ settings.host }}</span>
        </button>
      </div>
    </template>

    <template v-else>
      <template v-if="reason.kind === 'unknownTables'">
        <h2>No {{ place }} connection knows this table</h2>
        <ul>
          <li v-for="table in reason.tables" :key="table">
            <code>{{ table }}</code>
          </li>
        </ul>
        <p>Check the spelling. If the table is new, check the connections again.</p>
      </template>
      <template v-else-if="reason.missing.length > 0">
        <h2>No {{ place }} connection has all the rights for this</h2>
        <table>
          <thead>
            <tr>
              <th>Connection</th>
              <th>What is missing</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="missing in reason.missing" :key="missing.name">
              <td>{{ missing.name }}</td>
              <td>
                <div v-if="missing.serverIsReadOnly">Its server is read-only</div>
                <div v-for="need in missing.needs" :key="need">
                  <code>{{ need }}</code>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </template>
      <h2 v-else>No {{ place }} connection was checked yet</h2>

      <p v-if="unchecked.length > 0">
        Never checked, so nothing is known about them: {{ unchecked.join(', ') }}.
      </p>
      <div class="choices">
        <button :disabled="busy" @click="emit('recheck')">
          {{ busy ? 'Checking…' : `Check ${place} connections again` }}
        </button>
      </div>
    </template>
  </section>
</template>

<style scoped>
section {
  display: grid;
  gap: 10px;
  justify-items: start;
}

ul {
  margin: 0;
}

th,
td {
  padding: 5px 24px 5px 0;
  border-bottom: 1px solid var(--line);
  text-align: left;
  vertical-align: top;
}

.choices {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
</style>
