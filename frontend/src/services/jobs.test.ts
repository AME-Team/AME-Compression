import { strict as assert } from 'node:assert'
import test from 'node:test'

import { audioOutputPath, mapJobView, DESKTOP_ONLY_MESSAGE, isTauriRuntime } from './jobs.ts'
import type { JobView } from './jobs.ts'

const view = (patch: Partial<JobView>): JobView => ({
  id: 7,
  label: 'movie.mp4',
  state: 'running',
  progress: 0.25,
  cancel_requested: false,
  message: null,
  output_bytes: null,
  target_size_achieved: null,
  kind: 'video',
  ...patch,
})

void test('a running job maps to the progress bar', () => {
  const job = mapJobView(view({}))
  assert.equal(job.id, 'n7')
  assert.equal(job.status, 'running')
  assert.equal(job.progress?.percent, 25)
  assert.equal(job.result, null)
  assert.equal(job.type, 'video')
  assert.equal(job.filename, 'movie.mp4')
})

void test('a finished job carries its size and target outcome', () => {
  const job = mapJobView(
    view({ state: 'completed', progress: 1, output_bytes: 1234, target_size_achieved: true }),
  )
  assert.equal(job.status, 'success')
  const result = job.result
  assert.ok(result)
  assert.equal(result.output_size, 1234)
  assert.equal(result.target_size_achieved, true)
})

void test('a queued job has no progress yet', () => {
  const job = mapJobView(view({ state: 'queued', progress: null }))
  assert.equal(job.status, 'pending')
  assert.equal(job.progress, null)
})

void test('a cancelled job is shown as failed', () => {
  const job = mapJobView(view({ state: 'cancelled' }))
  assert.equal(job.status, 'failed')
})

void test('an audio job keeps its kind', () => {
  assert.equal(mapJobView(view({ kind: 'audio' })).type, 'audio')
})

void test('the browser build has no native queue', () => {
  assert.equal(isTauriRuntime(), false)
  assert.ok(DESKTOP_ONLY_MESSAGE.includes('デスクトップ'))
})

void test('cancelling a Flask job is refused by the native adapter', async () => {
  const { cancelJob } = await import('./jobs.ts')
  await assert.rejects(cancelJob('42'), /ネイティブキューにありません/)
})

void test('the audio output name sits next to the input', () => {
  assert.equal(audioOutputPath('/tmp/tone.m4a'), '/tmp/tone_compressed.mp3')
  assert.equal(audioOutputPath('C:/clips/tone.wav'), 'C:/clips/tone_compressed.mp3')
})
