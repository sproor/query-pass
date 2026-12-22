import { defineComponent, h, ref } from 'vue'

/** Stands in for the editor in tests: a plain text field with the cursor at its end. */
export default defineComponent({
  props: { text: { type: String, required: true }, structure: { type: Object, required: true } },
  emits: ['change', 'run'],
  setup(props, { emit, expose }) {
    const text = ref(props.text)
    expose({
      current: () => ({ text: text.value, cursor: text.value.length, selection: null }),
      focus: () => {},
    })
    return () =>
      h('textarea', {
        value: text.value,
        onInput: (event: Event) => {
          text.value = (event.target as HTMLTextAreaElement).value
          emit('change', text.value)
        },
      })
  },
})
