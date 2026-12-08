#!/usr/bin/env bun

const API_URL = "http://localhost:3001/api/health"
const MAX_RETRIES = 180
const RETRY_DELAY = 1000

for (let attempt = 1; attempt <= MAX_RETRIES; attempt++) {
  try {
    const response = await fetch(API_URL, { signal: AbortSignal.timeout(1000) })
    if (response.ok) {
      console.log("✓ API is ready")
      process.exit(0)
    }
  } catch {
    // Refused connections and stalled health requests both consume one attempt.
  }
  if (attempt < MAX_RETRIES) {
    console.log(`Waiting for API... (${attempt}/${MAX_RETRIES})`)
    await new Promise((resolve) => setTimeout(resolve, RETRY_DELAY))
  }
}

console.error("✗ API failed to start after retries")
process.exit(1)
