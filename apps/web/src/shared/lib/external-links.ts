/** External links must be absolute HTTP(S) URLs without embedded credentials. */
export function isExternalLink(value: unknown): value is string {
  if (typeof value !== "string") return false
  try {
    const url = new URL(value)
    return ["http:", "https:"].includes(url.protocol) && !url.username && !url.password
  } catch {
    return false
  }
}
