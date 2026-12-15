import test from 'node:test'
import assert from 'node:assert/strict'
import { loadTypeScript } from './load-typescript.mjs'

const { layoutRows, visibleRowRange } = await loadTypeScript('../src/lib/virtualRows.ts')

test('layout uses measured heights and the estimate for the rest', () => {
  const layout = layoutRows(['a', 'b', 'c'], { b: 40 }, 100)
  assert.deepEqual(layout.rows.map(row => [row.key, row.top, row.height]), [['a', 0, 100], ['b', 100, 40], ['c', 140, 100]])
  assert.equal(layout.total, 240)
  assert.deepEqual(layoutRows([], {}, 100), { rows: [], total: 0 })
})

test('visible range covers intersecting rows plus overscan', () => {
  const { rows } = layoutRows(['a', 'b', 'c', 'd'], { a: 50, b: 50, c: 50, d: 50 }, 50)
  assert.deepEqual(visibleRowRange(rows, 0, 100, 0), { start: 0, end: 2 })
  assert.deepEqual(visibleRowRange(rows, 0, 100, 1), { start: 0, end: 3 })
  assert.deepEqual(visibleRowRange(rows, 75, 100, 0), { start: 1, end: 4 })
  assert.deepEqual(visibleRowRange(rows, 75, 100, 2), { start: 0, end: 4 })
})

test('an empty or over-scrolled list stays bounded', () => {
  assert.deepEqual(visibleRowRange([], 100, 100, 3), { start: 0, end: 0 })
  const { rows } = layoutRows(['a', 'b'], { a: 50, b: 50 }, 50)
  assert.deepEqual(visibleRowRange(rows, 500, 100, 0), { start: 2, end: 2 })
  assert.deepEqual(visibleRowRange(rows, 500, 100, 1), { start: 1, end: 2 })
  assert.deepEqual(visibleRowRange(rows, 0, 0, 0), { start: 0, end: 1 })
})
