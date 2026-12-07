/**
 * Content-Security-Policy shared by the meta tag that `vite.config.ts` injects
 * and the policy the Tauri shell applies (`app.security.csp` in
 * `src-tauri/tauri.conf.json`). One builder keeps the dev server and the
 * packaged app in step.
 *
 * フォントはアプリへ同梱している（`src/index.css` の @font-face）。外部
 * オリジンを許可しないため、`style-src` と `font-src` は `'self'` だけで
 * 足りる。以前は Google Fonts の 2 オリジンを許可していたが、通信ゼロを
 * 保証するために同梱へ切り替えた。
 */

/**
 * Tauri's IPC endpoints. The shell needs them; the policy is also injected as
 * a meta tag, which the webview enforces, so leaving them out made every
 * invoke() fall back to postMessage after a CSP error.
 */
const IPC_ORIGINS = ['ipc:', 'http://ipc.localhost'] as const

/** Vite dev server plus its HMR websocket; only reachable in dev. */
const DEV_SERVER_ORIGINS = ['http://localhost:5173', 'ws://localhost:5173'] as const

export interface CspOptions {
  /** true while the Vite dev server serves the renderer. */
  readonly dev: boolean
}

export function buildContentSecurityPolicy({ dev }: CspOptions): string {
  // 'unsafe-inline' is dev-only: Vite and Tailwind inject <style> tags for hot
  // reload, whereas the production build ships one extracted stylesheet.
  const styleSrc = ["'self'", ...(dev ? ["'unsafe-inline'"] : [])]

  const directives: readonly (readonly [string, readonly string[]])[] = [
    ['default-src', ["'self'"]],
    ['script-src', ["'self'"]],
    ['style-src', styleSrc],
    ['connect-src', ["'self'", ...IPC_ORIGINS, ...(dev ? DEV_SERVER_ORIGINS : [])]],
    ['img-src', ["'self'", 'data:']],
    ['font-src', ["'self'"]],
  ]

  return directives.map(([name, values]) => `${name} ${values.join(' ')}`).join('; ')
}
