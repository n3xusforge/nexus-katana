# The GitHub mode — what nexus-katana downloads, stores and sends

This document explains what happens when you add a GitHub repository to
nexus-katana. The same explanation lives in the app, in `/settings`, in the
section “How the GitHub mode works”. Facts first: paths, permissions,
quotas, hosts and error messages below are the values the app uses.

## 1. The short version

- **What is downloaded:** the commit history and the directory trees of the
  repository, then only the file contents the calculations need.
- **Where:** a private temporary folder in nexus-katana's own data
  directory — never inside your projects (paths in [section 3](#3-where-the-data-lives)).
- **How long:** the temporary copy is deleted when the scan ends, success
  or failure; nothing stays on disk unless you check “Keep a local copy for
  offline scans”.
- **What leaves your machine:** `owner/repo` and the ref you typed, sent to
  `github.com` by git over HTTPS; `api.github.com` is asked for the default
  branch when the ref is empty. No file content, no number and no telemetry
  is sent anywhere else (details in [section 6](#6-what-leaves-your-machine)).
- **How to delete a kept copy:** Settings → Storage → Delete on the mirror
  row, or “Purge orphans”, or uncheck the box in “Edit project”
  ([section 5](#5-deleting-a-kept-copy)).

## 2. What happens on every scan

```
git ls-remote ──▶ sha unchanged and window covered?
                     │yes                    │no
                     ▼                       ▼
     snapshot rewritten from the DB    git clone --bare (full clone)
     (no network, no clone)            into tmp/scan-XXXX (0700)
                                               │
                                               ▼
                         git ls-tree -r (tree) + git cat-file --batch
                         (contents, in memory) + git log --numstat
                         (commit window)  →  numbers computed locally
                                               │
                                               ▼
                                     purge tmp/scan-XXXX (always)
                                               │
                                  keep_offline?│yes        │no (default)
                                               ▼           ▼
                                 mirrors/<owner>/<repo>.git   (nothing kept)
                                 quotas + LRU eviction
```

The six steps:

1. **Check** — `git ls-remote` asks github.com for the repository's
   current commit id (sha). No code is downloaded at this step.
2. **Skip** — if the sha is unchanged and today's window is already
   computed, the snapshot is rewritten from the local SQLite database: no
   clone, no network.
3. **Clone** — `git clone --bare` downloads the full repository (commits,
   trees and file contents) into `tmp/scan-<random>/`, created in mode
   `0700`. A full clone measured ~×33 faster than a partial
   `--filter=blob:none` clone on the reference repository: the commit
   window needs every blob anyway, and the partial filter fragmented the
   same transfer into dozens of negotiations. Kept mirrors created by an
   older version with the partial filter are migrated on their first
   fetch: the filter is removed and the missing contents are fetched once
   (`fetch --refetch`), so “offline scans” really work offline.
4. **Compute** — `git ls-tree -r` reads the tree entries,
   `git cat-file --batch` reads the blob contents in memory,
   `git log --numstat` reads the commit window. Line counts, README and
   roadmap text and commit statistics are computed locally, from the git
   objects. No number ever comes from an API.
5. **Purge** — the temporary folder is deleted: on success, on failure,
   and at the next start if the app was interrupted mid-scan (leftover
   `tmp/scan-*` folders are removed at startup).
6. **Keep (only if you asked)** — with “Keep a local copy for offline
   scans” checked, the copy moves to `mirrors/<owner>/<repo>.git`, counts
   against the quotas below and appears in Settings → Storage with a
   Delete button.

## 3. Where the data lives

Everything lives in nexus-katana's own data directory, one layout per OS:

| OS | Folder | Permissions |
|---|---|---|
| Linux | `~/.local/share/nexus-katana/{mirrors,tmp}/` | `0700` (folders and contents) |
| macOS | `~/Library/Application Support/nexus-katana/{mirrors,tmp}/` | `0700` |
| Windows | `%LOCALAPPDATA%\nexus-katana\{mirrors,tmp}\` | ACL inherited from your profile |

- Folders are created atomically in mode `0700` on Linux and macOS: only
  your user can read them. On Windows, the folder inherits the ACL of your
  profile.
- Temporary clones go to `tmp/scan-<random>/` inside that data directory,
  never in the system `/tmp`.
- Kept copies (mirrors) are bare git repositories — one packed copy per
  repository — under `mirrors/<owner>/<repo>.git`.

## 4. Quotas and limits

Five settings keys bound what a GitHub scan may do. Defaults:

| Key | Default | On overflow |
|---|---|---|
| `mirror_quota_mb` | 2048 | LRU eviction (persistent mirrors only) |
| `mirror_max_per_repo_mb` | 512 | repository refused at creation (HTTP 422) |
| `github_max_blob_mb` | 256 | blob skipped, warning, scan continues |
| `github_max_files` | 200000 | scan stopped, explicit error |
| `github_scan_timeout_s` | 300 | git process killed, explicit error naming the step and the applied limit |

Every remote git call runs under the scan timeout (not the legacy 10 s:
no pass is killed while announcing a longer limit). A timeout failure is
stated in plain language — the real step and the real applied limit, with
the remedy, and never a settings id or a git command name; the technical
detail stays in the logs. The scan itself runs detached from the HTTP
request: adding a project answers 201 immediately and the progress
streams live on `/api/events` (steps `clone`, `files`, `log`, `roadmap`,
`write`); closing the browser never cancels a scan, and a server stop
closes interrupted runs as `cancelled` (the project keeps its previous
state).

`nexus doctor` shows the same figures from a terminal: `mirrors: N repos,
X MB / 2048 MB`, and `github token: present` (never its value).

## 5. Deleting a kept copy

Three ways, all immediate:

1. **“Edit project”** — uncheck “Keep a local copy for offline scans”: the
   copy is deleted at once.
2. **Storage → Delete** — the Delete button on the mirror row removes that
   copy. If a project still uses it, the server answers HTTP 409 with the
   list of the using project ids.
3. **Storage → “Purge orphans”** — removes the copies no project uses any
   more. A project you deleted leaves its mirror as an orphan: “Purge
   orphans” removes it, or LRU eviction targets it when the total quota is
   exceeded.

The repository on github.com is never touched: deletion only removes local
files under `mirrors/`.

## 6. What leaves your machine

Two hosts, nothing else:

| Host | What is sent | When |
|---|---|---|
| `github.com` | the clone/fetch request for `owner/repo` and your ref, by git over HTTPS; the device-flow authentication requests (`/login/device/code`, `/login/oauth/access_token`) and the token refresh | every scan that needs a clone or a fetch; connecting your account; every 8 hours of use (token refresh) |
| `api.github.com` | `GET /repos/{owner}/{repo}` — the default branch and the size estimate; `GET /user`, `GET /user/installations`, `GET /user/installations/{id}/repositories` — read-only, with your token in the `Authorization` header | ref left empty; the “Estimate size” button; connecting; the repository picker |

No file content, no computed number and no telemetry is sent anywhere
else. There is no third host.

- The GitHub token is sent only to github.com and api.github.com: to git
  as an HTTP header injected into the git process through environment
  variables, to the REST API in the `Authorization` header. It is never
  placed in a URL, never passed as a command-line argument, never sent to
  the browser, never written to disk (data directory, mirrors, database
  and logs are covered by automated anti-leak tests). A redirect to
  another host never carries the `Authorization` header.
- Public repositories clone anonymously: no token at all.

## 7. Private repositories

- **Connecting:** Settings → GitHub → “Connect” runs the device flow of
  the **nexus-katana GitHub App** (read-only): nexus-katana shows a code
  in the card; the link opens github.com/login/device in your browser
  when you click it (a new tab on the web, the system browser on the
  desktop), and the card's Copy button copies the code. There is no
  token field anywhere: nothing to paste.
- **What the App can do:** the App asks only **Contents: Read** +
  **Metadata: Read** — it cannot push, cannot open or close issues,
  cannot touch webhooks, settings or actions. You install it on your
  account (all repositories, or a selection); the repository list shows
  exactly what the installation can see. If you authorized but did not
  install it yet, Settings shows the “installation pending” state with an
  Install link (https://github.com/apps/nexus-katana-portal/installations/new).
- **Storage of the token:** in your operating system keyring (service
  `nexus-katana`), as a versioned pair — an access token (`ghu_`, expires
  after 8 hours) and a refresh token (`ghr`, 6 months). It is never
  written to disk and never displayed; the app and `nexus doctor` show
  only `github token: present` or `absent`. The access token is refreshed
  automatically 5 minutes before it expires; refreshing is one-way (the
  old pair dies), so the new pair is stored before anything else uses it.
- **Session end:** if the session cannot be refreshed (revoked on GitHub,
  six months without launching the app), the stored credentials are
  removed and Settings shows “Session ended — connect again”. No retry
  loop is ever armed.
- **Revocation:** “Disconnect” in Settings removes the keyring entry. To
  revoke on GitHub's side: github.com → Settings → Installed GitHub Apps
  (remove the installation) or Settings → Applications (revoke the
  authorization) — this step is manual; nexus-katana has no client
  secret, so it cannot revoke through the API. A mid-session revocation
  is detected on the next GitHub call (401): the card switches to
  “Session ended”, the credentials are removed.
- **Upgrading from an earlier version:** the old OAuth token (a plain
  `gho_…` value) is detected and removed at the first start — Settings
  says so under the not-connected card. Revoke the old authorization on
  github.com → Settings → Applications (the OAuth app is no longer used),
  then connect the GitHub App.

Errors you may see on a project (exact messages):

| Message | Meaning |
|---|---|
| `github network` | github.com unreachable (DNS, timeout) |
| `github rate limited` | GitHub answered 403 rate limit / abuse detection; the retry waits for the retry-after |
| `github private — authenticate` | private repository without a token — connect your account |
| `ref not found: <ref>` | the ref you typed does not exist on the repository |
| `repo not found` | repository renamed or deleted |

## 8. Local repositories

Local projects are scanned in place, on your filesystem. Nothing is copied
into the data directory and nothing is downloaded.

## 9. FAQ

- **What is downloaded from my GitHub repository?** The commit history and
  directory trees, then the file contents the calculations need — see
  [section 2](#2-what-happens-on-every-scan).
- **Where is the data stored?** In nexus-katana's data directory, private
  to your user (`0700` on Linux/macOS, profile ACL on Windows) — see
  [section 3](#3-where-the-data-lives).
- **How long does it stay?** The temporary copy dies at the end of the
  scan; kept copies exist only with “Keep a local copy for offline scans”
  checked, bounded by the quotas — see [sections 4 and 5](#4-quotas-and-limits).
- **What leaves my machine?** `owner/repo` and your ref to `github.com`,
  the read-only REST requests (default branch and size, your account and
  installations) to `api.github.com` — nothing else; see
  [section 6](#6-what-leaves-your-machine).
- **How do I delete a kept copy?** Edit project, Storage → Delete, or
  Storage → “Purge orphans”; github.com is never touched — see
  [section 5](#5-deleting-a-kept-copy).
