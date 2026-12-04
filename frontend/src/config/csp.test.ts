import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { buildContentSecurityPolicy } from './csp.ts'

function parsePolicy(policy: string): Map<string, string[]> {
  const parsed = new Map<string, string[]>()
  for (const part of policy.split(';')) {
    const trimmed = part.trim()
    if (trimmed.length === 0) continue
    const [name, ...values] = trimmed.split(/\s+/)
    assert.ok(name, `directive name missing in "${part}"`)
    parsed.set(name, values)
  }
  return parsed
}

void test('both modes keep the renderer locked to same-origin scripts', () => {
  for (const dev of [true, false]) {
    const parsed = parsePolicy(buildContentSecurityPolicy({ dev }))
    assert.deepEqual(parsed.get('default-src'), ["'self'"])
    assert.deepEqual(parsed.get('script-src'), ["'self'"])
  }
})

void test('Google Fonts is allowed in both modes', () => {
  // Regression guard for Issue #282: without these two origins every woff2 fetch
  // is blocked and the UI falls back to a system font.
  for (const dev of [true, false]) {
    const parsed = parsePolicy(buildContentSecurityPolicy({ dev }))
    assert.deepEqual(parsed.get('style-src')?.includes('https://fonts.googleapis.com'), true)
    assert.deepEqual(parsed.get('font-src'), ["'self'", 'https://fonts.gstatic.com'])
  }
})

void test('dev-only relaxations stay out of the production policy', () => {
  const dev = parsePolicy(buildContentSecurityPolicy({ dev: true }))
  assert.deepEqual(dev.get('style-src'), [
    "'self'",
    'https://fonts.googleapis.com',
    "'unsafe-inline'",
  ])
  assert.deepEqual(dev.get('connect-src'), [
    "'self'",
    'http://127.0.0.1:5000',
    'http://localhost:5000',
    'http://localhost:5173',
    'ws://localhost:5173',
  ])

  const prod = parsePolicy(buildContentSecurityPolicy({ dev: false }))
  assert.deepEqual(prod.get('style-src'), ["'self'", 'https://fonts.googleapis.com'])
  assert.deepEqual(prod.get('connect-src'), [
    "'self'",
    'http://127.0.0.1:5000',
    'http://localhost:5000',
  ])
  const sources = [...prod.values()].flat()
  assert.equal(sources.includes('*'), false)
})

void test('every directive the renderer relies on is present', () => {
  const parsed = parsePolicy(buildContentSecurityPolicy({ dev: false }))
  assert.deepEqual(
    [...parsed.keys()],
    ['default-src', 'script-src', 'style-src', 'connect-src', 'img-src', 'font-src'],
  )
  assert.deepEqual(parsed.get('img-src'), ["'self'", 'data:'])
})

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null

/** Reads the policy the Tauri shell applies, so both deliveries stay in step. */
function readTauriSecurity(): { csp: string; devCsp: string } {
  const raw = readFileSync(new URL('../../../src-tauri/tauri.conf.json', import.meta.url), 'utf8')
  const config: unknown = JSON.parse(raw)
  if (!isRecord(config)) throw new Error('tauri.conf.json is not an object')
  const app = config['app']
  if (!isRecord(app)) throw new Error('app is missing from tauri.conf.json')
  const security = app['security']
  if (!isRecord(security)) throw new Error('app.security is missing from tauri.conf.json')
  const csp = security['csp']
  const devCsp = security['devCsp']
  if (typeof csp !== 'string' || typeof devCsp !== 'string') {
    throw new Error('app.security.csp / devCsp must be strings')
  }
  return { csp, devCsp }
}

/** The shell adds the IPC origins that the meta tag does not need. */
function withoutIpcOrigins(values: string[] | undefined): string[] {
  return (values ?? []).filter((value) => value !== 'ipc:' && value !== 'http://ipc.localhost')
}

void test('the Tauri shell ships the same policy as the meta tag', () => {
  const security = readTauriSecurity()
  const cases: readonly (readonly [string, boolean])[] = [
    [security.csp, false],
    [security.devCsp, true],
  ]
  for (const [policy, dev] of cases) {
    const tauri = parsePolicy(policy)
    const vite = parsePolicy(buildContentSecurityPolicy({ dev }))
    for (const [directive, expected] of vite) {
      const actual =
        directive === 'connect-src' ? withoutIpcOrigins(tauri.get(directive)) : tauri.get(directive)
      assert.deepEqual(actual, expected, `${directive} differs (dev=${String(dev)})`)
    }
  }
})

void test('the dev shell allows the Vite additions the builder emits', () => {
  // Guards the two values that used to diverge between csp.ts and devCsp.
  const devCsp = parsePolicy(readTauriSecurity().devCsp)
  assert.equal(devCsp.get('style-src')?.includes("'unsafe-inline'"), true)
  assert.equal(devCsp.get('connect-src')?.includes('http://localhost:5173'), true)
})
