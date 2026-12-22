<script setup lang="ts">
import type { Environment } from '../api/connections'

defineProps<{ environment: Environment }>()
</script>

<template>
  <span class="badge" :class="environment">{{ environment === 'prod' ? 'Prod' : 'Local' }}</span>
</template>

<style scoped>
.badge {
  padding: 1px 8px;
  border-radius: 6px;
  font-weight: 600;
}

.prod {
  background: var(--prod);
  color: var(--on-prod);
}

.local {
  background: var(--good);
  color: var(--on-good);
}
</style>
