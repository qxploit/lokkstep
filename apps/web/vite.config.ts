// Vite config for the Lokkstep web app (also the UI of the Tauri desktop app).
import tailwindcss from '@tailwindcss/vite'
import { defineConfig } from 'vite'
import solid from 'vite-plugin-solid'

export default defineConfig({
  plugins: [solid(), tailwindcss()],
  // Fixed port so the Tauri shell always knows where the dev server is.
  server: { port: 5173, strictPort: true },
  // Tauri reads its own env vars (TAURI_*) in addition to Vite's.
  envPrefix: ['VITE_', 'TAURI_ENV_'],
})
