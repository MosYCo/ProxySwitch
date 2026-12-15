export type RefreshTask = () => unknown
export type RefreshKey = "projects" | "health" | "routes" | "settings" | "history"

export interface RefreshCoordinator {
  run: (key: RefreshKey) => Promise<void>
}

// Several backend events can describe one operation (for example an
// environment switch followed by health results). Requests made within the
// short window share one fetch, but every request is counted: a request that
// arrives while a fetch is in flight always triggers a trailing fetch. Reusing
// only the older Promise would let a pre-change snapshot become the final
// state when a slow request overlaps a new operation.
export function createRefreshCoordinator(tasks: Record<RefreshKey, RefreshTask>, windowMs = 30): RefreshCoordinator {
  const requested = new Map<RefreshKey, number>()
  const completed = new Map<RefreshKey, number>()
  const running = new Map<RefreshKey, Promise<void>>()

  const run = (key: RefreshKey) => {
    requested.set(key, (requested.get(key) ?? 0) + 1)
    const existing = running.get(key)
    if (existing) return existing
    const promise = (async () => {
      try {
        await new Promise<void>(resolve => { setTimeout(resolve, windowMs) })
        while ((completed.get(key) ?? 0) < (requested.get(key) ?? 0)) {
          const target = requested.get(key) ?? 0
          await tasks[key]()
          completed.set(key, target)
        }
      } finally {
        running.delete(key)
      }
    })()
    running.set(key, promise)
    return promise
  }

  return { run }
}
