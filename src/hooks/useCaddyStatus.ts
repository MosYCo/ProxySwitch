import { useState, useEffect, useCallback, useRef } from "react"
import { caddyApi, proxyApi, type CaddyStatus, type ProjectStatus } from "@/api"

export function useCaddyStatus(refreshDeps?: () => void) {
  const [caddyStatus, setCaddyStatus] = useState<CaddyStatus | null>(null)
  const [proxyStatuses, setProxyStatuses] = useState<ProjectStatus[] | null>(null)
  const request = useRef(0)

  const fetchStatus = useCallback(async () => {
    // Engine process/admin reachability and per-route confirmation are separate
    // facts. Only the newest round may update the screen; an older poll must not
    // bring back a route result from before a switch, edit or reconnect.
    const current = ++request.current
    let caddy: CaddyStatus | null = null
    try { caddy = await caddyApi.getStatus() } catch { caddy = null }
    let statuses: ProjectStatus[] | null = null
    if (caddy?.reachable) {
      try { const value = await proxyApi.status(); statuses = Array.isArray(value) ? value : [] } catch { statuses = null }
    }
    if (current !== request.current) return
    setCaddyStatus(caddy)
    // An unreachable admin interface cannot confirm any live route.
    setProxyStatuses(caddy?.reachable ? statuses : null)
  }, [])

  // A target or configuration change makes the previous route confirmation
  // stale immediately, not only when the next response arrives.
  const invalidateRoutes = useCallback(() => {
    request.current++
    setProxyStatuses(null)
  }, [])

  useEffect(() => {
    fetchStatus()
    const interval = setInterval(fetchStatus, 10000)
    return () => clearInterval(interval)
  }, [fetchStatus])

  const isCaddyActive = caddyStatus?.reachable || caddyStatus?.running || false
  const canManageCaddy = caddyStatus?.managed || !isCaddyActive

  const startCaddy = useCallback(async () => {
    invalidateRoutes()
    try { await caddyApi.start() }
    finally { await fetchStatus(); refreshDeps?.() }
  }, [fetchStatus, invalidateRoutes, refreshDeps])

  const stopCaddy = useCallback(async () => {
    invalidateRoutes()
    try { await caddyApi.stop() }
    finally { await fetchStatus(); refreshDeps?.() }
  }, [fetchStatus, invalidateRoutes, refreshDeps])

  const restartCaddy = useCallback(async () => {
    invalidateRoutes()
    try { await caddyApi.restart() }
    finally { await fetchStatus(); refreshDeps?.() }
  }, [fetchStatus, invalidateRoutes, refreshDeps])

  return {
    caddyStatus,
    proxyStatuses,
    isCaddyActive,
    canManageCaddy,
    startCaddy,
    stopCaddy,
    restartCaddy,
    invalidateRoutes,
    refresh: fetchStatus,
  }
}
