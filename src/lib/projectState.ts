import type { Project, ProjectStatus } from "@/api"

export type ProjectState = "disabled" | "unconfigured" | "checking" | "stopped" | "unconfirmed" | "unmatched" | "unknown" | "running"

export const projectStateLabels: Record<ProjectState, string> = {
  disabled: "已停用",
  unconfigured: "待配置环境",
  checking: "正在确认状态",
  stopped: "等待引擎启动",
  unconfirmed: "尚未核实转发",
  unmatched: "配置未生效",
  unknown: "转发状态未确认",
  running: "代理运行中",
}

type StateInput = Pick<Project, "name" | "enabled" | "current" | "environments" | "listen" | "path_prefix" | "strip_prefix" | "route_prefix" | "rewrite_prefix">

// The summary must describe the project as it is configured now. A result for an
// older environment, backend, route or port is stale and cannot confirm forwarding.
function describes(persisted: StateInput, status: ProjectStatus) {
  const routePath = persisted.route_prefix ?? (persisted.path_prefix ? `/${persisted.name}` : null)
  return status.name === persisted.name
    && status.listen === persisted.listen
    && status.current_env === persisted.current
    && status.backend_addr === (persisted.environments[persisted.current]?.addr ?? "")
    && (status.route_path ?? null) === routePath
    && (status.strip_prefix ?? false) === (routePath !== null && !!(persisted.strip_prefix || persisted.rewrite_prefix))
    && (status.rewrite_prefix ?? null) === (persisted.rewrite_prefix ?? null)
}

export function getProjectState(persisted: StateInput, engineActive: boolean, statusKnown = true, status?: ProjectStatus): ProjectState {
  if (!persisted.enabled) return "disabled"
  if (!Object.prototype.hasOwnProperty.call(persisted.environments, persisted.current)) return "unconfigured"
  if (!statusKnown) return "checking"
  if (!engineActive) return "stopped"
  if (!status) return "unknown"
  if (!describes(persisted, status)) return "unconfirmed"
  switch (status.route_status) {
    case "matched": return "running"
    case "unmatched": return "unmatched"
    case "unknown": return "unknown"
    default: return "unconfirmed"
  }
}
