<script setup lang="ts">
import { computed, onActivated, onMounted, ref } from 'vue'

import {
  EXPOSED,
  checkConnection,
  deleteConnection,
  isOpenToOthers,
  listConnections,
  reorderConnections,
  toCommandError,
  type Connection,
} from '../api/connections'
import ConnectionForm from '../components/ConnectionForm.vue'
import RightsTable from '../components/RightsTable.vue'

const connections = ref<Connection[]>([])
const selectedId = ref<string | null>(null)
/** `null` when the form is closed, an empty id for a new connection. */
const editedId = ref<string | null>(null)
const deletingId = ref<string | null>(null)
const busy = ref(false)
const loaded = ref(false)
const error = ref('')

const selected = computed(() => connections.value.find((c) => c.settings.id === selectedId.value))
const edited = computed(() => connections.value.find((c) => c.settings.id === editedId.value))

onMounted(() => run(async () => {}))
// The view is kept. Meanwhile an agent or the query screen can have read the rights again.
onActivated(() => {
  if (loaded.value && !busy.value) void run(async () => {})
})

/** Does the work, shows its error and reads the list again. */
async function run(work: () => Promise<unknown>) {
  busy.value = true
  error.value = ''
  try {
    await work()
  } catch (failure) {
    error.value = toCommandError(failure).message
  }
  try {
    connections.value = await listConnections()
  } catch (failure) {
    error.value = toCommandError(failure).message
  }
  if (!selected.value) selectedId.value = connections.value[0]?.settings.id ?? null
  busy.value = false
  loaded.value = true
}

function move(index: number, by: number) {
  const order = connections.value.map((c) => c.settings.id)
  const [id] = order.splice(index, 1)
  if (id === undefined) return
  order.splice(index + by, 0, id)
  return run(() => reorderConnections(order))
}

function remove(id: string) {
  deletingId.value = null
  return run(() => deleteConnection(id))
}

async function saved() {
  const known = new Set(connections.value.map((c) => c.settings.id))
  const id = editedId.value
  editedId.value = null
  await run(async () => {})
  const added = connections.value.find((c) => !known.has(c.settings.id))
  selectedId.value = added?.settings.id ?? id
}

function select(id: string) {
  selectedId.value = id
  deletingId.value = null
}
</script>

<template>
  <main>
    <header>
      <h1>Connections</h1>
      <button class="primary" :disabled="editedId !== null" @click="editedId = ''">
        Add connection
      </button>
    </header>
    <p v-if="error" class="error" role="alert">{{ error }}</p>

    <div class="columns">
      <section aria-label="List of connections">
        <p v-if="loaded && connections.length === 0" class="muted">
          Add your first MySQL connection. The app then finds out which tables it can reach.
        </p>
        <ol>
          <li
            v-for="({ settings }, index) in connections"
            :key="settings.id"
            :class="{ selected: settings.id === selectedId }"
          >
            <button class="name" @click="select(settings.id)">
              <strong>{{ settings.name }}</strong>
              <span class="environment" :class="settings.environment">
                {{ settings.environment === 'prod' ? 'Prod' : 'Local' }}
              </span>
              <span class="muted">{{ settings.user }}@{{ settings.host }}:{{ settings.port }}</span>
            </button>
            <button
              :disabled="busy || index === 0"
              :aria-label="`Move ${settings.name} up`"
              @click="move(index, -1)"
            >
              ↑
            </button>
            <button
              :disabled="busy || index === connections.length - 1"
              :aria-label="`Move ${settings.name} down`"
              @click="move(index, 1)"
            >
              ↓
            </button>
          </li>
        </ol>
        <p v-if="connections.length > 1" class="muted">
          When several connections fit, a read goes to a read-only server if there is one.
          Otherwise the first in this list is used.
        </p>
      </section>

      <section v-if="editedId !== null" class="panel">
        <ConnectionForm
          :key="editedId"
          :settings="edited?.settings ?? null"
          @saved="saved"
          @cancel="editedId = null"
        />
      </section>
      <section v-else-if="selected" class="panel">
        <div class="actions">
          <h2>{{ selected.settings.name }}</h2>
          <button :disabled="busy" @click="run(() => checkConnection(selected!.settings.id))">
            {{ busy ? 'Working…' : 'Check again' }}
          </button>
          <button :disabled="busy" @click="editedId = selected.settings.id">Edit</button>
          <button
            v-if="deletingId !== selected.settings.id"
            class="danger"
            :disabled="busy"
            @click="deletingId = selected.settings.id"
          >
            Delete
          </button>
          <template v-else>
            <button class="danger" @click="remove(selected.settings.id)">
              Delete with its password
            </button>
            <button @click="deletingId = null">Keep</button>
          </template>
        </div>
        <p class="muted">
          {{
            selected.settings.availableToAgents
              ? 'AI agents can use this connection.'
              : 'AI agents cannot see this connection.'
          }}
        </p>
        <p
          v-if="selected.settings.tls.mode === 'off' && isOpenToOthers(selected.settings)"
          class="warning"
        >
          {{ EXPOSED }}
        </p>
        <RightsTable v-if="selected.rights" :rights="selected.rights" />
        <p v-else>This server was not checked yet, so no query can use it automatically.</p>
      </section>
    </div>
  </main>
</template>

<style scoped>
main {
  max-width: 1300px;
  margin: 0 auto;
  padding: 20px;
  display: grid;
  gap: 16px;
}

header {
  display: flex;
  justify-content: space-between;
  align-items: center;
}

.columns {
  display: grid;
  grid-template-columns: minmax(280px, 380px) minmax(0, 1fr);
  gap: 20px;
  align-items: start;
}

ol {
  list-style: none;
  margin: 0 0 10px;
  padding: 0;
  display: grid;
  gap: 6px;
}

li {
  display: flex;
  gap: 4px;
}

.name {
  flex: 1;
  min-width: 0;
  display: grid;
  grid-template-columns: 1fr auto;
  gap: 2px 8px;
  text-align: left;
}

.name strong,
.name .muted {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.name .muted {
  grid-column: 1 / -1;
}

.selected .name {
  border-color: var(--accent);
}

.environment {
  font-weight: 600;
}

.environment.prod {
  color: var(--prod);
}

.environment.local {
  color: var(--good);
}

.panel {
  display: grid;
  gap: 12px;
  padding: 16px;
  border: 1px solid var(--line);
  border-radius: 8px;
  background: var(--panel);
}

.actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  align-items: center;
}

.actions h2 {
  margin-right: auto;
}
</style>
