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
