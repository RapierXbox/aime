import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'
import path from 'path'
import { gmailMock } from './devtools/gmailMock.ts'

export default defineConfig({
  plugins: [react(), tailwindcss(), gmailMock()],
  resolve: {
    alias: {
      '@': path.resolve(__dirname, './src'),
    },
  },
})
