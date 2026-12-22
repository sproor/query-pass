<script setup lang="ts">
defineProps<{ tabs: { key: number; title: string; running: boolean }[]; active: number }>()
const emit = defineEmits<{ select: [key: number]; close: [key: number]; add: [] }>()
</script>

<template>
  <div class="tabs" role="tablist" aria-label="Queries">
    <div v-for="tab in tabs" :key="tab.key" class="tab" :class="{ active: tab.key === active }">
      <button role="tab" :aria-selected="tab.key === active" @click="emit('select', tab.key)">
        {{ tab.title }}<span v-if="tab.running" class="muted"> running…</span>
      </button>
      <button class="close" :aria-label="`Close ${tab.title}`" @click="emit('close', tab.key)">
        ×
      </button>
    </div>
    <button class="add" aria-label="New query" title="New query" @click="emit('add')">+</button>
  </div>
</template>

<style scoped>
.tabs {
  display: flex;
  gap: 2px;
  overflow-x: auto;
}

.tab {
  display: flex;
  flex: none;
  border-bottom: 2px solid transparent;
}

.active {
  border-color: var(--accent);
}

button {
  border: 0;
  border-radius: 4px;
  background: none;
  white-space: nowrap;
}

.active [role='tab'] {
  font-weight: 600;
}

.close,
.add {
  padding: 5px 8px;
  color: var(--muted);
}
</style>
