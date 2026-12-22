<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue'

import {
  EXPOSED,
  isOpenToOthers,
  isThisComputer,
  saveConnection,
  toCommandError,
  type CommandError,
  type ConnectionSettings,
  type Tls,
} from '../api/connections'

const props = defineProps<{
  /** `null` for a new connection. */
  settings: ConnectionSettings | null
}>()
const emit = defineEmits<{ saved: []; cancel: [] }>()

const old = props.settings
const form = reactive({
  name: old?.name ?? '',
  environment: old?.environment ?? 'prod',
  host: old?.host ?? '',
  port: old?.port ?? 3306,
  user: old?.user ?? '',
  password: '',
  usesTunnel: old?.tunnel != null,
  tunnel: old?.tunnel ?? '',
  tls: old?.tls.mode ?? 'required',
  caFile: old?.tls.mode === 'requiredWithCa' ? old.tls.caFile : '',
  availableToAgents: old?.availableToAgents ?? false,
})
const busy = ref(false)
const error = ref<CommandError | null>(null)

/** Only decides what the form offers. Rust checks it again and has the last word. */
const canBeLocal = computed(() => !form.usesTunnel && isThisComputer(form.host))
watch(canBeLocal, (possible) => {
  if (!possible) form.environment = 'prod'
})
/** Without encryption everybody on the way could read the password. */
const isExposed = computed(() =>
  isOpenToOthers({ host: form.host, tunnel: form.usesTunnel ? form.tunnel : null }),
)
/** Where nobody else is on the way, a new connection needs none. The user's choice stays. */
const isChosen = ref(old !== null)
const suggested = computed(() =>
  form.usesTunnel || isThisComputer(form.host) ? 'off' : 'required',
)
watch(suggested, (suggested) => {
  if (!isChosen.value) form.tls = suggested
})
// An answer to the old values says nothing about the new ones.
watch(form, () => (error.value = null))

function tls(): Tls {
  return form.tls === 'requiredWithCa'
    ? { mode: 'requiredWithCa', caFile: form.caFile.trim() }
    : { mode: form.tls }
}

async function save(withoutCheck: boolean) {
  busy.value = true
  error.value = null
  const settings: ConnectionSettings = {
    id: old?.id ?? '',
    name: form.name,
    environment: form.environment,
    host: form.host,
    port: form.port,
    user: form.user,
    tunnel: form.usesTunnel ? form.tunnel : null,
    tls: tls(),
    availableToAgents: form.availableToAgents,
  }
  try {
    await saveConnection(settings, form.password === '' ? null : form.password, withoutCheck)
    form.password = ''
    emit('saved')
  } catch (failure) {
    error.value = toCommandError(failure)
  }
  busy.value = false
}
</script>

<template>
  <form @submit.prevent="save(false)">
    <h2>{{ old ? `Edit ${old.name}` : 'New connection' }}</h2>

    <!-- A change during the check would be lost without a word. -->
    <fieldset :disabled="busy">
      <label>
        Name
        <input v-model="form.name" name="name" required autocomplete="off" />
      </label>
      <div class="row">
        <label>
          Host
          <input
            v-model="form.host"
            name="host"
            required
            autocomplete="off"
            placeholder="db.example.com"
          />
        </label>
        <label class="port">
          Port
          <input v-model.number="form.port" name="port" type="number" min="1" max="65535" required />
        </label>
      </div>
      <div class="row">
        <label>
          Login
          <input v-model="form.user" name="user" required autocomplete="off" />
        </label>
        <label>
          Password
          <input
            v-model="form.password"
            name="password"
            type="password"
            :required="!old"
            autocomplete="off"
            :placeholder="old ? 'Leave empty to keep the saved one' : ''"
          />
        </label>
      </div>

      <label>
        Environment
        <select v-model="form.environment" name="environment">
          <option value="prod">Prod: agents ask you before every query</option>
          <option value="local" :disabled="!canBeLocal">Local: agents run queries at once</option>
        </select>
        <span v-if="!canBeLocal" class="muted">
          Local is only for a server on this computer, without a tunnel.
        </span>
      </label>

      <label class="check">
        <input v-model="form.usesTunnel" name="usesTunnel" type="checkbox" />
        Connect through an SSH tunnel
      </label>
      <label v-if="form.usesTunnel">
        SSH server
        <input
          v-model="form.tunnel"
          name="tunnel"
          required
          autocomplete="off"
          placeholder="user@gate.example.com"
        />
        <span class="muted">A host, or a name from ~/.ssh/config. Your keys and agent are used.</span>
      </label>

      <label>
        Encryption
        <select v-model="form.tls" name="tls" @change="isChosen = true">
          <option value="off">Off</option>
          <option value="required">Required</option>
          <option value="requiredWithCa">Required, with my own certificate authority</option>
        </select>
      </label>
      <p v-if="form.tls === 'off' && isExposed" class="warning" role="alert">{{ EXPOSED }}</p>
      <p v-else-if="form.tls === 'required' && isExposed" class="muted">
        The certificate of the server has to name this host. The one that MySQL makes for itself does
        not: use a tunnel, or give the server another certificate.
      </p>
      <label v-if="form.tls === 'requiredWithCa'">
        Path to the CA file
        <input v-model="form.caFile" name="caFile" required placeholder="/etc/ssl/certs/ca.pem" />
      </label>

      <label class="check">
        <input v-model="form.availableToAgents" name="availableToAgents" type="checkbox" />
        Available to AI agents, for reading only
      </label>
    </fieldset>

    <p v-if="error" class="error" role="alert">{{ error.message }}</p>
    <div class="actions">
      <button class="primary" type="submit" :disabled="busy">
        {{ busy ? 'Checking…' : 'Check and save' }}
      </button>
      <button v-if="error?.kind === 'checkFailed'" type="button" :disabled="busy" @click="save(true)">
        Save anyway
      </button>
      <button type="button" :disabled="busy" @click="emit('cancel')">Cancel</button>
    </div>
  </form>
</template>

<style scoped>
form,
label {
  display: grid;
  gap: 4px;
}

form,
fieldset {
  gap: 14px;
}

form {
  max-width: 640px;
}

fieldset {
  display: grid;
  min-width: 0;
  margin: 0;
  padding: 0;
  border: 0;
}

.row {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 12px;
}

.row:has(.port) {
  grid-template-columns: 1fr 110px;
}

.check {
  display: flex;
  gap: 8px;
  align-items: center;
}

.actions {
  display: flex;
  gap: 8px;
}
</style>
