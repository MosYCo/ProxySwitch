// The backend refuses a protected switch unless the retry repeats the exact
// backend address a confirmation displayed. This parser feeds that dialog.
export interface ProtectedSwitchPreview {
  project: string
  environment: string
  from: string
  to: string
  addr: string
}

const marker = "PROTECTED_SWITCH:"

export function protectedSwitchPreview(error: unknown): ProtectedSwitchPreview | null {
  const text = error instanceof Error ? error.message : String(error)
  const index = text.indexOf(marker)
  if (index < 0) return null
  try {
    const value = JSON.parse(text.slice(index + marker.length)) as Partial<ProtectedSwitchPreview>
    if (
      typeof value.project === "string" &&
      typeof value.environment === "string" &&
      typeof value.from === "string" &&
      typeof value.to === "string" &&
      typeof value.addr === "string"
    ) {
      return value as ProtectedSwitchPreview
    }
  } catch {
    // A malformed marker is an ordinary switch failure, not a confirmation.
  }
  return null
}
