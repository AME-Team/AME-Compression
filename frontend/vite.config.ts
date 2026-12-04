import { defineConfig, type Plugin } from 'vite'
import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'
import { buildContentSecurityPolicy } from './src/config/csp.ts'

function cspPlugin(): Plugin {
  return {
    name: 'vite-plugin-csp',
    transformIndexHtml(_, { server }) {
      return [
        {
          tag: 'meta',
          attrs: {
            'http-equiv': 'Content-Security-Policy',
            // The Tauri shell applies the same policy from
            // `app.security.csp` / `devCsp`; both come from
            // buildContentSecurityPolicy().
            content: buildContentSecurityPolicy({ dev: !!server }),
          },
          injectTo: 'head' as const,
        },
      ]
    },
  }
}

export default defineConfig({
  // Electron loads the built index.html over file://, where an absolute /assets
  // path resolves to the filesystem root and nothing loads (#284). Relative
  // asset URLs keep the dev server working and make the built page self-contained.
  base: './',
  plugins: [tailwindcss(), react(), cspPlugin()],
})
