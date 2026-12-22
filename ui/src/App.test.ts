import { mockIPC } from '@tauri-apps/api/mocks'
import { flushPromises, mount } from '@vue/test-utils'
import { expect, test, vi } from 'vitest'

import App from './App.vue'

// The real one needs a browser that measures text.
vi.mock('./components/SqlEditor.vue', () => import('./components/SqlEditor.fake'))

test('explains what to do when there is no connection yet', async () => {
  mockIPC((command) => (command === 'load_tabs' ? { tabs: [], active: 0 } : []))

  const app = mount(App)
  await flushPromises()

  expect(app.text()).toContain('There is no connection yet')

  await app.findAll('button').find((button) => button.text() === 'Connections')!.trigger('click')
  await flushPromises()
  expect(app.text()).toContain('Add your first MySQL connection')
})
