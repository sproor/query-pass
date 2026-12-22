import { mount } from '@vue/test-utils'
import { expect, test } from 'vitest'

import App from './App.vue'

test('shows the name of the app', () => {
  expect(mount(App).text()).toBe('query-pass')
})
