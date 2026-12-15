import type { Project, SwitchRecord } from "@/api"

// Matches the backend rule: only the most recent record whose target is still
// selected and whose source still exists can be rolled back.
export function previousSwitch(project: Project, records: SwitchRecord[]) {
  return records.find((record) =>
    record.project === project.name &&
    record.to === project.current &&
    record.from !== "" &&
    record.from !== record.to &&
    !!project.environments[record.from]
  )
}
