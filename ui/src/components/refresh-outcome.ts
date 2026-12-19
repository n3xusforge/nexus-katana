/**
 * Classified result of a refresh attempt, shared by the callers of the
 * Refresh button. Network errors are propagated (throw) and classified by
 * `outcomeFromError` in RefreshButton; HTTP failures (SPEC-005 error
 * envelope) are returned as non-retryable `error`.
 */
export type RefreshStatus = "" | "ok" | "warn" | "error";

export interface RefreshAttempt {
  result: RefreshStatus;
  message: string;
  /** Transient network failure: allows a single retry. */
  retryable: boolean;
}

/** Successful refresh without detail. */
export const REFRESH_OK: RefreshAttempt = {
  result: "ok",
  message: "Done!",
  retryable: false,
};
