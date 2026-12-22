<script setup lang="ts">
import { computed } from 'vue'

import { pieces } from '../text'

const props = defineProps<{ text: string; isName?: boolean }>()
const parts = computed(() => pieces(props.text, props.isName).pieces)
</script>

<template>
  <bdo dir="ltr"
    ><template v-for="(part, index) in parts" :key="index"
      ><template v-if="part.kind === 'plain'">{{ part.text }}</template
      ><mark
        v-else
        :class="part.kind"
        :title="
          part.kind === 'hidden'
            ? 'Characters that cannot be seen'
            : 'Not plain Latin letters: they can look like others'
        "
        >{{ part.text }}</mark
      ></template
    ></bdo
  >
</template>

<style scoped>
mark {
  border-radius: 2px;
  color: inherit;
}

.hidden {
  background: var(--danger);
  color: var(--panel);
  font-weight: 600;
}

.foreign {
  background: var(--marked);
}
</style>
