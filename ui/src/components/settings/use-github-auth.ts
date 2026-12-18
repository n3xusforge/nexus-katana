import { useSignal } from "@preact/signals";
import { useEffect, useRef } from "preact/hooks";
import { t } from "../../i18n";
import {
  fetchGithubAuthStatus,
  logoutGithub,
  pollGithubAuth,
  startGithubAuth,
  type ApiFailure,
} from "../../lib/api";
import { toFailure } from "../../lib/stores";
import type { DeviceFlowStart } from "../../lib/generated/DeviceFlowStart";
import type { GithubAuthStatus } from "../../lib/generated/GithubAuthStatus";

/** The App installation link (SPEC-022, "authorised not
 *  installed" state) — the only primary of this screen. SPEC-064:
 *  re-exported from the single UI source (`lib/github-links`), the
 *  value itself lives there. */
export { GITHUB_APP_INSTALL_URL } from "../../lib/github-links";

/**
 * GitHub auth state (SPEC-022, amend SPEC-009) shared by the GitHub
 * pane and the creation modal. The FOUR states of the card:
 *
 * 1. **not connected** (`status.present === false`) — Connect (the only
 *    primary); the `legacyRemoved` announcement row under the card states
 *    the purge of the old OAuth token;
 * 2. **device flow** (`flow` non-null) — the code displays IN the card,
 *    the poll loop follows the server interval (slow_down included);
 *    denial or expiration → back to not connected with the message;
 * 3. **authorised not installed** (`status.installed === false`) —
 *    "installation pending" chip, Install (GitHub link) + Check again
 *    (re-reads `GET /api/auth/github`, no page reload);
 * 4. **connected** (`status.installed === true`) — Replace / Disconnect,
 *    no primary.
 *
 * `sessionEnded` covers the session break (`bad_refresh_token`,
 * revocation, six months without use): `present` went from `true` to
 * `false` WITHOUT a local logout — the server purged the bundle, the
 * "Session ended" card displays, no loop is armed.
 *
 * NO token transits here: the responses only carry
 * `{present, login, installed}` (the UI is never a secret channel).
 */
export interface GithubAuthState {
  /** The server state (`null` as long as the status has not arrived). */
  status: GithubAuthStatus | null;
  /** Device flow in progress (code + link displayed in the card). */
  flow: DeviceFlowStart | null;
  /** Waiting for authorisation (active poll). */
  waiting: boolean;
  /** Denial / expiration (message displayed IN the card, role="alert"). */
  failure: ApiFailure | null;
  /** Session ended on the server side (purge without local logout). */
  sessionEnded: boolean;
  busy: boolean;
  /** Has the status re-read (Check again, return from another view). */
  reload: () => Promise<void>;
  /** Opens a device flow (Connect / Replace). */
  connect: () => Promise<void>;
  /** Local logout (keyring purge on the server side). */
  disconnect: () => Promise<void>;
  /** Stops the poll loop and clears the code display (UI only). */
  cancelFlow: () => void;
}

export function useGithubAuth(): GithubAuthState {
  const status = useSignal<GithubAuthStatus | null>(null);
  const flow = useSignal<DeviceFlowStart | null>(null);
  const waiting = useSignal(false);
  const failure = useSignal<ApiFailure | null>(null);
  const sessionEnded = useSignal(false);
  const busy = useSignal(false);
  // The LOCAL logout must not be mistaken for a session break:
  // the present:true → false transition it causes is expected. The
  // flag lives in a ref (survives the component's re-renders).
  const localLogout = useRef(false);

  const reload = async (): Promise<void> => {
    try {
      const next: GithubAuthStatus = await fetchGithubAuthStatus();
      if (
        status.value?.present === true &&
        next.present === false &&
        !localLogout.current
      ) {
        // The session was purged on the server side (bad_refresh_token,
        // revocation, six months without use): "Session ended" card,
        // no loop — it is up to the user to run Connect again.
        sessionEnded.value = true;
        failure.value = null;
        flow.value = null;
        waiting.value = false;
      }
      status.value = next;
    } catch (error) {
      failure.value = toFailure(error);
    }
  };

  useEffect(() => {
    void reload();
  }, []);

  // Poll loop active as long as a flow is open. The server itself waits
  // for the interval before its GitHub request: each `pending` response
  // carries the current interval (slow_down included) — the UI just
  // respects it before the next call.
  useEffect(() => {
    if (flow.value === null) return;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const tick = async (): Promise<void> => {
      try {
        const result = await pollGithubAuth();
        if (cancelled) return;
        if (result.status === "pending") {
          timer = setTimeout(
            () => {
              void tick();
            },
            Math.max(1_000, Number(result.intervalSeconds) * 1_000),
          );
          return;
        }
        if (result.status === "authorized") {
          failure.value = null;
          await reload();
        } else if (result.status === "expired") {
          // Exact message of the Contract (SPEC-022 "UI — Errors") —
          // SPEC-045: composed by the frontend, goes through the catalogue.
          failure.value = {
            code: "expired_token",
            message: t("gh.codeExpired"),
          };
        } else if (result.status === "denied") {
          failure.value = {
            code: "access_denied",
            message: "Authorization denied on github.com — nothing was stored.",
          };
        } else {
          failure.value = {
            code: "device_flow",
            // The server message stays as-is (EN, out of scope);
            // only the frontend fallback goes through the catalogue.
            message: result.message ?? t("gh.deviceFlowError"),
          };
        }
        waiting.value = false;
        flow.value = null;
      } catch (error) {
        if (cancelled) return;
        failure.value = toFailure(error);
        waiting.value = false;
        flow.value = null;
      }
    };
    timer = setTimeout(() => {
      void tick();
    }, 100);
    return () => {
      cancelled = true;
      if (timer !== undefined) clearTimeout(timer);
    };
  }, [flow.value]);

  const connect = async (): Promise<void> => {
    failure.value = null;
    sessionEnded.value = false;
    busy.value = true;
    try {
      flow.value = await startGithubAuth();
      waiting.value = true;
    } catch (error) {
      failure.value = toFailure(error);
    } finally {
      busy.value = false;
    }
  };

  const disconnect = async (): Promise<void> => {
    failure.value = null;
    sessionEnded.value = false;
    localLogout.current = true;
    busy.value = true;
    try {
      await logoutGithub();
      status.value =
        status.value === null ? null : { ...status.value, present: false };
    } catch (error) {
      failure.value = toFailure(error);
    } finally {
      busy.value = false;
    }
  };

  const cancelFlow = (): void => {
    // Purely local: the poll stops (the effect unmounts with
    // `flow === null`) and the card becomes "Connect" again. The server's
    // in-memory session, if any, will be replaced at the next
    // start.
    flow.value = null;
    waiting.value = false;
  };

  return {
    status: status.value,
    flow: flow.value,
    waiting: waiting.value,
    failure: failure.value,
    sessionEnded: sessionEnded.value,
    busy: busy.value,
    reload,
    connect,
    disconnect,
    cancelFlow,
  };
}
