<script setup lang="ts">
import { onMounted, ref } from 'vue'

const props = defineProps<{ label: string; name?: string; text?: string; danger?: boolean }>()
const emit = defineEmits<{ cancel: []; confirm: [name: string] }>()
const input = ref<HTMLInputElement>()
const cancel = ref<HTMLButtonElement>()
const answer = ref(props.name ?? '')
onMounted(() => {
  if (input.value) {
    input.value.focus()
    input.value.select()
  } else cancel.value?.focus()
})
</script>

<template>
  <div class="scrim" @click.self="emit('cancel')">
    <form
      class="confirm"
      role="dialog"
      aria-modal="true"
      aria-labelledby="dialog-title"
      @submit.prevent="emit('confirm', answer.trim())"
    >
      <h3 id="dialog-title">{{ label }}</h3>
      <input
        v-if="name !== undefined"
        ref="input"
        v-model="answer"
        aria-label="名称"
        maxlength="200"
        required
      />
      <p v-else>{{ text }}</p>
      <footer>
        <button ref="cancel" type="button" class="small-button" @click="emit('cancel')">
          取消
        </button>
        <button
          class="primary"
          :class="{ destructive: danger }"
          :disabled="name !== undefined && !answer.trim()"
        >
          {{ danger ? label : '确定' }}
        </button>
      </footer>
    </form>
  </div>
</template>
