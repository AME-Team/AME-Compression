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
            // The Electron main process emits the same policy as a response
            // header; both come from buildContentSecurityPolicy().
            content: buildContentSecurityPolicy({ dev: !!server }),
          },
          injectTo: 'head' as const,
        },
      ]
    },
  }
}

export default defineConfig({
  plugins: [tailwindcss(), react(), cspPlugin()],
})
