import { useCallback, useEffect, useReducer, useRef, useState } from "react"
import { listen } from "@tauri-apps/api/event"
import { logApi, type LogClearResult, type LogCursors, type LogEntry, type LogPage, type LogSource } from "@/api"
import { createEventSubscription } from "@/lib/eventSubscription"
import { initialLogState, logPageNeedsReconcile, logStateReducer, nextLogWatermark } from "@/lib/logPresentation"
import { appEvents } from "@/lib/appEvents"

const PAGE_SIZE = 500

export function useLogEntries(limit = 500) {
  const [state, dispatch] = useReducer(logStateReducer, initialLogState)
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [connected, setConnected] = useState(false)
  const [subscriptionError, setSubscriptionError] = useState<string | null>(null)
  const [clearing, setClearing] = useState<LogSource | null>(null)
  const request = useRef(0)
  const generation = useRef(0)
  // Highest id for which a page request has delivered every entry still in the
  // cache. Live events update the window but never move this watermark: an
  // event stream can skip an id, and only a page can prove what was missed.
  const synced = useRef(0)
  const capacity = useRef<number | null>(null)
  const cleared = useRef<LogCursors>({ runtime: 0, caddy: 0 })
  const refreshInFlight = useRef<Promise<void> | null>(null)
  const syncInFlight = useRef<Promise<void> | null>(null)
  useEffect(() => { dispatch({ type: "configure", limit }) }, [limit])

  const applyPage = useCallback((page: LogPage) => {
    const entries = Array.isArray(page.entries) ? page.entries : []
    cleared.current = {
      runtime: Math.max(cleared.current.runtime, page.cleared_through?.runtime ?? 0),
      caddy: Math.max(cleared.current.caddy, page.cleared_through?.caddy ?? 0),
    }
    if (typeof page.capacity === "number" && page.capacity > 0) capacity.current = page.capacity
    synced.current = nextLogWatermark(page, synced.current)
    dispatch({ type: "merge", entries, clearedThrough: cleared.current })
  }, [])

  const applyClear = useCallback((result: LogClearResult) => {
    const sources: LogSource[] = result.source ? [result.source] : ["runtime", "caddy"]
    for (const source of sources) cleared.current[source] = Math.max(cleared.current[source], result.through_id)
    // `through_id` is the buffer-wide last id, so it cannot advance the page
    // watermark: entries from the other source between the watermark and it
    // may still need to be requested after a reconnect or event gap.
    dispatch({ type: "clear", result })
  }, [])

  const refresh = useCallback(() => {
    if (refreshInFlight.current) return refreshInFlight.current
    const current = ++generation.current
    const sequence = ++request.current
    setLoading(true)
    const promise = (async () => {
      try {
        let after = 0
        for (let index = 0; index < 20; index++) {
          const page = await logApi.getPage(after)
          if (current !== generation.current) return
          applyPage(page)
          if (!page.has_more) break
          after = page.entries.at(-1)?.id ?? page.latest_id
        }
        if (sequence === request.current) setError(null)
      } catch (caught) {
        if (sequence === request.current) setError(caught instanceof Error ? caught.message : String(caught))
      } finally {
        if (sequence === request.current) setLoading(false)
      }
    })()
    refreshInFlight.current = promise
    void promise.finally(() => { if (refreshInFlight.current === promise) refreshInFlight.current = null })
    return promise
  }, [applyPage])

  const sync = useCallback(() => {
    if (syncInFlight.current) return syncInFlight.current
    if (synced.current === 0 || capacity.current === null) return refresh()
    const current = generation.current
    const promise = (async () => {
      try {
        let after = synced.current
        for (let index = 0; index < 20; index++) {
          const page = await logApi.getPage(after, PAGE_SIZE)
          if (current !== generation.current) return
          if (logPageNeedsReconcile(page, after, capacity.current, cleared.current)) {
            await refresh()
            return
          }
          applyPage(page)
          if (page.entries.length === 0 || !page.has_more) return
          after = page.entries.at(-1)?.id ?? after
        }
      } catch (caught) {
        if (current === generation.current) setError(caught instanceof Error ? caught.message : String(caught))
      }
    })()
    syncInFlight.current = promise
    void promise.finally(() => { if (syncInFlight.current === promise) syncInFlight.current = null })
    return promise
  }, [applyPage, refresh])

  useEffect(() => {
    void refresh()
    const interval = setInterval(() => void sync(), 15000)
    const onFocus = () => void sync()
    window.addEventListener("focus", onFocus)
    return () => { clearInterval(interval); window.removeEventListener("focus", onFocus) }
  }, [refresh, sync, limit])

  useEffect(() => {
    const pending: LogEntry[] = []
    let flush: ReturnType<typeof setTimeout> | undefined
    const unsubscribe = createEventSubscription({
      events: [appEvents.logCreated, appEvents.logsCleared],
      subscribe: (event, callback) => listen(event, (message) => callback(message.payload)),
      onEvent: (event, payload) => {
        if (event === appEvents.logsCleared) applyClear(payload as LogClearResult)
        else {
          pending.push(payload as LogEntry)
          flush ??= setTimeout(() => {
            dispatch({ type: "merge", entries: pending.splice(0) })
            flush = undefined
          }, 100)
        }
      },
      onStatus: (value) => { setConnected(value); if (value) { setSubscriptionError(null); void refresh() } },
      onError: (caught) => {
        setSubscriptionError(caught instanceof Error ? caught.message : String(caught))
        console.error("日志订阅失败，将自动重试:", caught)
      },
    })
    return () => { unsubscribe(); clearTimeout(flush) }
  }, [applyClear, refresh])

  const clear = useCallback(async (source: LogSource) => {
    setClearing(source)
    try { applyClear(await logApi.clear(source)) }
    finally { setClearing(null) }
  }, [applyClear])

  return { entries: state.entries, loading, error, connected, subscriptionError, clearing, refresh, clear }
}
