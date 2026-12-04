import assert from 'node:assert/strict'
import { test } from 'node:test'
import {
  getApiUrl,
  getBackendStatus,
  onBackendCrashed,
  onFilesDropped,
  pathsFromSelection,
  selectFiles,
} from './desktop.ts'

void test('browser builds fall back to the loopback API URL', async () => {
  assert.equal(await getApiUrl(), 'http://localhost:5000/api')
})

void test('browser builds report the backend as stopped', async () => {
  assert.deepEqual(await getBackendStatus(), {
    running: false,
    healthy: false,
    port: 5000,
    error: null,
  })
})

void test('browser builds return no files from the dialog', async () => {
  assert.deepEqual(await selectFiles(), [])
})

void test('browser builds hand out subscriptions that never fire', () => {
  const stopCrash = onBackendCrashed(() => {
    assert.fail('a browser has no sidecar to crash')
  })
  stopCrash()
  const stopDrop = onFilesDropped(() => {
    assert.fail('a browser has no webview drag and drop event')
  })
  stopDrop()
})

void test('a cancelled dialog becomes an empty selection', () => {
  assert.deepEqual(pathsFromSelection(null), [])
  assert.deepEqual(pathsFromSelection(undefined), [])
})

void test('a confirmed dialog keeps the chosen paths', () => {
  assert.deepEqual(pathsFromSelection(['C:/videos/a.mp4']), ['C:/videos/a.mp4'])
})
