import { mockIPC } from '@tauri-apps/api/mocks'
import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'

import type { Coverage, MaskingRules } from '../api/masking'
import MaskingView from './MaskingView.vue'

const coverage: Coverage = {
  hidden: [{ column: 'app_db.users.email', kind: 'email' }],
  hiddenCount: 1,
  excepted: ['app_db.products.name'],
  openTexts: ['app_db.users.note'],
  openCount: 1,
}

let calls: [string, unknown][] = []
let failure: unknown = null
let view: VueWrapper

beforeEach(() => {
  vi.useFakeTimers()
  calls = []
  failure = null
  mockIPC((command, args) => {
    calls.push([command, args])
    if (command === 'load_masking') {
      return {
        rules: [{ pattern: '*email*', kind: 'email' }],
        exceptions: ['app_db.products.name'],
      } satisfies MaskingRules
    }
    if (failure) throw failure
    return command === 'preview_masking' ? coverage : null
  })
})
afterEach(() => {
  view.unmount()
  vi.useRealTimers()
})

async function show(offFor: number | null = null) {
  view = mount(MaskingView, { props: { offFor } })
  await settle()
}

async function settle() {
  await flushPromises()
  await vi.advanceTimersByTimeAsync(250)
  await flushPromises()
}

async function click(text: string) {
  const found = view.findAll('button').find((button) => button.text() === text)
  if (!found) throw new Error(`no button "${text}" in: ${view.text()}`)
  await found.trigger('click')
  await settle()
}

function last(command: string) {
  return calls.filter(([name]) => name === command).at(-1)?.[1]
}

test('masking is turned off only after a second question', async () => {
  await show()
  expect(view.text()).toContain('Personal data is hidden from agents')
  await click('Show real values for 30 minutes…')
  expect(view.emitted('turnOff')).toBeUndefined()
  await click('Show real values')

  expect(view.emitted('turnOff')).toHaveLength(1)
})

test('shows how long masking stays off, and turns it on at once', async () => {
  await show(65_000)
  expect(view.text()).toContain('Agents see REAL values')
  expect(view.text()).toContain('1:05')
  await click('Hide personal data now')

  expect(view.emitted('turnOn')).toHaveLength(1)
})

test('shows what the rules do to the real columns', async () => {
  await show()

  for (const part of [
    'Hidden: 1',
    'app_db.users.email as i***@***.com',
    'Shown because of an exception: 1',
    'app_db.products.name',
    'Text that no rule hides: 1',
    'app_db.users.note',
  ]) {
    expect(view.text()).toContain(part)
  }
})

test('a column is shown or hidden with one click, and saved with another', async () => {
  await show()
  await click('Show to agents')
  await click('Hide again')
  await click('Hide')
  const form = {
    rules: [
      { pattern: '*email*', kind: 'email' },
      { pattern: 'note', kind: 'secret' },
    ],
    exceptions: ['app_db.users.email'],
  }
  expect(last('preview_masking')).toEqual({ form })
  expect(last('save_masking')).toBeUndefined()
  expect(view.text()).toContain('Not saved yet')

  await click('Save')
  expect(last('save_masking')).toEqual({ form })
  expect(view.text()).toContain('Saved')
})

test('a wrong rule is explained', async () => {
  await show()
  failure = { kind: 'other', message: 'no spaces: a pattern is a column name' }
  await view.find('li input').setValue('no spaces')
  await settle()

  expect(view.find('[role=alert]').text()).toBe('No spaces: a pattern is a column name.')
})
