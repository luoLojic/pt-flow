export const GB = 1024 ** 3
export const MB = 1024 ** 2
export const DAY = 86400
export const HOUR = 3600
export const MINUTE = 60

export function optionalScaled(value: number | null | undefined, scale: number): number | null {
  return value == null ? null : Math.round(value * scale)
}

export function fromOptionalScaled(value: number | null | undefined, scale: number): number | undefined {
  return value == null ? undefined : Number((value / scale).toFixed(2))
}

export function createId(prefix: string): string {
  return `${prefix}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`
}

export function formatBytes(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value)) return '--'
  const units = ['B', 'KB', 'MB', 'GB', 'TB', 'PB']
  let scaled = value
  let index = 0
  while (scaled >= 1024 && index < units.length - 1) {
    scaled /= 1024
    index += 1
  }
  return `${scaled.toFixed(index >= 3 ? 2 : 1)} ${units[index]}`
}
