// Islands carry this per-page token, so a directive the model writes itself renders as text.
export const ISLAND_TOKEN = Array.from(crypto.getRandomValues(new Uint8Array(12)), (byte) =>
  byte.toString(16).padStart(2, "0"),
).join("")
