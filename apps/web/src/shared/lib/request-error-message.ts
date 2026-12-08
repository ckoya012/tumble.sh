/** Display ordinary request errors without depending on application navigation. */
export function requestErrorMessage(error: unknown): string {
  return error instanceof Error ? error.message : "The signal was interrupted."
}
