import { useCallback, useEffect, useRef, useState } from "react"
import { proxyApi } from "@/api"
import type { SwitchRecord } from "@/api"

// The backend owns the durable list (capped at 20 entries). This hook only
// mirrors it and ignores older responses that arrive after a newer refresh.
export function useSwitchHistory() {
  const [records, setRecords] = useState<SwitchRecord[]>([])
  const request = useRef(0)

  const refresh = useCallback(async () => {
    const current = ++request.current
    try {
      const data = await proxyApi.history()
      if (current !== request.current) return
      setRecords(Array.isArray(data) ? data : [])
    } catch (error) {
      console.error("获取切换历史失败:", error)
    }
  }, [])

  useEffect(() => {
    void refresh()
  }, [refresh])

  return { records, refresh }
}
