import { invoke } from "@tauri-apps/api/core"
import { runExternalWrite } from "@/lib/externalWrite"

// Runtime writes may require one-off consent when the admin endpoint belongs to
// an external Caddy. Local-only preferences do not pass through this helper.
const mutate = <T>(command: string, args: Record<string, unknown> = {}) =>
  runExternalWrite((token) => invoke<T>(command, token ? { ...args, externalWriteToken: token } : args))
import type {
  Project,
  ProjectActivation,
  Environment,
  ProjectStatus,
  HealthStatus,
  LogEntry,
  LogSource,
  LogClearResult,
  LogPage,
  CaddyStatus,
  CaddySettings,
  AppSettings, SettingsView, ImportPreview, BackupInfo,
  SwitchOutcome, SwitchRecord, RoutePreview,
} from "./types"

// Project API
export const projectApi = {
  list: () => invoke<Project[]>("list_projects"),

  get: (name: string) => invoke<Project>("get_project", { name }),

  create: (project: Omit<Project, "current"> & { current?: string }) =>
    mutate<Project>("create_project", { project }),

  update: (name: string, project: Partial<Project>) =>
    mutate<Project>("update_project", { name, project }),

  delete: (name: string) => mutate<void>("delete_project", { name }),

  setEnabled: (name: string, enabled: boolean) =>
    mutate<ProjectActivation>("set_project_enabled", { name, enabled }),
}

// Environment API
export const envApi = {
  list: (projectName: string) =>
    invoke<Record<string, Environment>>("list_environments", { projectName }),

  get: (projectName: string, envName: string) =>
    invoke<Environment>("get_environment", { project: projectName, name: envName }),

  create: (projectName: string, envName: string, env: Environment) =>
    mutate<void>("create_environment", { project: projectName, name: envName, env }),

  update: (projectName: string, envName: string, env: Partial<Environment>) =>
    mutate<void>("update_environment", { project: projectName, name: envName, env }),

  delete: (projectName: string, envName: string) =>
    mutate<void>("delete_environment", { project: projectName, name: envName }),
}

// Proxy API
export const proxyApi = {
  // A protected environment requires the exact backend address the confirmation
  // displayed, so a skipped or stale dialog cannot switch it.
  switchEnv: (projectName: string, envName: string, confirmedProtectedAddr?: string) =>
    mutate<SwitchOutcome>("switch_environment", {
      project: projectName,
      environment: envName,
      ...(confirmedProtectedAddr ? { confirmedProtectedAddr } : {}),
    }),

  history: (project?: string, limit?: number) =>
    invoke<SwitchRecord[]>("list_switch_history", {
      ...(project ? { project } : {}),
      ...(limit ? { limit } : {}),
    }),

  restart: () => mutate<void>("restart_proxy"),

  status: () => invoke<ProjectStatus[]>("get_proxy_status"),

  health: () => invoke<Record<string, Record<string, HealthStatus>>>("get_health_status"),
}

// Pure preview helpers; they do not contact Caddy or change configuration.
export const previewApi = {
  route: (project: Project, path: string) =>
    invoke<RoutePreview>("preview_route", { project, path }),
}

// Health API
export const healthApi = {
  getAll: () => invoke<Record<string, Record<string, HealthStatus>>>("get_health_status"),

  forceCheck: () => invoke<void>("force_health_check"),
}

// Log API
export const logApi = {
  getAll: (limit?: number) => invoke<LogEntry[]>("get_logs", { limit }),

  getByLevel: (level: string) => invoke<LogEntry[]>("get_logs_by_level", { level }),

  getByCategory: (category: string) =>
    invoke<LogEntry[]>("get_logs_by_category", { category }),

  getRecent: (limit?: number) => invoke<LogEntry[]>("get_logs", { limit }),

  getPage: (afterId = 0, limit?: number) =>
    invoke<LogPage>("get_logs_page", limit ? { afterId, limit } : { afterId }),

  clear: (source?: LogSource) => invoke<LogClearResult>("clear_logs", { source }),
}

export const settingsApi = {
  get: () => invoke<SettingsView>("get_app_settings"),
  update: (admin: string, settings: AppSettings) => mutate<boolean>("update_app_settings", { admin, settings }),
  previewImport: (data: string) => invoke<ImportPreview>("preview_import", { data }),
  importProjects: (data: string, replaceAll: boolean) => mutate<void>("import_projects", { data, replaceAll }),
  exportProjects: (project: string | null) => invoke<string>("export_projects", { project }),
  backups: () => invoke<BackupInfo[]>("list_backups"),
  createBackup: () => invoke<string>("create_backup"),
  restoreBackup: (id: string, includeSettings: boolean) => mutate<void>("restore_backup", { id, includeSettings }),
}

// Caddy API
export const caddyApi = {
  getStatus: () => invoke<CaddyStatus>("get_caddy_status"),

  getSettings: () => invoke<CaddySettings>("get_caddy_settings"),

  updateSettings: (admin: string) =>
    mutate<CaddySettings>("update_caddy_settings", { admin }),

  start: () => invoke<void>("start_caddy"),

  stop: () => invoke<void>("stop_caddy"),

  restart: () => invoke<void>("restart_caddy"),
}
