import assert from 'node:assert/strict'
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
