// API Types

export interface Environment {
  icon?: string | null
  proxy?: ProxyOptions
  health?: HealthOverride
  addr: string
  desc: string
  insecure_skip_verify?: boolean
  /** Explicitly marked; never inferred from the environment name. */
  protected?: boolean
}

export interface Project {
  icon?: string | null
  proxy?: ProxyOptions
  health?: HealthOverride
  route_prefix?: string | null
  rewrite_prefix?: string | null
  name: string
  listen: string
  enabled: boolean
  /** Leads the tray quick-switch menu; local display preference only. */
  pinned?: boolean
  path_prefix?: boolean
  strip_prefix?: boolean
  desc: string
  environments: Record<string, Environment>
  current: string
}

export interface ProjectActivation {
  project: Project
  applied: boolean
}

export interface SwitchOutcome {
  project: string
  from: string
  to: string
  applied: boolean
}

export interface SwitchRecord {
  project: string
  from: string
  to: string
  at: string
  result: "applied" | "saved"
}

export interface ProjectStatus {
  name: string
  listen: string
  enabled: boolean
  current_env: string
  backend_addr: string
  route_path?: string | null
  strip_prefix?: boolean
  rewrite_prefix?: string | null
  route_status: "matched" | "unmatched" | "unknown"
}

export interface HealthStatus {
  healthy: boolean
  last_check: string
  error?: string
  latency_ms?: number
}

export interface LogEntry {
  id?: number
  timestamp: string
  level: "DEBUG" | "INFO" | "WARN" | "ERROR"
  category: string
  message: string
  data?: unknown
}

export type LogSource = "runtime" | "caddy"

export interface LogClearResult {
  source: LogSource | null
  through_id: number
}

export interface LogCursors {
  runtime: number
  caddy: number
}

export interface LogPage {
  entries: LogEntry[]
  latest_id: number
  earliest_id: number | null
  capacity: number
  cleared_through: LogCursors
  has_more: boolean
}

export interface CaddyStatus {
  running: boolean
  managed: boolean
  pid: number
  uptime_secs: number
  reachable: boolean
  error?: string
}

export interface CaddySettings {
  admin: string
  applied: boolean
}

export interface ApiError {
  error: string
}

export interface ProxyOptions {
  connect_timeout_ms?: number | null
  response_timeout_ms?: number | null
  host?: string | null
  request_headers?: Record<string, string | null>
  response_headers?: Record<string, string | null>
}
export interface HealthOverride {
  enabled?: boolean | null
  timeout_ms?: number | null
  path?: string | null
  expected_statuses?: number[] | null
  fallback_to_root?: boolean | null
}
export interface AppSettings {
  startup: { launch_at_login: boolean; start_caddy: boolean; start_hidden: boolean; close_action: "tray" | "quit" }
  logs: { requests_enabled: boolean; entries_per_source: number; retention_days: number; slow_request_ms: number; ignored_paths: string[]; redacted_query_params: string[]; caddy_level: "DEBUG" | "INFO" | "WARN" | "ERROR" }
  health: { enabled: boolean; interval_secs: number; timeout_ms: number; path: string; expected_statuses: number[]; only_current: boolean; fallback_to_root: boolean }
  backup: { enabled: boolean; max_backups: number }
  caddy: { auto_restart: boolean; restart_attempts: number }
  proxy: ProxyOptions
}
export interface SettingsView { admin: string; settings: AppSettings; autostart_supported: boolean; backup_dir: string }
export interface RoutePreview {
  matched: boolean
  prefix: string | null
  forward_path: string
  backend_url: string
  host_header: string
  note: string
}
export interface ImportProjectChange {
  name: string
  status: "new" | "replaced"
  added_envs: string[]
  removed_envs: string[]
  changed_envs: string[]
}
export interface ImportPreview { projects: string[]; replaced: string[]; changes: ImportProjectChange[]; removed_if_replace: string[] }
export interface BackupInfo { id: string; projects: number }
