import test from 'node:test'
import assert from 'node:assert/strict'
import { loadTypeScript } from './load-typescript.mjs'

const { initialLogState, logStateReducer, logPageNeedsReconcile, nextLogWatermark, isRoutineLog, filterLogs, groupLogs, proxyRequest, filterRequests } = await loadTypeScript('../src/lib/logPresentation.ts')
const entry = (id, overrides = {}) => ({ id, timestamp: new Date(1700000000000 + id * 1000).toISOString(), level: 'INFO', category: 'caddy', message: 'entry', ...overrides })
const merge = (state, entries) => logStateReducer(state, { type: 'merge', entries })

test('snapshot refresh and live delivery merge without duplicates or lost events', () => {
  let state = merge(initialLogState, [entry(3)])
  state = merge(state, [entry(1), entry(2), entry(3)])
  state = merge(state, [entry(2), entry(4)])
  assert.deepEqual(state.entries.map(log => log.id), [1, 2, 3, 4])
})

test('clearing one stream rejects stale snapshots while keeping the other stream and new events', () => {
  let state = merge(initialLogState, [entry(1, { category: 'system' }), entry(2)])
  state = logStateReducer(state, { type: 'clear', result: { source: 'runtime', through_id: 2 } })
  state = merge(state, [entry(1, { category: 'system' }), entry(2), entry(3, { category: 'system' })])
  assert.deepEqual(state.entries.map(log => log.id), [2, 3])
  state = logStateReducer(state, { type: 'clear', result: { source: 'runtime', through_id: 1 } })
  assert.equal(state.clearedThrough.runtime, 2)
})

test('heavy Caddy traffic cannot evict the software stream', () => {
  const state = merge(initialLogState, [entry(1, { category: 'system' }), ...Array.from({ length: 800 }, (_, i) => entry(i + 2))])
  assert.equal(state.entries.length, 501)
  assert.equal(state.entries[0].id, 1)
  assert.equal(state.entries[1].id, 302)
})

test('incremental appends keep ids ordered, deduplicate snapshots and respect capacity', () => {
  let state = logStateReducer({ ...initialLogState, limit: 1 }, { type: 'merge', entries: [entry(1), entry(2, { category: 'system' })] })
  state = merge(state, [entry(3)])
  assert.deepEqual(state.entries.map(log => log.id), [2, 3])
  state = merge(state, [entry(2, { category: 'system' }), entry(3), entry(4), entry(5)])
  assert.deepEqual(state.entries.map(log => log.id), [2, 5])
  assert.equal(state.entries[0].category, 'system')
  assert.equal(state.entries[1].category, 'caddy')
})

test('a merge applies clear cursors delivered with a page', () => {
  let state = merge(initialLogState, [entry(1), entry(2), entry(3, { category: 'system' })])
  state = logStateReducer(state, { type: 'merge', entries: [], clearedThrough: { runtime: 0, caddy: 2 } })
  assert.deepEqual(state.entries.map(log => log.id), [3])
  assert.deepEqual(state.clearedThrough, { runtime: 0, caddy: 2 })
})

test('a cleared entry cannot resurrect from a delayed live batch or old snapshot', () => {
  const row = entry(5, { category: 'caddy', message: '/api?credential=private' })
  let state = merge(initialLogState, [row])
  state = logStateReducer(state, { type: 'clear', result: { source: 'caddy', through_id: 10 } })
  assert.deepEqual(state.entries, [])
  state = merge(state, [row, entry(11, { category: 'caddy' })])
  assert.deepEqual(state.entries.map(log => log.id), [11])
  state = logStateReducer(state, { type: 'merge', entries: [row], clearedThrough: { runtime: 0, caddy: 10 } })
  assert.deepEqual(state.entries.map(log => log.id), [11])
})

test('clear watermarks stay per source so the other stream is unaffected', () => {
  const caddy = entry(5, { category: 'caddy' })
  const runtime = entry(6, { category: 'system' })
  let state = merge(initialLogState, [caddy, runtime])
  state = logStateReducer(state, { type: 'clear', result: { source: 'caddy', through_id: 10 } })
  state = merge(state, [caddy, runtime])
  assert.deepEqual(state.entries.map(log => log.id), [6])
})

test('a pending batch dropped after a clear never reaches the window', () => {
  const stale = entry(7, { category: 'caddy' })
  const fresh = entry(12, { category: 'caddy' })
  let state = merge(initialLogState, [entry(1, { category: 'system' })])
  state = logStateReducer(state, { type: 'clear', result: { source: 'caddy', through_id: 10 } })
  state = merge(state, [stale, fresh])
  assert.deepEqual(state.entries.map(log => log.id), [1, 12])
})

test('the page watermark follows complete pages, not truncated ones or live events', () => {
  const page = (entries, hasMore, latest = 1200) => ({ entries, latest_id: latest, earliest_id: 1, capacity: 1000, cleared_through: { runtime: 0, caddy: 0 }, has_more: hasMore })
  const rows = [entry(501), entry(1000)]
  assert.equal(nextLogWatermark(page(rows, true), 500), 1000)
  assert.equal(nextLogWatermark(page([entry(1001), entry(1200)], false), 1000), 1200)
  // A complete page proves missing ids up to latest were cleared or evicted.
  assert.equal(nextLogWatermark(page([], false, 1200), 500), 1200)
  // An older snapshot cannot move the watermark backwards.
  assert.equal(nextLogWatermark(page([entry(20)], false, 600), 500), 600)
})

test('pages reconcile on capacity changes, unseen clears and eviction gaps', () => {
  const page = overrides => ({
    entries: [], latest_id: 100, earliest_id: 40, capacity: 1000,
    cleared_through: { runtime: 0, caddy: 0 }, has_more: false, ...overrides,
  })
  assert.equal(logPageNeedsReconcile(page({}), 50, 1000, { runtime: 0, caddy: 0 }), false)
  assert.equal(logPageNeedsReconcile(page({ capacity: 2000 }), 50, 1000, { runtime: 0, caddy: 0 }), true)
  assert.equal(logPageNeedsReconcile(page({ cleared_through: { runtime: 0, caddy: 60 } }), 50, 1000, { runtime: 0, caddy: 0 }), true)
  assert.equal(logPageNeedsReconcile(page({ earliest_id: 60 }), 50, 1000, { runtime: 0, caddy: 0 }), true)
  assert.equal(logPageNeedsReconcile(page({ earliest_id: 60 }), 0, null, { runtime: 0, caddy: 0 }), false)
  assert.equal(logPageNeedsReconcile(page({ earliest_id: null }), 50, 1000, { runtime: 0, caddy: 0 }), false)
})

test('only successful read-only admin polling and diagnostics are routine', () => {
  const probe = entry(1, { data: { logger: 'admin.api', msg: 'received request', method: 'GET', uri: '/config/' } })
  assert.equal(isRoutineLog(probe), true)
  assert.equal(isRoutineLog({ ...probe, data: { ...probe.data, method: 'POST', uri: '/load' } }), false)
  assert.equal(isRoutineLog({ ...probe, data: { ...probe.data, uri: '/config/apps/http/' } }), false)
  assert.equal(isRoutineLog({ ...probe, level: 'WARN' }), false)
  assert.equal(isRoutineLog({ ...probe, level: 'ERROR' }), false)
  assert.equal(isRoutineLog({ ...probe, data: { ...probe.data, status: 500 } }), false)
  assert.equal(filterLogs([probe], 'caddy', '', 'all', false).length, 0)
  assert.equal(filterLogs([probe], 'caddy', '', 'all', true).length, 1)
})

test('search includes raw error details and problem filtering includes failed proxy responses', () => {
  const logs = [entry(1, { data: { status: 502, error: 'upstream timeout' } }), entry(2, { category: 'system', level: 'WARN' }), entry(3)]
  assert.deepEqual(filterLogs(logs, 'caddy', 'timeout', 'problems', false).map(log => log.id), [1])
  assert.deepEqual(filterLogs(logs, 'runtime', '', 'problems', false).map(log => log.id), [2])
})

test('repeat groups preserve first and latest times without hiding changed failures', () => {
  const first = entry(1, { level: 'ERROR', data: { ts: 1, error: 'refused' } })
  const repeated = entry(2, { level: 'ERROR', data: { error: 'refused', ts: 2 } })
  const changed = entry(3, { level: 'ERROR', data: { ts: 3, error: 'timeout' } })
  const groups = groupLogs([first, repeated, changed, entry(4)], true)
  assert.equal(groups.length, 3)
  assert.equal(groups[0].count, 2)
  assert.equal(groups[0].firstTimestamp, first.timestamp)
  assert.equal(groups[0].log.id, repeated.id)
  assert.equal(groups[1].count, 1)
  assert.equal(groupLogs([first, repeated], false).length, 2)
})

test('proxy requests stay separate even when their paths and status codes match', () => {
  const logs = [entry(1, { data: { logger: 'http.log.access', request: { uri: '/api' }, status: 200 } }), entry(2, { data: { logger: 'http.log.access', request: { uri: '/api' }, status: 200 } })]
  assert.equal(groupLogs(logs, true).length, 2)
})

test('request details use captured route metadata and the original URI', () => {
  const log = entry(1, { data: { logger: 'http.log.access', cpt_metadata_encoding: 'url', cpt_project: encodeURIComponent('客服{project}+'), cpt_environment: encodeURIComponent('测试环境'), cpt_backend: encodeURIComponent('https://api.example.com/v2/'), cpt_original_uri: '/客服/users?q=1', request: { method: 'POST', uri: '/v2/users?q=1', remote_ip: '127.0.0.1' }, status: 201, duration: 0.032 } })
  const request = proxyRequest(log)
  assert.equal(request.project, '客服{project}+')
  assert.equal(request.environment, '测试环境')
  assert.equal(request.backend, 'https://api.example.com/v2/')
  assert.equal(request.uri, '/客服/users?q=1')
  assert.equal(request.method, 'POST')
  assert.equal(request.status, 201)
  assert.equal(request.durationMs, 32)
})

test('shared-port request filters preserve the environment recorded at request time', () => {
  const make = (id, project, environment, status) => proxyRequest(entry(id, { data: { logger: 'http.log.access', cpt_project: project, cpt_environment: environment, cpt_backend: `http://${environment}.example.com/`, request: { method: 'GET', uri: '/api' }, status } }))
  const requests = [make(1, 'one', 'dev', 200), make(2, 'two', 'dev', 502), make(3, 'one', 'stage', 201)]
  assert.deepEqual(filterRequests(requests, 'one', '', false).map(request => request.environment), ['dev', 'stage'])
  assert.deepEqual(filterRequests(requests, null, '', true).map(request => request.project), ['two'])
  assert.equal(filterRequests(requests, 'one', 'stage.example.com', false).length, 1)
})

test('legacy and unmatched requests are not attributed to a current project by guesswork', () => {
  const request = proxyRequest(entry(1, { data: { logger: 'http.log.access', request: { method: 'GET', uri: '/old/path' }, status: 404 } }))
  assert.equal(request.project, null)
  assert.equal(request.environment, null)
  assert.equal(request.uri, '/old/path')
  assert.equal(proxyRequest(entry(2, { data: { logger: 'admin.api', request: { method: 'GET', uri: '/config/' } } })), null)
})
