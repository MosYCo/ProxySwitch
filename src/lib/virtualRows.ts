export interface RowMetric {
  key: string
  top: number
  height: number
}

export interface RowLayout {
  rows: RowMetric[]
  total: number
}

// Build one absolute-positioned row per key. Measured heights win; rows that
// have not rendered yet use the estimate until the ResizeObserver reports.
export function layoutRows(keys: readonly string[], heights: Record<string, number>, estimate: number): RowLayout {
  const rows: RowMetric[] = []
  let total = 0
  for (const key of keys) {
    const height = heights[key] ?? estimate
    rows.push({ key, top: total, height })
    total += height
  }
  return { rows, total }
}

function firstRowEndingAfter(rows: RowMetric[], offset: number) {
  let low = 0
  let high = rows.length - 1
  let found = rows.length
  while (low <= high) {
    const middle = (low + high) >> 1
    if (rows[middle].top + rows[middle].height > offset) {
      found = middle
      high = middle - 1
    } else {
      low = middle + 1
    }
  }
  return found
}

function firstRowStartingAtOrAfter(rows: RowMetric[], offset: number) {
  let low = 0
  let high = rows.length - 1
  let found = rows.length
  while (low <= high) {
    const middle = (low + high) >> 1
    if (rows[middle].top >= offset) {
      found = middle
      high = middle - 1
    } else {
      low = middle + 1
    }
  }
  return found
}

// Only the rows intersecting the viewport (plus overscan) need to exist in the
// DOM. The returned end index is exclusive.
export function visibleRowRange(rows: RowMetric[], scrollTop: number, viewportHeight: number, overscan: number) {
  if (rows.length === 0) return { start: 0, end: 0 }
  const top = Math.max(0, scrollTop)
  const bottom = top + Math.max(viewportHeight, 1)
  const start = Math.max(0, firstRowEndingAfter(rows, top) - overscan)
  const end = Math.min(rows.length, Math.max(start, firstRowStartingAtOrAfter(rows, bottom)) + overscan)
  return { start, end }
}
