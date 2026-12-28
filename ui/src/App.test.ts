import { mockIPC } from '@tauri-apps/api/mocks'
import { flushPromises, mount } from '@vue/test-utils'
import { expect, test, vi } from 'vitest'

import App from './App.vue'

// The real one needs a browser that measures text.
vi.mock('./components/SqlEditor.vue', () => import('./components/SqlEditor.fake'))

test('explains what to do when there is no connection yet', async () => {
  mockIPC((command) => {
    if (command === 'load_tabs') return { tabs: [], active: 0 }
    return command === 'masking_off_for' ? null : []
  })

  const app = mount(App)
  await flushPromises()

  expect(app.text()).toContain('There is no connection yet')

  await app.findAll('button').find((button) => button.text() === 'Connections')!.trigger('click')
  await flushPromises()
  expect(app.text()).toContain('Add your first MySQL connection')
})

test('says on every screen that agents see real values', async () => {
  const calls: string[] = []
  let left: number | null = 90_000
  mockIPC((command) => {
    calls.push(command)
    if (command === 'load_tabs') return { tabs: [], active: 0 }
    if (command === 'turn_masking_on') left = null
    return command === 'masking_off_for' ? left : []
  })
  const app = mount(App)
  await flushPromises()
  expect(app.text()).toContain('Agents see REAL personal data for 1:30')

  await app.findAll('button').find((button) => button.text() === 'Hide it now')!.trigger('click')
  await flushPromises()

  expect(calls).toContain('turn_masking_on')
  expect(app.text()).not.toContain('REAL')
  app.unmount()
})

test('says on every screen who reads without a question, and takes it back', async () => {
  const calls: string[] = []
  let unasked = [
    { agent: 'nice\u202e', connection: 'Main', leftMs: 3_540_000 },
    { agent: 'nice\u202e', connection: 'Reports', leftMs: 60_000 },
  ]
  mockIPC((command) => {
    calls.push(command)
    if (command === 'load_tabs') return { tabs: [], active: 0 }
    if (command === 'masking_off_for') return null
    if (command === 'ask_again') unasked = []
    return command === 'unasked_agents' ? unasked : []
  })
  const app = mount(App)
  await flushPromises()
  // The agent has chosen its name.
  const lines = app.findAll('aside li').map((line) => line.text().replace(/\s+/g, ' '))
  expect(lines).toEqual([
    '“nice\\u202e” may read Main without asking you. Time left: 59:00',
    '“nice\\u202e” may read Reports without asking you. Time left: 1:00',
  ])
  expect(app.text()).not.toContain('REAL')

  const again = () => app.findAll('button').find((button) => button.text() === 'Ask me again')
  await again()!.trigger('click')
  await flushPromises()
  expect(calls).toContain('ask_again')
  expect(again()).toBeUndefined()
  app.unmount()
})

test('one notice does not depend on the other', async () => {
  mockIPC((command) => {
    if (command === 'load_tabs') return { tabs: [], active: 0 }
    if (command === 'unasked_agents') throw new Error('sample')
    return command === 'masking_off_for' ? 90_000 : []
  })
  const app = mount(App)
  await flushPromises()

  expect(app.text()).toContain('Agents see REAL personal data for 1:30')
  app.unmount()
})

test('what is not saved is still there after a look at another view', async () => {
  let refuse: (error: unknown) => void = () => {}
  const calls: string[] = []
  mockIPC((command) => {
    calls.push(command)
    switch (command) {
      case 'load_tabs':
        return { tabs: [], active: 0 }
      case 'masking_off_for':
        return null
      case 'load_masking':
        return { rules: [], exceptions: [] }
      case 'preview_masking':
        return {
          hidden: [],
          hiddenCount: 0,
          excepted: [],
          openTexts: ['app_db.users.note'],
          openCount: 1,
        }
      case 'save_connection':
        return new Promise((_, reject) => (refuse = reject))
      default:
        return []
    }
  })
  const app = mount(App)
  const click = async (text: string) => {
    const shown = app.findAll('button').filter((button) => button.text() === text)
    await shown.at(-1)!.trigger('click')
    await flushPromises()
  }
  await flushPromises()

  await click('Connections')
  await click('Add connection')
  await app.find('[name=host]').setValue('db.example.com')
  await app.find('[name=password]').setValue('sample-password')
  await app.find('form').trigger('submit')
  await click('Query')
  refuse({ kind: 'checkFailed', message: 'the server refused the login' })
  await flushPromises()
  await click('Connections')
  expect(app.text()).toContain('the server refused the login')
  expect(app.find<HTMLInputElement>('[name=host]').element.value).toBe('db.example.com')

  await click('Masking')
  await vi.waitUntil(() => app.text().includes('app_db.users.note'))
  await click('Hide')
  await click('Query')
  await click('Masking')
  expect(app.text()).toContain('Not saved yet')
  expect(app.find<HTMLInputElement>('[aria-label="Rule 1"]').element.value).toBe('note')

  // Without unsaved rules the view shows what is saved now.
  await click('Discard changes')
  const loaded = () => calls.filter((command) => command === 'load_masking').length
  const before = loaded()
  await click('Query')
  await click('Masking')
  expect(loaded()).toBe(before + 1)
  app.unmount()
})
