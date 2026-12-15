// Deterministic synthetic log data for the repeatable performance baseline.
// Half of the entries are proxy access records (rendered by RequestLog) and
// half are software events (rendered by the grouped LogStream).
export interface SyntheticLog {
  id: number
  timestamp: string
  level: "DEBUG" | "INFO" | "WARN" | "ERROR"
  category: string
  message: string
  data?: unknown
}

const paths = ["/api/orders", "/api/products", "/api/cart", "/api/users", "/assets/app.css"]
const methods = ["GET", "POST", "PUT", "DELETE"]

export function syntheticLogs(count: number): SyntheticLog[] {
  const logs: SyntheticLog[] = []
  for (let index = 0; index < count; index++) {
    const id = index + 1
    const timestamp = new Date(Date.UTC(2026, 9, 20, 8, 30, 0) + index * 1000).toISOString()
    if (index % 2 === 0) {
      const project = index % 4 === 0 ? "storefront" : "billing-api"
      const environment = index % 8 === 0 ? "staging" : "development"
      const backend = environment === "staging" ? "https://staging.example.com" : "http://127.0.0.1:3000"
      const method = methods[index % methods.length]
      const uri = `${paths[index % paths.length]}?page=${index}`
      const status = index % 50 === 0 ? 502 : index % 25 === 0 ? 404 : 200
      logs.push({
        id,
        timestamp,
        level: status >= 500 ? "ERROR" : "INFO",
        category: "caddy",
        message: `${method} ${uri} ${status}`,
        data: {
          logger: "http.log.access.proxy",
          cpt_project: project,
          cpt_environment: environment,
          cpt_backend: backend,
          cpt_original_uri: uri,
          request: { method, uri, client_ip: "127.0.0.1" },
          status,
          duration: 0.01 + (index % 40) / 1000,
        },
      })
    } else {
      const healthy = index % 30 !== 0
      logs.push({
        id,
        timestamp,
        level: healthy ? "INFO" : "WARN",
        category: "system",
        message: `事件 ${index}: ${healthy ? "后端连接正常" : "后端连接异常"} · storefront/development`,
        data: { sequence: index, project: "storefront", environment: "development", healthy, latency_ms: 8 + (index % 20) },
      })
    }
  }
  return logs
}
