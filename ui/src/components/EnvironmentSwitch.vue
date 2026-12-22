<script setup lang="ts">
import type { Environment } from '../api/connections'

const environment = defineModel<Environment>({ required: true })

const CHOICES: { value: Environment; label: string }[] = [
  { value: 'prod', label: 'Prod' },
  { value: 'local', label: 'Local' },
]
</script>

<template>
  <div class="switch" role="radiogroup" aria-label="Environment">
    <label
      v-for="{ value, label } in CHOICES"
      :key="value"
      :class="[value, { chosen: environment === value }]"
    >
      <input v-model="environment" type="radio" name="environment" :value="value" />
      {{ label }}
    </label>
  </div>
</template>

<style scoped>
.switch {
  display: flex;
  border: 1px solid var(--line);
  border-radius: 6px;
  overflow: hidden;
}

label {
  padding: 5px 16px;
  font-weight: 600;
  color: var(--muted);
  cursor: pointer;
}

label:has(:focus-visible) {
  outline: 2px solid var(--accent);
  outline-offset: -2px;
}

input {
  position: absolute;
  opacity: 0;
  width: 0;
}

.prod.chosen {
  background: var(--prod);
  color: var(--on-prod);
}

.local.chosen {
  background: var(--good);
  color: var(--on-good);
}
</style>
