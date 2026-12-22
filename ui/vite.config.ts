import vue from '@vitejs/plugin-vue'
import { defineConfig } from 'vitest/config'

export default defineConfig({
  plugins: [vue()],
  clearScreen: false,
  build: { rolldownOptions: { input: ['index.html', 'approval.html'] } },
  server: { port: 5173, strictPort: true },
  test: { environment: 'happy-dom' },
})
