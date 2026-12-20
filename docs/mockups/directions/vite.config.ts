import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'
import { defineConfig } from 'vite'
import { viteSingleFile } from 'vite-plugin-singlefile'
import { fileURLToPath } from 'node:url'

export default defineConfig(({ mode }) => ({
  plugins: [react(), tailwindcss(), mode === 'mockup' && viteSingleFile()],
  build: { license: mode === 'mockup' },
  resolve: { alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) } },
}))
