<script setup lang="ts">
import { closeCompletion } from '@codemirror/autocomplete'
import { MySQL, sql, type SQLNamespace } from '@codemirror/lang-sql'
import { HighlightStyle, syntaxHighlighting } from '@codemirror/language'
import { Compartment, Prec } from '@codemirror/state'
import { EditorView, keymap } from '@codemirror/view'
import { tags } from '@lezer/highlight'
import { basicSetup } from 'codemirror'
import { onBeforeUnmount, onMounted, useTemplateRef, watch } from 'vue'

import type { Structure } from '../api/query'

const props = defineProps<{ text: string; structure: Structure }>()
const emit = defineEmits<{ change: [text: string]; run: [] }>()

const host = useTemplateRef('host')
const language = new Compartment()
let view: EditorView | null = null

/** Colours from `style.css`, so they follow the light and the dark theme. */
const colours = HighlightStyle.define([
  { tag: tags.keyword, color: 'var(--accent)', fontWeight: '600' },
  { tag: [tags.string, tags.special(tags.string)], color: 'var(--good)' },
  { tag: [tags.number, tags.bool, tags.null], color: 'var(--prod)' },
  { tag: tags.comment, color: 'var(--muted)', fontStyle: 'italic' },
])
const look = EditorView.theme({
  '&': { height: '100%', backgroundColor: 'var(--panel)' },
  '&.cm-focused': { outline: 'none' },
  '.cm-scroller': { fontFamily: 'var(--mono)', lineHeight: '1.5' },
  '.cm-content': { caretColor: 'var(--text)' },
  '.cm-cursor': { borderLeftColor: 'var(--text)' },
  '.cm-gutters': {
    backgroundColor: 'var(--panel)',
    color: 'var(--muted)',
    borderRight: '1px solid var(--line)',
  },
  '.cm-activeLine, .cm-activeLineGutter': { backgroundColor: 'var(--soft)' },
  '&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground':
    { backgroundColor: 'var(--selected)' },
  '.cm-tooltip, .cm-panels': {
    backgroundColor: 'var(--panel)',
    color: 'var(--text)',
    border: '1px solid var(--line)',
  },
  '.cm-tooltip-autocomplete > ul > li[aria-selected]': {
    backgroundColor: 'var(--accent)',
    color: 'var(--on-accent)',
  },
})

/** Tables are suggested with and without their database. */
function mysql() {
  // A dot in a name would mean a level of its own.
  const plain = (name: string) => name.replaceAll('.', '\\.')
  const schema: Record<string, SQLNamespace> = {}
  for (const [database, tables] of Object.entries(props.structure)) {
    const inside: Record<string, string[]> = {}
    for (const [table, columns] of Object.entries(tables)) {
      inside[plain(table)] = columns
      schema[plain(table)] ??= columns
    }
    schema[plain(database)] = inside
  }
  return sql({ dialect: MySQL, schema, upperCaseKeywords: true })
}

onMounted(() => {
  view = new EditorView({
    parent: host.value!,
    doc: props.text,
    extensions: [
      Prec.highest(
        keymap.of([
          {
            key: 'Mod-Enter',
            run: (editor) => {
              closeCompletion(editor)
              emit('run')
              return true
            },
          },
        ]),
      ),
      basicSetup,
      language.of(mysql()),
      syntaxHighlighting(colours),
      look,
      EditorView.contentAttributes.of({ 'aria-label': 'SQL' }),
      EditorView.updateListener.of((update) => {
        if (update.docChanged) emit('change', update.state.doc.toString())
      }),
    ],
  })
})

watch(
  () => props.structure,
  () => view?.dispatch({ effects: language.reconfigure(mysql()) }),
)

onBeforeUnmount(() => view?.destroy())

/** The text with the cursor and the selection in it, counted in UTF-16 code units. */
function current() {
  const state = view!.state
  const { from, to, head, empty } = state.selection.main
  const selection: [number, number] | null = empty ? null : [from, to]
  return { text: state.doc.toString(), cursor: head, selection }
}

defineExpose({ current, focus: () => view?.focus() })
</script>

<template>
  <div ref="host" class="editor"></div>
</template>

<style scoped>
.editor {
  height: 100%;
  min-height: 0;
  overflow: hidden;
}
</style>
