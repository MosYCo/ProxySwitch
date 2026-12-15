import type { LogClearResult, LogCursors, LogEntry, LogPage, LogSource } from "@/api"

export interface LogState {
  limit?: number
  entries: LogEntry[]
  clearedThrough: Record<LogSource, number>
}
export const initialLogState: LogState = { entries: [], clearedThrough: { runtime: 0, caddy: 0 } }
export type LogAction =
  | { type: "merge"; entries: LogEntry[]; clearedThrough?: LogCursors }
  | { type: "clear"; result: LogClearResult }
  | { type: "configure"; limit: number }
export interface LogGroup { key: string; log: LogEntry; firstTimestamp: string; count: number }

export interface ProxyRequest {
  log: LogEntry
  project: string | null
  environment: string | null
  backend: string | null
  method: string
  uri: string
  status: number | null
  durationMs: number | null
  client: string | null
}

export function proxyRequest(log: LogEntry): ProxyRequest | null {
  const data = logData(log)
  if (log.category !== "caddy" || !String(data.logger || "").startsWith("http.log.access")) return null
  const request = data.request && typeof data.request === "object" ? data.request as Record<string, unknown> : {}
  const text = (value: unknown) => typeof value === "string" && value ? value : null
  const metadata = (key: string) => {
    const value = text(data[key])
    if (!value || data.cpt_metadata_encoding !== "url") return value
    try { return decodeURIComponent(value.replace(/\+/g, "%20")) } catch { return value }
  }
  return {
    log, project: metadata("cpt_project"), environment: metadata("cpt_environment"), backend: metadata("cpt_backend"),
    method: text(request.method) || "HTTP", uri: text(data.cpt_original_uri) || text(request.uri) || "/",
    status: typeof data.status === "number" ? data.status : null,
    durationMs: typeof data.duration === "number" && Number.isFinite(data.duration) ? data.duration * 1000 : null,
    client: text(request.client_ip) || text(request.remote_ip),
  }
}

export function filterRequests(requests: ProxyRequest[], project: string | null, query: string, failuresOnly: boolean) {
  const search = query.trim().toLowerCase()
  return requests.filter((request) => (!project || request.project === project)
    && (!failuresOnly || (request.status !== null && request.status >= 400))
    && (!search || [request.project, request.environment, request.backend, request.method, request.uri, request.status, request.client].join(" ").toLowerCase().includes(search)))
}

export function logSource(log: LogEntry): LogSource { return log.category === "caddy" ? "caddy" : "runtime" }
export function logIdentity(log: LogEntry) {
  return log.id ? `id:${log.id}` : JSON.stringify([log.timestamp, log.level, log.category, log.message, log.data])
}
export function logData(log: LogEntry): Record<string, unknown> {
  return log.data && typeof log.data === "object" && !Array.isArray(log.data) ? log.data as Record<string, unknown> : {}
}

function trimEntries(entries: LogEntry[], limit: number) {
  const counts = { runtime: 0, caddy: 0 }
  const retained: LogEntry[] = []
  for (let index = entries.length - 1; index >= 0; index--) {
    const entry = entries[index]
    const source = logSource(entry)
    if (counts[source] >= limit) continue
    counts[source]++
    retained.push(entry)
  }
  return retained.reverse()
}

const compareLogs = (a: LogEntry, b: LogEntry) => a.id && b.id
  ? a.id - b.id
  : new Date(a.timestamp).getTime() - new Date(b.timestamp).getTime()

export function logStateReducer(state: LogState, action: LogAction): LogState {
  const clearedThrough = { ...state.clearedThrough }
  if (action.type === "clear") {
    for (const source of ["runtime", "caddy"] as const) {
      if (!action.result.source || action.result.source === source) clearedThrough[source] = Math.max(clearedThrough[source], action.result.through_id)
    }
  }
  if (action.type === "merge" && action.clearedThrough) {
    clearedThrough.runtime = Math.max(clearedThrough.runtime, action.clearedThrough.runtime)
    clearedThrough.caddy = Math.max(clearedThrough.caddy, action.clearedThrough.caddy)
  }
  const clearedIncreased = clearedThrough.runtime !== state.clearedThrough.runtime || clearedThrough.caddy !== state.clearedThrough.caddy
  const limit = action.type === "configure" ? action.limit : state.limit ?? 500

  if (action.type === "configure") return { entries: trimEntries(state.entries, limit), clearedThrough, limit }

  if (action.type === "clear") {
    const entries = state.entries.filter((entry) => {
      const source = logSource(entry)
      if (entry.id && entry.id <= clearedThrough[source]) return false
      if (!entry.id && (!action.result.source || action.result.source === source)) return false
      return true
    })
    return { entries, clearedThrough, limit }
  }

  // Every merge path applies the per-source clear watermark first. A delayed
  // live batch or an older snapshot can arrive after a clear (including the
  // privacy clear emitted when redaction rules change); without this filter it
  // would resurrect entries whose ids are at or below the watermark.
  const incoming = action.entries.filter((entry) => !entry.id || entry.id > clearedThrough[logSource(entry)])

  if (incoming.length === 0) {
    if (!clearedIncreased) return state
    return {
      entries: state.entries.filter((entry) => !(entry.id && entry.id <= clearedThrough[logSource(entry)])),
      clearedThrough,
      limit,
    }
  }

  // Live events arrive in id order and are strictly newer than everything the
  // window already holds. Appending them avoids a full map, sort and trim on
  // every batch; any snapshot, duplicate or gap takes the full path below.
  const last = state.entries[state.entries.length - 1]
  const lastId = last && typeof last.id === "number" ? last.id : 0
  const appendable = !clearedIncreased
    && incoming.every((entry, index) => typeof entry.id === "number" && entry.id > lastId && (index === 0 || incoming[index - 1].id! < entry.id))
  if (appendable) return { entries: trimEntries([...state.entries, ...incoming], limit), clearedThrough, limit }

  const entries = new Map<string, LogEntry>()
  for (const entry of [...state.entries, ...incoming]) {
    const source = logSource(entry)
    if (entry.id && entry.id <= clearedThrough[source]) continue
    entries.set(logIdentity(entry), entry)
  }
  return { entries: trimEntries([...entries.values()].sort(compareLogs), limit), clearedThrough, limit }
}

// A truncated page only proves the rows it returned; a complete page proves
// everything the server still retains up to latest_id, including ids removed by
// a clear or eviction. Live event ids never move this watermark.
export function nextLogWatermark(page: LogPage, current: number) {
  const last = page.entries.reduce((highest, entry) => entry.id && entry.id > highest ? entry.id : highest, current)
  return page.has_more ? Math.max(current, last) : Math.max(current, last, page.latest_id ?? 0)
}

// A page that cannot extend the page watermark without losing state must be
// replaced by a full snapshot: cache capacity changed, a clear happened while
// events were missed, or the server already evicted ids past the watermark.
export function logPageNeedsReconcile(page: LogPage, watermark: number, capacity: number | null, cleared: LogCursors) {
  if (capacity !== null && page.capacity !== capacity) return true
  if (page.cleared_through.runtime > cleared.runtime || page.cleared_through.caddy > cleared.caddy) return true
  return watermark > 0 && page.earliest_id !== null && page.earliest_id > watermark + 1
}

export function isRoutineLog(log: LogEntry) {
  const data = logData(log)
  if (log.level === "WARN" || log.level === "ERROR" || Number(data.status) >= 400) return false
  if (log.level === "DEBUG") return true
  if (log.category !== "caddy" || data.logger !== "admin.api" || data.msg !== "received request") return false
  const request = data.request && typeof data.request === "object" ? data.request as Record<string, unknown> : {}
  return (data.method ?? request.method) === "GET" && /^\/config\/?(?:\?.*)?$/.test(String(data.uri ?? request.uri ?? ""))
}

export function isProblemLog(log: LogEntry) {
  return log.level === "WARN" || log.level === "ERROR" || Number(logData(log).status) >= 400
}

export function filterLogs(logs: LogEntry[], source: LogSource, query: string, level: string, showRoutine: boolean) {
  const search = query.trim().toLowerCase()
  return logs.filter((log) => logSource(log) === source
    && (showRoutine || !isRoutineLog(log))
    && (level === "all" || (level === "problems" ? isProblemLog(log) : log.level === level))
    && (!search || `${log.message} ${log.category} ${JSON.stringify(log.data ?? "")}`.toLowerCase().includes(search)))
}

function stableData(value: unknown, root = true): unknown {
  if (Array.isArray(value)) return value.map((item) => stableData(item, false))
  if (!value || typeof value !== "object") return value
  return Object.fromEntries(Object.entries(value).filter(([key]) => !root || !["ts", "time", "timestamp"].includes(key)).sort(([a], [b]) => a.localeCompare(b)).map(([key, item]) => [key, stableData(item, false)]))
}

export function groupLogs(logs: LogEntry[], mergeRepeated: boolean): LogGroup[] {
  const groups: LogGroup[] = []
  let previousSignature: string | undefined
  for (const log of logs) {
    const accessLog = String(logData(log).logger || "").startsWith("http.log.access")
    // Access records never merge, so skip their expensive signature entirely.
    // Their category/data cannot match a following software event, which makes
    // resetting the previous signature equivalent to comparing it.
    if (!mergeRepeated || accessLog) {
      groups.push({ key: logIdentity(log), log, firstTimestamp: log.timestamp, count: 1 })
      previousSignature = undefined
      continue
    }
    const signature = JSON.stringify([log.level, log.category, log.message, stableData(log.data)])
    const previous = groups[groups.length - 1]
    if (previous && signature === previousSignature) {
      previous.count++
      previous.log = log
    } else {
      groups.push({ key: logIdentity(log), log, firstTimestamp: log.timestamp, count: 1 })
      previousSignature = signature
    }
  }
  return groups
}

export function formatLogText(log: LogEntry) {
  return `${log.timestamp} [${log.level}] [${log.category}] ${log.message}${log.data ? `\n${JSON.stringify(log.data)}` : ""}`
}
