/**
 * Content-Security-Policy shared by the two places that deliver it to the
 * renderer: the Electron response header in `electron/main.ts` and the meta tag
 * that `vite.config.ts` injects. Both spelled the policy out by hand and listed
 * only 'self' for style-src and font-src, which blocked the Google Fonts
 * stylesheet and its woff2 files (Issue #282). One builder keeps the dev server
 * and the packaged app in step.
 */

/** Google Fonts serves the `@font-face` stylesheet itself from this origin. */
const FONT_STYLESHEET_ORIGIN = 'https://fonts.googleapis.com'

/** Google Fonts serves the woff2 binaries from this origin. */
const FONT_FILE_ORIGIN = 'https://fonts.gstatic.com'

/** Flask backend, addressed by both loopback spellings used across the app. */
const BACKEND_ORIGINS = ['http://127.0.0.1:5000', 'http://localhost:5000'] as const

/** Vite dev server plus its HMR websocket; only reachable in dev. */
const DEV_SERVER_ORIGINS = ['http://localhost:5173', 'ws://localhost:5173'] as const

export interface CspOptions {
  /** true while the Vite dev server serves the renderer. */
  readonly dev: boolean
}

export function buildContentSecurityPolicy({ dev }: CspOptions): string {
  // 'unsafe-inline' is dev-only: Vite and Tailwind inject <style> tags for hot
  // reload, whereas the production build ships one extracted stylesheet.
  const styleSrc = ["'self'", FONT_STYLESHEET_ORIGIN, ...(dev ? ["'unsafe-inline'"] : [])]

  const directives: readonly (readonly [string, readonly string[]])[] = [
    ['default-src', ["'self'"]],
    ['script-src', ["'self'"]],
    ['style-src', styleSrc],
    ['connect-src', ["'self'", ...BACKEND_ORIGINS, ...(dev ? DEV_SERVER_ORIGINS : [])]],
    ['img-src', ["'self'", 'data:']],
    ['font-src', ["'self'", FONT_FILE_ORIGIN]],
  ]

  return directives.map(([name, values]) => `${name} ${values.join(' ')}`).join('; ')
}
