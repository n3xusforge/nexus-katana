import { useT, type TFunc } from "../../i18n";
import PaneHeader from "./PaneHeader";
import { useGithubAuth } from "./use-github-auth";
import GithubLink from "./GithubLink";
import CopyCodeButton from "./CopyCodeButton";
import {
  GITHUB_APP_INSTALL_URL,
  GITHUB_DEVICE_LOGIN_URL,
  GITHUB_INSTALLATIONS_URL,
  displayUrl,
} from "../../lib/github-links";
import { fetchGithubRepos, type ApiFailure } from "../../lib/api";
import { toFailure } from "../../lib/stores";
import { useSignal } from "@preact/signals";
import { useEffect } from "preact/hooks";

/**
 * GitHub pane (SPEC-022, mockups 01–05 of assets/spec-22) — the
 * state card tells the truth, FOUR states + the dead ends:
 *
 * - **not connected** (01): `Not connected`, `Connect` (the only primary),
 *   note in the card: device flow (the code appears IN the card),
 *   installation on the account (all repositories or a selection),
 *   read-only (`Contents` + `Metadata`, nothing else); NO token
 *   field;
 * - **device flow** (02): the code large IN the card, the
 *   github.com/login/device link, the waiting mention, `Cancel` on the right —
 *   nothing is opened for the user;
 * - **authorised not installed** (03): `connected · <login>` + orange
 *   "installation pending" chip, explanation, `Install` (primary, GitHub
 *   link) + `Check again` (secondary, re-reads the status without
 *   reloading the page);
 * - **connected** (04): `connected · <login>`, "N repositories" (aggregated
 *   total of the installations), read-only reminder, `Replace` /
 *   `Disconnect` (danger) — no primary; at the card foot, after a
 *   divider, the install/revoke link;
 * - **dead ends** (05): denial/expired code → role="alert" message IN the
 *   card (back to not connected, nothing stored); session ended
 *   (`bad_refresh_token`, revocation, six months without use) →
 *   "Session ended" card + reconnection, no loop.
 *
 * The head sub-title follows the state (mockups). The GitHub mode
 * doc (SPEC-015, exact texts kept) stays in a folded `<details>` with
 * a pointer to `docs/github-mode.md`. No token appears anywhere,
 * neither in the DOM nor in a response.
 */

/** The head sub-title key per state (mockups 01–04). */
function headerSubKey(
  state: "checking" | "not-connected" | "flow" | "not-installed" | "connected",
): Parameters<TFunc>[0] {
  switch (state) {
    case "checking":
    case "not-connected":
      return "gh.subChecking";
    case "flow":
      return "gh.subFlow";
    case "not-installed":
      return "gh.subNotInstalled";
    case "connected":
      return "gh.subConnected";
  }
}

export default function GithubPane() {
  const t = useT();
  const auth = useGithubAuth();
  // The aggregated total ("M repositories" of mockup 04): the
  // connected card reads it from the first page of the listing (the DTO carries
  // the sum of the total_counts).
  const total = useSignal<number | null>(null);

  const status = auth.status;
  const connected = status?.present === true;
  const installed = status?.installed === true;
  const active = auth.flow;

  // The state of the card (drives the head sub-title and the rendering).
  const view: "checking" | "not-connected" | "flow" | "not-installed" | "connected" =
    status === null
      ? "checking"
      : active !== null
      ? "flow"
      : auth.sessionEnded
      ? "not-connected"
      : connected
      ? installed
        ? "connected"
        : "not-installed"
      : "not-connected";

  // The connected card loads the aggregated total once. A 401
  // `not_authorized` (session revoked in the meantime): re-read of the
  // status — the hook switches to "Session ended", without a loop.
  useEffect(() => {
    if (view !== "connected" || total.value !== null) return;
    let cancelled = false;
    void (async () => {
      try {
        const page = await fetchGithubRepos(1);
        if (!cancelled) total.value = Number(page.total);
      } catch (error) {
        if (cancelled) return;
        const failure: ApiFailure | null = toFailure(error);
        if (failure?.code === "not_authorized") await auth.reload();
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [view, total.value]);

  return (
    <>
      <PaneHeader
        title={t("set.nav.github")}
        sub={
          view === "flow" && active
            ? t("gh.subFlow", { url: displayUrl(active.verificationUri) })
            : t(headerSubKey(view))
        }
      />

      <div class="settings-card">
        {view === "checking" && (
          <div class="settings-state">
            <div class="settings-state-text">
              <div class="settings-state-title">
                <span class="settings-state-dot pending" aria-hidden="true" />
                {t("gh.checking")}
              </div>
              <p class="settings-state-sub">{t("gh.readingKeyring")}</p>
            </div>
          </div>
        )}

        {view === "flow" && active && (
          <div class="settings-state">
            <div class="settings-state-text">
              <div class="settings-state-title">
                <span class="settings-state-dot waiting" aria-hidden="true" />
                {t("gh.waitingOnGithub")}
              </div>
              <p class="settings-state-sub">
                {t("gh.openPrefix")}{" "}
                <GithubLink href={active.verificationUri}>
                  {displayUrl(active.verificationUri)}
                </GithubLink>{" "}
                {t("gh.openSuffix")}
              </p>
              <div class="code-row">
                <code class="mono settings-flow-code-lg">{active.userCode}</code>
                <CopyCodeButton
                  code={active.userCode}
                  url={displayUrl(active.verificationUri)}
                />
              </div>
              <p class="settings-state-sub">{t("gh.waitingAuth")}</p>
            </div>
            <button type="button" class="settings-btn" onClick={auth.cancelFlow}>
              {t("common.cancel")}
            </button>
          </div>
        )}

        {view === "not-installed" && (
          <div class="settings-state">
            <div class="settings-state-text">
              <div class="settings-state-title">
                <span class="settings-state-dot waiting" aria-hidden="true" />
                {t("gh.connectedAs", { login: status?.login ?? "" })}
                <span class="settings-chip pending">{t("gh.installPending")}</span>
              </div>
              <p class="settings-state-sub">
                {t("gh.notInstalledBody")} <strong>Contents</strong> +{" "}
                <strong>Metadata</strong>.
              </p>
            </div>
            <div class="settings-side-actions">
              <GithubLink class="settings-btn primary" href={GITHUB_APP_INSTALL_URL}>
                {t("gh.install")}
              </GithubLink>
              <button
                type="button"
                class="settings-btn"
                disabled={auth.busy}
                onClick={() => {
                  void auth.reload();
                }}
              >
                {t("gh.checkAgain")}
              </button>
            </div>
          </div>
        )}

        {view === "connected" && (
          <div class="settings-state">
            <div class="settings-state-text">
              <div class="settings-state-title">
                <span class="settings-state-dot on" aria-hidden="true" />
                {t("gh.connectedAs", { login: status?.login ?? "" })}
              </div>
              <p class="settings-state-sub">
                {total.value === null
                  ? t("gh.readOnlyThrough")
                  : total.value > 1
                  ? t("gh.reposThroughMany", { n: total.value })
                  : t("gh.reposThroughOne", { n: total.value })}
                {t("gh.connectedRoOpen")}
                <strong>Contents</strong> + <strong>Metadata</strong>
                {t("gh.connectedRoClose")}
                {t("gh.connectedListNote")}
              </p>
            </div>
            <div class="settings-side-actions">
              <button
                type="button"
                class="settings-btn"
                disabled={auth.busy}
                onClick={() => {
                  void auth.connect();
                }}
              >
                {t("gh.replace")}
              </button>
              <button
                type="button"
                class="settings-btn danger"
                disabled={auth.busy}
                onClick={() => {
                  void auth.disconnect();
                }}
              >
                {t("gh.disconnect")}
              </button>
            </div>
          </div>
        )}

        {(view === "not-connected" || view === "checking") && !auth.sessionEnded && (
          <div class="settings-state">
            <div class="settings-state-text">
              <div class="settings-state-title">
                <span
                  class={`settings-state-dot${status === null ? " pending" : ""}`}
                  aria-hidden="true"
                />
                {status === null ? t("gh.checking") : t("gh.notConnected")}
              </div>
              <p class="settings-state-sub">{t("gh.publicWork")}</p>
            </div>
            {status !== null && (
              <button
                type="button"
                class="settings-btn primary"
                disabled={auth.busy}
                onClick={() => {
                  void auth.connect();
                }}
              >
                {auth.busy ? t("gh.connecting") : t("gh.connect")}
              </button>
            )}
          </div>
        )}

        {auth.sessionEnded && (
          <div class="settings-state">
            <div class="settings-state-text">
              <div class="settings-state-title">
                <span
                  class="settings-state-dot"
                  style="background: var(--red)"
                  aria-hidden="true"
                />
                {t("gh.sessionEnded")}
              </div>
              <p class="settings-state-sub">{t("gh.sessionEndedBody")}</p>
            </div>
            <button
              type="button"
              class="settings-btn primary"
              disabled={auth.busy}
              onClick={() => {
                void auth.connect();
              }}
            >
              {auth.busy ? t("gh.connecting") : t("gh.connect")}
            </button>
          </div>
        )}

        {auth.failure && (
          <em class="settings-card-error" role="alert">
            {auth.failure.message}
          </em>
        )}

        {view === "not-connected" && !auth.sessionEnded && (
          <p class="settings-hint" style="margin: 0.75rem 0 0">
            {t("gh.hintConnect1")}
            <code class="mono">{displayUrl(GITHUB_DEVICE_LOGIN_URL)}</code>
            {t("gh.hintConnect2")}
            <strong style="color: var(--text-secondary)">
              {t("gh.readOnlyVerb")}
            </strong>
            {t("gh.hintConnect3")}
            <code class="mono">Contents</code> +{" "}
            <code class="mono">Metadata</code>
            {t("gh.hintConnect4")}
          </p>
        )}

        {view === "not-installed" && (
          <div class="settings-card-foot">
            <p class="settings-hint">
              {t("gh.hintInstallFoot1")}
              <GithubLink href={GITHUB_APP_INSTALL_URL}>
                {displayUrl(GITHUB_APP_INSTALL_URL)}
              </GithubLink>
              {t("gh.hintInstallFoot2")}
            </p>
          </div>
        )}

        {view === "connected" && (
          <div class="settings-card-foot">
            <p class="settings-hint">
              {t("gh.hintManageFoot1")}
              <GithubLink href={GITHUB_INSTALLATIONS_URL}>
                {t("gh.manageLink")}
              </GithubLink>
              {t("gh.hintManageFoot2")}
              <strong style="color: var(--text-secondary)">
                {t("gh.notConnected")}
              </strong>
              {t("gh.hintManageFoot3")}
            </p>
          </div>
        )}
      </div>

      {status?.legacyRemoved === true && !connected && (
        <p class="settings-hint" style="margin: 0 0 1rem">
          {t("gh.legacyRemoved")}
        </p>
      )}

      {view === "flow" && (
        <p class="settings-hint">
          {t("gh.hintFlow")}
          <strong style="color: var(--text-secondary)">
            {t("gh.notConnected")}
          </strong>
          {t("gh.hintFlowTail")}
        </p>
      )}

      {/* The GitHub mode doc (SPEC-015): exact texts kept. */}
      <details class="settings-doc" id="how-github-works">
        <summary>{t("gh.docSummary")}</summary>
        <p class="settings-hint">
          {t("gh.docIntro1")}
          <code class="mono">docs/github-mode.md</code>
          {t("gh.docIntro2")}
        </p>
        <p class="settings-hint">
          <strong>{t("gh.docCheckLabel")}</strong>
          {t("gh.docCheckBody")}
        </p>
        <p class="settings-hint">
          <strong>{t("gh.docSkipLabel")}</strong>
          {t("gh.docSkipBody")}
        </p>
        <p class="settings-hint">
          <strong>{t("gh.docCloneLabel")}</strong>
          {t("gh.docCloneBody")}
        </p>
        <p class="settings-hint">
          <strong>{t("gh.docComputeLabel")}</strong>
          {t("gh.docComputeBody")}
        </p>
        <p class="settings-hint">
          <strong>{t("gh.docPurgeLabel")}</strong>
          {t("gh.docPurgeBody")}
        </p>
        <p class="settings-hint">
          <strong>{t("gh.docKeepLabel")}</strong>
          {t("gh.docKeepBody1")}
          <code class="mono">mirrors/&lt;owner&gt;/&lt;repo&gt;.git</code>
          {t("gh.docKeepBody2")}
        </p>
        <p class="settings-hint">
          <strong>{t("gh.docWhyLabel")}</strong>
          {t("gh.docWhyBody")}
        </p>
        <p class="settings-hint">
          <strong>{t("gh.docKeepChangesLabel")}</strong>
          {t("gh.docKeepChangesBody")}
        </p>
        <p class="settings-hint">
          <strong>{t("gh.docDeletingLabel")}</strong>
          {t("gh.docDeletingBody1")}
          <code class="mono">nexus doctor</code>
          {t("gh.docDeletingBody2")}
          <code class="mono">mirrors: N repos, X MB / 2048 MB</code>
          {t("gh.docDeletingBody3")}
          <code class="mono">github token: present</code>
          {t("gh.docDeletingBody4")}
        </p>
      </details>
      <p class="settings-hint">
        {t("gh.docFull1")}
        <code class="mono">docs/github-mode.md</code>
        {t("gh.docFull2")}
      </p>
    </>
  );
}
