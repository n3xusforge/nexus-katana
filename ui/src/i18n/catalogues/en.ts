/**
 * Catalogue EN — langue SOURCE (SPEC-045). Toute chaîne visible de
 * l'UI passe par ce catalogue ; les autres langues (`fr.ts`, `de.ts`,
 * `es.ts`, `it.ts`) portent EXACTEMENT ces clés (typées `Catalogue` :
 * une clé manquante ou en trop est une erreur de compile) et en tête
 * de chacune la mention « à relire par un locuteur natif » pour DE/
 * ES/IT.
 *
 * INVENTAIRE EXACT (étape 2 de la spec) : la table clé → texte EN →
 * domaine, en tête du catalogue, fait foi à la revue. Elle est
 * GÉNÉRÉE depuis ce fichier par `scripts/i18n-inventory.mjs`
 * (`node scripts/i18n-inventory.mjs` depuis `ui/`) — régénérer après
 * toute modification des clés ou des textes EN.
 *
 * Exclusions assumées (chaînes non traduites, hors catalogue) :
 * - noms propres et marques : « Nexus // Katana », « GitHub »,
 *   « GPL-3.0-or-later », « README.md » (nom de fichier), les URL (liens affichés
 *   et cibles), « Contents » / « Metadata » (noms de scopes API) ;
 * - code et exemples machine : `POST /api/projects`, `nexus migrate`,
 *   `docs/github-mode.md`, `mirror_quota_mb`, `tmp/`, `nexus doctor`,
 *   `mirrors/<owner>/<repo>.git`, sorties de commande
 *   (`mirrors: N repos, X MB / 2048 MB`, `github token: present`),
 *   placeholders d'exemple (`/home/you/my-repo`, `octocat`,
 *   `hello-world`, les globs d'exemple des trois champs, `#a78bfa`,
 *   `my-repo`) ;
 * - formats et unités : nombres (`toLocaleString`), dates ISO,
 *   tailles (`B`/`KiB`/`MiB`), durées (`N s`, `N min`) et âges
 *   compacts (`2h`, `3d`, `1w`, `1mo`, `1y`, `now` — maquette spec-22),
 *   intervalles auto-refresh (`60s`, `10min`), code HTTP synthétique
 *   (`HTTP 404`), `v` de version ;
 * - signes et glyphes : `+`, `−`, `—`, `…`, `←`, `→`, `↑`, `▸`,
 *   `✓`, `✗`, `○`, `⚠`, `⋯`, `📝`, `📄`, `✕`, coche `x` des tasks ;
 * - messages SERVEUR (`ApiError`, corps JSON, logs) : anglais par
 *   contrat, affichés tels quels.
 *
 * Convention de couture : quand un texte EN s'enchaîne avec du JSX
 * non traduisible (code mono, lien, <strong>), la ponctuation de
 * couture (espace, tiret, deux-points) vit EN TÊTE de la valeur du
 * chunk suivant — les gabarits restent des chaînes pures.
 *
 * <!-- INVENTORY:BEGIN -->

Total strings: **450** — breakdown by domain:

| Domain | Keys |
|---|---|
| common (transverse) | 22 |
| titles (document.title) | 6 |
| shell (rail, topbar, window, 404, period, refresh/auto, export, update) | 32 |
| scan (aggregate strip, steps, progress labels) | 23 |
| gs (global search — shell domain) | 14 |
| dashboard (cards, projects table, code/tests split) | 35 |
| time (periods, relative ages) | 17 |
| project (detail page) | 31 |
| cf (commit filters — project domain) | 1 |
| errors (banners, refresh/export/scan statuses) | 21 |
| chart (charts — project domain) | 15 |
| settings (nav + panes) | 72 |
| gh (shared GitHub card — settings domain) | 78 |
| modals (project modals, explorer) | 61 |
| form (form fields and errors — modals domain) | 19 |
| readme (README viewer — modals domain) | 3 |

Exact inventory key → EN text → domain:

| Key | EN text | Domain |
|---|---|---|
| `common.cancel` | Cancel | common (transverse) |
| `common.close` | Close | common (transverse) |
| `common.retry` | Retry | common (transverse) |
| `common.search` | Search | common (transverse) |
| `common.reset` | Reset | common (transverse) |
| `common.save` | Save | common (transverse) |
| `common.saving` | Saving… | common (transverse) |
| `common.delete` | Delete | common (transverse) |
| `common.deleting` | Deleting… | common (transverse) |
| `common.reload` | Reload | common (transverse) |
| `common.loading` | Loading… | common (transverse) |
| `common.allAuthors` | All authors | common (transverse) |
| `common.date` | Date | common (transverse) |
| `common.author` | Author | common (transverse) |
| `common.hash` | Hash | common (transverse) |
| `common.message` | Message | common (transverse) |
| `common.project` | Project | common (transverse) |
| `common.commits` | Commits | common (transverse) |
| `common.added` | Added | common (transverse) |
| `common.deleted` | Deleted | common (transverse) |
| `common.roadmap` | Roadmap | common (transverse) |
| `common.lastKnown` | Showing the last known values. | common (transverse) |
| `titles.dashboard` | Nexus // Katana — Dashboard | titles (document.title) |
| `titles.project` | Project — Nexus // Katana | titles (document.title) |
| `titles.projectNamed` | {name} — Nexus // Katana | titles (document.title) |
| `titles.search` | Nexus // Katana — Search | titles (document.title) |
| `titles.settings` | Settings — Nexus // Katana | titles (document.title) |
| `titles.notFound` | Not Found — Nexus // Katana | titles (document.title) |
| `shell.ariaPrimary` | Primary | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.ariaBreadcrumb` | Breadcrumb | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.ariaDashboard` | Dashboard | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.logoAria` | Nexus // Katana — Dashboard | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.ariaSearch` | Search commits | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.exportCsv` | Export CSV | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.ariaSettings` | Settings | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.titleSettings` | Settings | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.refresh` | Refresh | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.refreshing` | Refreshing... | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.autoRefresh` | Auto | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.autoRefreshAria` | Auto-refresh | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.autoRefreshIntervalAria` | Auto-refresh interval | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.winMinimize` | Minimize window | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.winMaximize` | Maximize window | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.winRestore` | Restore window | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.winClose` | Close window | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.notFoundTitle` | Page not found | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.notFoundBody` | The page you are looking for does not exist. | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.backToDashboard` | ← Back to dashboard | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.prevPage` | ← Prev | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.nextPage` | Next → | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.pageOf` | Page {page} / {pages} | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.periodToday` | Today | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.periodNDays` | {n} days | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.periodAll` | All | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.exportSaved` | ✓ Saved — {path} | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.exportFailed` | Export failed | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.update.aria` | Update — open releases | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.update.available` | Update available — click to download | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.update.downloading` | Downloading update… | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `shell.update.restart` | Restart to install the update | shell (rail, topbar, window, 404, period, refresh/auto, export, update) |
| `scan.stepClone` | Download repository | scan (aggregate strip, steps, progress labels) |
| `scan.stepFiles` | Reading files | scan (aggregate strip, steps, progress labels) |
| `scan.stepLog` | Reading history | scan (aggregate strip, steps, progress labels) |
| `scan.stepRoadmap` | Roadmaps | scan (aggregate strip, steps, progress labels) |
| `scan.stepWrite` | Writing snapshots | scan (aggregate strip, steps, progress labels) |
| `scan.stripClone` | download repository | scan (aggregate strip, steps, progress labels) |
| `scan.stripFiles` | reading files | scan (aggregate strip, steps, progress labels) |
| `scan.stripLog` | reading history | scan (aggregate strip, steps, progress labels) |
| `scan.stripRoadmap` | roadmaps | scan (aggregate strip, steps, progress labels) |
| `scan.stripWrite` | writing snapshots | scan (aggregate strip, steps, progress labels) |
| `scan.stripStarted` | starting | scan (aggregate strip, steps, progress labels) |
| `scan.scanningOne` | Scanning 1 project | scan (aggregate strip, steps, progress labels) |
| `scan.scanningMany` | Scanning {n} projects | scan (aggregate strip, steps, progress labels) |
| `scan.doneOf` | {done} of {total} done | scan (aggregate strip, steps, progress labels) |
| `scan.progressTarget` | project {id} | scan (aggregate strip, steps, progress labels) |
| `scan.progressDownload` | downloading repository | scan (aggregate strip, steps, progress labels) |
| `scan.progressCounting` | counting files | scan (aggregate strip, steps, progress labels) |
| `scan.progressHistory` | commit history | scan (aggregate strip, steps, progress labels) |
| `scan.progressRoadmap` | roadmaps | scan (aggregate strip, steps, progress labels) |
| `scan.progressWriting` | writing snapshots | scan (aggregate strip, steps, progress labels) |
| `scan.progressStarting` | starting | scan (aggregate strip, steps, progress labels) |
| `scan.progressFilesDone` | Scan {target} — {done}/{total} files | scan (aggregate strip, steps, progress labels) |
| `scan.progressStep` | Scan {target} — {step}… | scan (aggregate strip, steps, progress labels) |
| `gs.title` | Search | gs (global search — shell domain) |
| `gs.placeholder` | message, author or hash prefix 7+ | gs (global search — shell domain) |
| `gs.scopeAll` | All projects | gs (global search — shell domain) |
| `gs.scopeAria` | Search scope | gs (global search — shell domain) |
| `gs.queryAria` | Search query | gs (global search — shell domain) |
| `gs.resultsOne` | {n} result for “{q}” | gs (global search — shell domain) |
| `gs.resultsMany` | {n} results for “{q}” | gs (global search — shell domain) |
| `gs.noResults` | No results for “{q}” | gs (global search — shell domain) |
| `gs.noResultsHelp` | Try another word, a hash prefix (7 characters or more), or widen the scope to All projects. | gs (global search — shell domain) |
| `gs.prevPageAria` | Previous page | gs (global search — shell domain) |
| `gs.nextPageAria` | Next page | gs (global search — shell domain) |
| `gs.keyEsc` | Esc | gs (global search — shell domain) |
| `gs.helpOpen` | opens the search | gs (global search — shell domain) |
| `gs.helpClear` | clears the query | gs (global search — shell domain) |
| `dash.overview` | Overview | dashboard (cards, projects table, code/tests split) |
| `dash.projectsTitle` | Projects | dashboard (cards, projects table, code/tests split) |
| `dash.totalLines` | Total lines | dashboard (cards, projects table, code/tests split) |
| `dash.addedCard` | Added | dashboard (cards, projects table, code/tests split) |
| `dash.deletedCard` | Deleted | dashboard (cards, projects table, code/tests split) |
| `dash.commitsCard` | Commits | dashboard (cards, projects table, code/tests split) |
| `dash.code` | Code | dashboard (cards, projects table, code/tests split) |
| `dash.tests` | Tests | dashboard (cards, projects table, code/tests split) |
| `dash.headLines` | Lines | dashboard (cards, projects table, code/tests split) |
| `dash.headCodeTests` | Code · Tests | dashboard (cards, projects table, code/tests split) |
| `dash.ariaSortedTable` | Projects sorted by activity | dashboard (cards, projects table, code/tests split) |
| `dash.noProjects` | No projects yet | dashboard (cards, projects table, code/tests split) |
| `dash.noProjectsHint1` | Add a project with | dashboard (cards, projects table, code/tests split) |
| `dash.noProjectsHintOr` | (or | dashboard (cards, projects table, code/tests split) |
| `dash.noProjectsHint2` | ), then scan it. | dashboard (cards, projects table, code/tests split) |
| `dash.totals` | Totals | dashboard (cards, projects table, code/tests split) |
| `dash.chipScanning` | Scanning | dashboard (cards, projects table, code/tests split) |
| `dash.chipFailed` | Failed | dashboard (cards, projects table, code/tests split) |
| `dash.chipNa` | N/A | dashboard (cards, projects table, code/tests split) |
| `dash.readmeBtnTitle` | Read README.md | dashboard (cards, projects table, code/tests split) |
| `dash.ariaCodeShare` | Code {pct}% of {total} lines | dashboard (cards, projects table, code/tests split) |
| `dash.ariaRoadmap` | Roadmap {pct}% complete | dashboard (cards, projects table, code/tests split) |
| `dash.roadmapRaw` | text | dashboard (cards, projects table, code/tests split) |
| `dash.ariaCodeTestsTotal` | Code {code}% / Tests {tests}% of total lines | dashboard (cards, projects table, code/tests split) |
| `dash.footCodeTests` | code {code} · tests {tests} | dashboard (cards, projects table, code/tests split) |
| `dash.addedPerDay` | Lines added per day, {period} | dashboard (cards, projects table, code/tests split) |
| `dash.deletedPerDay` | Lines deleted per day, {period} | dashboard (cards, projects table, code/tests split) |
| `dash.commitsPerDay` | Commits per day, {period} | dashboard (cards, projects table, code/tests split) |
| `dash.ariaSplitAdded` | Code {code}% / Tests {tests}% of lines added {period} | dashboard (cards, projects table, code/tests split) |
| `dash.splitLabel` | {code} code · {tests} tests added {period} | dashboard (cards, projects table, code/tests split) |
| `dash.errSummary` | Unable to load dashboard data | dashboard (cards, projects table, code/tests split) |
| `dash.projectsFilterPlaceholder` | Filter projects… | dashboard (cards, projects table, code/tests split) |
| `dash.projectsFilterAria` | Filter projects | dashboard (cards, projects table, code/tests split) |
| `dash.projectsFilterToggle` | Filter projects | dashboard (cards, projects table, code/tests split) |
| `dash.projectsNoMatch` | No project matches “{filter}”. | dashboard (cards, projects table, code/tests split) |
| `time.periodToday` | today | time (periods, relative ages) |
| `time.periodAllTime` | all time | time (periods, relative ages) |
| `time.periodLastNDays` | last {n} days | time (periods, relative ages) |
| `time.windowNDays` | {n} d | time (periods, relative ages) |
| `time.windowAllShort` | all | time (periods, relative ages) |
| `time.windowOneDay` | 1 day | time (periods, relative ages) |
| `time.windowAllLong` | all history | time (periods, relative ages) |
| `time.justNow` | just now | time (periods, relative ages) |
| `time.minAgo` | {n} min ago | time (periods, relative ages) |
| `time.hoursAgo` | {n} h ago | time (periods, relative ages) |
| `time.yesterday` | yesterday | time (periods, relative ages) |
| `time.daysAgo` | {n} days ago | time (periods, relative ages) |
| `time.monthAgo` | {n} month ago | time (periods, relative ages) |
| `time.monthsAgo` | {n} months ago | time (periods, relative ages) |
| `time.yearAgo` | {n} year ago | time (periods, relative ages) |
| `time.yearsAgo` | {n} years ago | time (periods, relative ages) |
| `time.neverScanned` | never scanned | time (periods, relative ages) |
| `proj.title` | Project | project (detail page) |
| `proj.notFoundTitle` | Project not found | project (detail page) |
| `proj.notFoundBody1` | The project | project (detail page) |
| `proj.notFoundBody2` |  does not exist. | project (detail page) |
| `proj.backToDashboard` | ← Dashboard | project (detail page) |
| `proj.scanning` | Scanning | project (detail page) |
| `proj.scanningStep` | Scanning — {step} | project (detail page) |
| `proj.scanFailed` | Scan failed | project (detail page) |
| `proj.failedLastKnown` | the data shown is the last known state. | project (detail page) |
| `proj.failedNoData` | this project has no data yet: the first scan did not finish. | project (detail page) |
| `proj.unknownError` | unknown error | project (detail page) |
| `proj.failedAfter` | Failed after {n} s | project (detail page) |
| `proj.failedToday` | today at {time} | project (detail page) |
| `proj.failedOn` | on {date} at {time} | project (detail page) |
| `proj.retryRuns` | Retry runs the scan again. | project (detail page) |
| `proj.retrying` | Retrying… | project (detail page) |
| `proj.retryScan` | Retry scan | project (detail page) |
| `proj.metricStockLines` | Lines (current stock) | project (detail page) |
| `proj.metricCommitsWindow` | Commits · {window} | project (detail page) |
| `proj.metricAddedWindow` | Added · {window} | project (detail page) |
| `proj.metricDeletedWindow` | Deleted · {window} | project (detail page) |
| `proj.metricDeltaLocWindow` | Δ LOC · {window} | project (detail page) |
| `proj.noSnapshot` | No snapshot data available yet | project (detail page) |
| `proj.sectionCommits` | Commits | project (detail page) |
| `proj.sectionHistoryWindow` | History ({window}) | project (detail page) |
| `proj.headTotalLines` | Total Lines | project (detail page) |
| `proj.roadmapProgress` | Roadmap — {pct}% ({done}/{total}) | project (detail page) |
| `proj.commitsWindowOne` | {n} commit · {window} · page {page}/{pages} | project (detail page) |
| `proj.commitsWindowMany` | {n} commits · {window} · page {page}/{pages} | project (detail page) |
| `proj.headFiles` | Files | project (detail page) |
| `proj.noCommits` | No commits found for this period. | project (detail page) |
| `cf.placeholder` | Search commits... | cf (commit filters — project domain) |
| `err.unableCommits` | Unable to load commits | errors (banners, refresh/export/scan statuses) |
| `err.unableAuthors` | Unable to load the author list. | errors (banners, refresh/export/scan statuses) |
| `err.checkConnectionTail` | . Check your connection and try again. | errors (banners, refresh/export/scan statuses) |
| `err.checkConnectionHint` | Check your connection and try again. | errors (banners, refresh/export/scan statuses) |
| `err.unableDashboard` | Unable to load dashboard data | errors (banners, refresh/export/scan statuses) |
| `err.unableSettings` | Unable to load settings | errors (banners, refresh/export/scan statuses) |
| `err.unableProject` | Unable to load project | errors (banners, refresh/export/scan statuses) |
| `err.refreshCancelled` | Refresh cancelled (page reloaded) | errors (banners, refresh/export/scan statuses) |
| `err.refreshFailed` | Refresh failed: {message} | errors (banners, refresh/export/scan statuses) |
| `err.refreshFailedHttp` | Refresh failed ({code}): {message} | errors (banners, refresh/export/scan statuses) |
| `err.refreshTimedOut` | Refresh is still scanning in the background — live progress in Settings → Projects. | errors (banners, refresh/export/scan statuses) |
| `err.scanFailedStatus` | Scan failed ({code}): {message} | errors (banners, refresh/export/scan statuses) |
| `err.stoppedAfter` | stopped after {n} s | errors (banners, refresh/export/scan statuses) |
| `err.stopped` | stopped | errors (banners, refresh/export/scan statuses) |
| `err.notReached` | not reached | errors (banners, refresh/export/scan statuses) |
| `err.firstScanFailed` | FIRST SCAN — FAILED | errors (banners, refresh/export/scan statuses) |
| `err.firstScanLive` | FIRST SCAN — LIVE STEPS | errors (banners, refresh/export/scan statuses) |
| `err.scanCreatedHint` | The project was created — it's already in Projects, marked failed. Retry runs the scan again; Close keeps it in the list. | errors (banners, refresh/export/scan statuses) |
| `err.scanCloseAnytime` | You can close this dialog at any time — the scan keeps going and you'll find its progress in Projects. | errors (banners, refresh/export/scan statuses) |
| `err.retryFailed` | Retry failed | errors (banners, refresh/export/scan statuses) |
| `err.closeKeepWatching` | Close — keep watching in Projects | errors (banners, refresh/export/scan statuses) |
| `chart.activity` | Activity | chart (charts — project domain) |
| `chart.locTitle` | LoC +/− | chart (charts — project domain) |
| `chart.codeVsTests` | Code vs Tests | chart (charts — project domain) |
| `chart.commitsPerDay` | Commits/day | chart (charts — project domain) |
| `chart.added` | Added | chart (charts — project domain) |
| `chart.deleted` | Deleted | chart (charts — project domain) |
| `chart.commits` | Commits | chart (charts — project domain) |
| `chart.codeAdded` | Code added | chart (charts — project domain) |
| `chart.testsAdded` | Tests added | chart (charts — project domain) |
| `chart.ariaLoc` | Bar chart: lines added/deleted per day over the last {days} days — same data as the History table below | chart (charts — project domain) |
| `chart.ariaCommits` | Line chart: commits per day over the last {days} days — same data as the History table below | chart (charts — project domain) |
| `chart.failedToLoad` | Failed to load chart | chart (charts — project domain) |
| `chart.noDataForPeriod` | No data for this period | chart (charts — project domain) |
| `chart.noTestData` | No test data | chart (charts — project domain) |
| `chart.ariaCodeTests` | Stacked bar chart: code vs tests added per day over the last {days} days | chart (charts — project domain) |
| `set.title` | Settings | settings (nav + panes) |
| `set.ariaPane` | Settings — {section} | settings (nav + panes) |
| `set.nav.projects` | Projects | settings (nav + panes) |
| `set.nav.github` | GitHub | settings (nav + panes) |
| `set.nav.storage` | Storage | settings (nav + panes) |
| `set.nav.advanced` | Advanced | settings (nav + panes) |
| `set.nav.language` | Language | settings (nav + panes) |
| `set.nav.about` | About | settings (nav + panes) |
| `set.projects.title` | Projects | settings (nav + panes) |
| `set.projects.sub` | Local folders and GitHub mirrors, scanned from the dashboard. | settings (nav + panes) |
| `set.projects.newProject` | New project | settings (nav + panes) |
| `set.projects.filterPlaceholder` | Filter projects… | settings (nav + panes) |
| `set.projects.filterAria` | Filter projects | settings (nav + panes) |
| `set.projects.emptyTitle` | No project yet. | settings (nav + panes) |
| `set.projects.emptySub` | Add a local folder or a GitHub repository — the first scan runs immediately. | settings (nav + panes) |
| `set.projects.noMatch` | No project matches “{filter}”. | settings (nav + panes) |
| `set.projects.chipLocal` | local | settings (nav + panes) |
| `set.projects.chipGithub` | github · {ref} | settings (nav + panes) |
| `set.projects.chipFailed` | failed | settings (nav + panes) |
| `set.projects.scanning` | Scanning | settings (nav + panes) |
| `set.projects.scanningStep` | Scanning — {step} | settings (nav + panes) |
| `set.projects.ariaActions` | Actions — {name} | settings (nav + panes) |
| `set.projects.editProject` | Edit project… | settings (nav + panes) |
| `set.projects.deleteEllipsis` | Delete… | settings (nav + panes) |
| `set.projects.hintIdle` | The dashboard scans these. Editing opens a dialog; deleting asks for confirmation. | settings (nav + panes) |
| `set.projects.hintFollow` | The dialog was closed — the scan keeps going, and this list keeps updating until it finishes. | settings (nav + panes) |
| `set.projects.mirrorTitle` | {source} — mirror: {path} | settings (nav + panes) |
| `set.storage.title` | Storage | settings (nav + panes) |
| `set.storage.sub` | Only kept mirrors take space. Ephemeral scans leave nothing behind. | settings (nav + panes) |
| `set.storage.purge` | Purge orphans | settings (nav + panes) |
| `set.storage.purging` | Purging… | settings (nav + panes) |
| `set.storage.usedTotal` | {size} used | settings (nav + panes) |
| `set.storage.mirrorsMetaOne` | {n} mirror · quota {quota} MB | settings (nav + panes) |
| `set.storage.mirrorsMetaMany` | {n} mirrors · quota {quota} MB | settings (nav + panes) |
| `set.storage.gaugeAria` | Storage used: {used} of {quota} MB quota | settings (nav + panes) |
| `set.storage.scansRunningOne` | {n} scan running | settings (nav + panes) |
| `set.storage.scansRunningMany` | {n} scans running | settings (nav + panes) |
| `set.storage.tmpPrefix` |  · tmp  | settings (nav + panes) |
| `set.storage.tmpDirsOne` | {n} directory | settings (nav + panes) |
| `set.storage.tmpDirsMany` | {n} directories | settings (nav + panes) |
| `set.storage.tmpEmptyWord` | empty | settings (nav + panes) |
| `set.storage.tmpEmptyTail` |  — nothing is left behind, even if the page was closed mid-scan | settings (nav + panes) |
| `set.storage.quotaHint1` | Quota read from  | settings (nav + panes) |
| `set.storage.quotaHint2` | ; the bar is used / quota. | settings (nav + panes) |
| `set.storage.purgeReport` | Purged {tmp} temp dir(s) and {mirrors} orphan mirror(s) — {freed} freed. | settings (nav + panes) |
| `set.storage.ephemeral1` | GitHub scans run on an ephemeral copy:  | settings (nav + panes) |
| `set.storage.ephemeral2` |  holds it during the scan only and is always purged. Mirrors below exist only for projects with “keep a local copy for offline scans” checked. | settings (nav + panes) |
| `set.storage.headMirror` | Mirror | settings (nav + panes) |
| `set.storage.headPath` | Path | settings (nav + panes) |
| `set.storage.headSize` | Size | settings (nav + panes) |
| `set.storage.headLastFetch` | Last fetch | settings (nav + panes) |
| `set.storage.headUsedBy` | Used by | settings (nav + panes) |
| `set.storage.headActions` | Actions | settings (nav + panes) |
| `set.storage.noMirrors` | No mirrors stored — ephemeral scans leave nothing behind. | settings (nav + panes) |
| `set.storage.orphan` | — (orphan) | settings (nav + panes) |
| `set.advanced.title` | Advanced | settings (nav + panes) |
| `set.advanced.sub` | Effective settings, exactly as the server applies them — read-only. | settings (nav + panes) |
| `set.advanced.headKey` | Key | settings (nav + panes) |
| `set.advanced.headValue` | Value | settings (nav + panes) |
| `set.advanced.hint` | No control here on purpose: this pane answers “what is the server actually using?”. Values are changed in the config, not by clicking. | settings (nav + panes) |
| `set.language.title` | Language | settings (nav + panes) |
| `set.language.sub` | Interface language — applied immediately, stored on this machine. | settings (nav + panes) |
| `set.language.field` | Language | settings (nav + panes) |
| `set.language.fieldAria` | Interface language | settings (nav + panes) |
| `set.language.help` | English is the source language. Français is fully translated; Deutsch, Español and Italiano are initial translations — flagged for review by a native speaker (fixing them never touches the code). On first launch the interface uses your browser's language when we support it, English otherwise. | settings (nav + panes) |
| `set.about.title` | About | settings (nav + panes) |
| `set.about.sub` | What this app is, which version you are running, and where its sources live. | settings (nav + panes) |
| `set.about.desc` | A local-first dashboard for your repositories: lines of code, tests and commit history, scanned on your machine. | settings (nav + panes) |
| `set.about.licence` | Licence | settings (nav + panes) |
| `set.about.licenseValue` | GPL-3.0-or-later | settings (nav + panes) |
| `set.about.repository` | Repository | settings (nav + panes) |
| `set.about.noteNewTab` | opens in a new tab | settings (nav + panes) |
| `gh.subChecking` | Connect the Nexus Katana GitHub App to scan private repositories. Read-only, revocable from GitHub at any time. | gh (shared GitHub card — settings domain) |
| `gh.subFlow` | A short code appears in this card — enter it on {url}. Nothing opens automatically. | gh (shared GitHub card — settings domain) |
| `gh.subNotInstalled` | The App must be installed on the account before its repositories become visible. | gh (shared GitHub card — settings domain) |
| `gh.subConnected` | The list reflects the repositories where the Nexus Katana App is installed. | gh (shared GitHub card — settings domain) |
| `gh.codeExpired` | This code expired — connect again. | gh (shared GitHub card — settings domain) |
| `gh.authorizationDenied` | Authorization denied on github.com — nothing was stored. | gh (shared GitHub card — settings domain) |
| `gh.deviceFlowError` | GitHub device flow error. | gh (shared GitHub card — settings domain) |
| `gh.checking` | Checking connection… | gh (shared GitHub card — settings domain) |
| `gh.readingKeyring` | Reading the keyring status… | gh (shared GitHub card — settings domain) |
| `gh.waitingOnGithub` | Waiting for you on github.com | gh (shared GitHub card — settings domain) |
| `gh.openPrefix` | Open | gh (shared GitHub card — settings domain) |
| `gh.openSuffix` | and enter the code | gh (shared GitHub card — settings domain) |
| `gh.waitingAuth` | Waiting for authorization — polling follows the interval sent by GitHub. The code expires in 15 minutes. | gh (shared GitHub card — settings domain) |
| `gh.connectedAs` | connected · {login} | gh (shared GitHub card — settings domain) |
| `gh.chipConnected` | connected | gh (shared GitHub card — settings domain) |
| `gh.installPending` | installation pending | gh (shared GitHub card — settings domain) |
| `gh.notInstalledBody` | You authorized the App, but it is not installed on any account yet — the repository list would be empty. Install it on yours (all repositories, or a selection). The App stays read-only: | gh (shared GitHub card — settings domain) |
| `gh.install` | Install | gh (shared GitHub card — settings domain) |
| `gh.checkAgain` | Check again | gh (shared GitHub card — settings domain) |
| `gh.readOnlyThrough` | Read-only access through the installation | gh (shared GitHub card — settings domain) |
| `gh.reposThroughOne` | {n} repository visible through the installation | gh (shared GitHub card — settings domain) |
| `gh.reposThroughMany` | {n} repositories visible through the installation | gh (shared GitHub card — settings domain) |
| `gh.connectedRoOpen` |  — read-only ( | gh (shared GitHub card — settings domain) |
| `gh.connectedRoClose` | ).  | gh (shared GitHub card — settings domain) |
| `gh.connectedListNote` | The list reflects exactly what the installation can see: all repositories, or only the selected ones. | gh (shared GitHub card — settings domain) |
| `gh.replace` | Replace | gh (shared GitHub card — settings domain) |
| `gh.disconnect` | Disconnect | gh (shared GitHub card — settings domain) |
| `gh.notConnected` | Not connected | gh (shared GitHub card — settings domain) |
| `gh.publicWork` | Public repositories work without an account. | gh (shared GitHub card — settings domain) |
| `gh.connect` | Connect | gh (shared GitHub card — settings domain) |
| `gh.connecting` | Connecting… | gh (shared GitHub card — settings domain) |
| `gh.sessionEnded` | Session ended | gh (shared GitHub card — settings domain) |
| `gh.sessionEndedBody` | Your GitHub session expired, was revoked, or was issued by a previous app registration. The stored credentials were removed — connect again to continue. | gh (shared GitHub card — settings domain) |
| `gh.copy` | Copy | gh (shared GitHub card — settings domain) |
| `gh.copied` | Copied | gh (shared GitHub card — settings domain) |
| `gh.copyFailed` | Copy failed | gh (shared GitHub card — settings domain) |
| `gh.copiedStatus` | Code copied — paste it on {url}. | gh (shared GitHub card — settings domain) |
| `gh.manageLink` | Settings → Installed GitHub Apps | gh (shared GitHub card — settings domain) |
| `gh.legacyRemoved` | Your previous GitHub connection was removed — connect the Nexus Katana App again. | gh (shared GitHub card — settings domain) |
| `gh.hintConnect1` | Connecting runs a device flow — a short code appears in this card, you enter it at  | gh (shared GitHub card — settings domain) |
| `gh.hintConnect2` | . The App is then installed on your account (all repositories, or a selection) and can only  | gh (shared GitHub card — settings domain) |
| `gh.readOnlyVerb` | read | gh (shared GitHub card — settings domain) |
| `gh.hintConnect3` | :  | gh (shared GitHub card — settings domain) |
| `gh.hintConnect4` |  — no pushes, no issues, no webhooks. | gh (shared GitHub card — settings domain) |
| `gh.hintFlow` | The link opens github.com in your browser. If you deny on github.com, the card returns to  | gh (shared GitHub card — settings domain) |
| `gh.hintFlowTail` |  with the refusal message — nothing was stored. | gh (shared GitHub card — settings domain) |
| `gh.hintInstallFoot1` | Install opens github.com →  | gh (shared GitHub card — settings domain) |
| `gh.hintInstallFoot2` | . Check again re-reads the installations from GitHub — no page reload. | gh (shared GitHub card — settings domain) |
| `gh.hintManageFoot1` | Manage or remove the installation on github.com →  | gh (shared GitHub card — settings domain) |
| `gh.hintManageFoot2` | . Removing it, or revoking the authorization, ends the session here — the card returns to  | gh (shared GitHub card — settings domain) |
| `gh.hintManageFoot3` | . | gh (shared GitHub card — settings domain) |
| `gh.docSummary` | How the GitHub mode works — what is downloaded and where | gh (shared GitHub card — settings domain) |
| `gh.docIntro1` | Every scan of a GitHub project does this. The same explanation, with the paths and limits for your system, lives in  | gh (shared GitHub card — settings domain) |
| `gh.docIntro2` |  in the repository. | gh (shared GitHub card — settings domain) |
| `gh.docCheckLabel` | 1. Check | gh (shared GitHub card — settings domain) |
| `gh.docCheckBody` |  — git asks github.com for the repository's current commit id (sha). No code is downloaded at this step. | gh (shared GitHub card — settings domain) |
| `gh.docSkipLabel` | 2. Skip | gh (shared GitHub card — settings domain) |
| `gh.docSkipBody` |  — if the id is unchanged and today's numbers are already computed, the snapshot is rewritten from the local database: nothing is downloaded and nothing touches the network. | gh (shared GitHub card — settings domain) |
| `gh.docCloneLabel` | 3. Clone | gh (shared GitHub card — settings domain) |
| `gh.docCloneBody` |  — git downloads commits and directory trees into a private temporary folder (mode 0700, your user only). File contents are fetched only where the calculations need them. | gh (shared GitHub card — settings domain) |
| `gh.docComputeLabel` | 4. Compute | gh (shared GitHub card — settings domain) |
| `gh.docComputeBody` |  — line counts, README and roadmap text and commit statistics are computed locally, from the git objects. No number ever comes from an API. | gh (shared GitHub card — settings domain) |
| `gh.docPurgeLabel` | 5. Purge | gh (shared GitHub card — settings domain) |
| `gh.docPurgeBody` |  — the temporary folder is deleted: on success, on failure, and at the next start if the app was interrupted mid-scan. | gh (shared GitHub card — settings domain) |
| `gh.docKeepLabel` | 6. Keep (only if you asked) | gh (shared GitHub card — settings domain) |
| `gh.docKeepBody1` |  — with “Keep a local copy for offline scans” checked, the copy moves to  | gh (shared GitHub card — settings domain) |
| `gh.docKeepBody2` | , counts against the storage quotas and appears in Storage with a Delete button. | gh (shared GitHub card — settings domain) |
| `gh.docWhyLabel` | Why locally: | gh (shared GitHub card — settings domain) |
| `gh.docWhyBody` |  GitHub's API does not provide per-file line counts or per-day change counts. Computing every number from git objects is the only way to guarantee that a GitHub project and a local clone of the same commit show strictly identical numbers. | gh (shared GitHub card — settings domain) |
| `gh.docKeepChangesLabel` | What “Keep a local copy” changes: | gh (shared GitHub card — settings domain) |
| `gh.docKeepChangesBody` |  unchecked (default), scans need the network and leave nothing behind. Checked, scans can run offline, at the price of one packed copy (a bare mirror) per repository, bounded by the quotas (2048 MB in total, 512 MB per repository, by default). | gh (shared GitHub card — settings domain) |
| `gh.docDeletingLabel` | Deleting a kept copy: | gh (shared GitHub card — settings domain) |
| `gh.docDeletingBody1` |  Storage below → Delete on the mirror row; “Purge orphans” removes the copies no project uses any more; unchecking the box in “Edit project” deletes the copy immediately. The repository on GitHub is never touched. In a terminal,  | gh (shared GitHub card — settings domain) |
| `gh.docDeletingBody2` |  shows the same figures:  | gh (shared GitHub card — settings domain) |
| `gh.docDeletingBody3` |  and  | gh (shared GitHub card — settings domain) |
| `gh.docDeletingBody4` |  (never its value). | gh (shared GitHub card — settings domain) |
| `gh.docFull1` | Full details:  | gh (shared GitHub card — settings domain) |
| `gh.docFull2` |  in the repository. | gh (shared GitHub card — settings domain) |
| `modal.newProject` | New project | modals (project modals, explorer) |
| `modal.newProjectAria` | New project | modals (project modals, explorer) |
| `modal.scanInProgressAria` | New project — scan in progress | modals (project modals, explorer) |
| `modal.localFolder` | Local folder | modals (project modals, explorer) |
| `modal.github` | GitHub | modals (project modals, explorer) |
| `modal.ariaSource` | Project source | modals (project modals, explorer) |
| `modal.localPath` | Local path | modals (project modals, explorer) |
| `modal.browse` | Browse… | modals (project modals, explorer) |
| `modal.nameOptionalFolder` | Name — optional, defaults to the folder name | modals (project modals, explorer) |
| `modal.nameOptionalOwner` | Name — optional, defaults to owner/repo | modals (project modals, explorer) |
| `modal.dupPath` | Another project already uses this path — that's allowed (the legacy app could too), this will simply create a second project scanning the same repository. | modals (project modals, explorer) |
| `modal.moreOptionsLocal` | More options — test globs, roadmap, blacklist | modals (project modals, explorer) |
| `modal.moreOptionsGithub` | More options — name, offline mirror, test globs, roadmap, blacklist | modals (project modals, explorer) |
| `modal.keepMirror` | Keep a local mirror for offline scans | modals (project modals, explorer) |
| `modal.keepOfflineEdit` | Keep a local copy for offline scans — unchecking deletes the stored mirror now | modals (project modals, explorer) |
| `modal.serverChecks` | The server checks the path, then starts scanning — you can watch the progress here or in Projects. A duplicate path is allowed and creates a second project on the same repository. | modals (project modals, explorer) |
| `modal.yourRepos` | Your repositories | modals (project modals, explorer) |
| `modal.searchReposPlaceholder` | Search gateway, docs… | modals (project modals, explorer) |
| `modal.loadingRepos` | Loading your repositories… | modals (project modals, explorer) |
| `modal.reposOfOne` | {n} of {total} repository | modals (project modals, explorer) |
| `modal.reposOfMany` | {n} of {total} repositories | modals (project modals, explorer) |
| `modal.reposLoadedOne` | {n} repository loaded | modals (project modals, explorer) |
| `modal.reposLoadedMany` | {n} repositories loaded | modals (project modals, explorer) |
| `modal.noRepos` | No repository loaded. | modals (project modals, explorer) |
| `modal.noRepoMatch` | No repository matches the filter on the loaded page. | modals (project modals, explorer) |
| `modal.filterHint1` | Filter applies to the loaded page; | modals (project modals, explorer) |
| `modal.loadMore` | Load more | modals (project modals, explorer) |
| `modal.filterHint2` | asks the server for the next 100. | modals (project modals, explorer) |
| `modal.refOptional` | Ref — optional | modals (project modals, explorer) |
| `modal.defaultBranch` | default branch | modals (project modals, explorer) |
| `modal.addPublicByName` | Add a public repository by name… | modals (project modals, explorer) |
| `modal.backToRepos` | ← My repositories | modals (project modals, explorer) |
| `modal.owner` | Owner | modals (project modals, explorer) |
| `modal.repository` | Repository | modals (project modals, explorer) |
| `modal.publicByHintPicker` | Public repositories need no account: the clone is anonymous and is deleted after the scan. This is the path for a repository you do not own. | modals (project modals, explorer) |
| `modal.publicByHintInstall` | Public repositories need no account — the clone is anonymous. Private ones require the App to be installed. | modals (project modals, explorer) |
| `modal.publicByHintConnect` | Public repositories need no account — the clone is anonymous. Private ones require connecting. | modals (project modals, explorer) |
| `modal.afterInstall` | After installing, Check again re-reads the installations — the repository picker appears here, in this dialog. | modals (project modals, explorer) |
| `modal.publicLegend` | or add a public repository by name | modals (project modals, explorer) |
| `modal.notConnectedTitle` | GitHub is not connected | modals (project modals, explorer) |
| `modal.notConnectedBody` | Connect to pick among your repositories, private ones included — read-only, no token to paste. | modals (project modals, explorer) |
| `modal.flowCodeHint` | A code will appear here — enter it on {url}, then pick a repository. Nothing opens automatically. | modals (project modals, explorer) |
| `modal.flowStep1` | 1. Open  | modals (project modals, explorer) |
| `modal.flowStep2` |  in your browser. 2. Enter the code: | modals (project modals, explorer) |
| `modal.adding` | Adding… | modals (project modals, explorer) |
| `modal.addNamed` | Add {repo} | modals (project modals, explorer) |
| `modal.addProject` | Add project | modals (project modals, explorer) |
| `modal.chipPrivate` | private | modals (project modals, explorer) |
| `modal.chipPublic` | public | modals (project modals, explorer) |
| `modal.editTitle` | Edit project | modals (project modals, explorer) |
| `modal.editPathFixed` |  — the path itself is fixed; changed globs apply to the next scan. | modals (project modals, explorer) |
| `modal.editSameForm` | Same form as creation, same validations. Timezone is not editable — the server does not accept it here. | modals (project modals, explorer) |
| `modal.fieldName` | Name | modals (project modals, explorer) |
| `modal.colorOptional` | Dot colour — optional | modals (project modals, explorer) |
| `modal.deleteTitle` | Delete project | modals (project modals, explorer) |
| `modal.deleteBody1` | Delete  | modals (project modals, explorer) |
| `modal.deleteBody2` |  and all its data? This removes the project with its snapshots, commits and scan history. The repository on disk is untouched. | modals (project modals, explorer) |
| `modal.deleteNamed` | Delete {name} | modals (project modals, explorer) |
| `modal.explorerAria` | Current folder | modals (project modals, explorer) |
| `modal.explorerNoSubfolder` | No subfolder here. | modals (project modals, explorer) |
| `modal.useThisFolder` | Use this folder | modals (project modals, explorer) |
| `form.testsGlobs` | Tests globs | form (form fields and errors — modals domain) |
| `form.roadmapGlobs` | Roadmap globs | form (form fields and errors — modals domain) |
| `form.blacklist` | Blacklist | form (form fields and errors — modals domain) |
| `form.pathRequired` | A local repository path is required. | form (form fields and errors — modals domain) |
| `form.githubUrl` | This looks like a GitHub URL — use the "GitHub" source selector below instead. | form (form fields and errors — modals domain) |
| `form.globCharClasses` | character classes ([…]) are not supported (only * and **) | form (form fields and errors — modals domain) |
| `form.globBraces` | brace alternation ({a,b}) is not supported (only * and **) | form (form fields and errors — modals domain) |
| `form.globInvalid` | invalid glob "{pattern}": {error} | form (form fields and errors — modals domain) |
| `form.ownerRequired` | An owner is required. | form (form fields and errors — modals domain) |
| `form.repoRequired` | A repo is required. | form (form fields and errors — modals domain) |
| `form.ownerStart` | The owner must start with an alphanumeric character. | form (form fields and errors — modals domain) |
| `form.repoStart` | The repo must start with an alphanumeric character. | form (form fields and errors — modals domain) |
| `form.ownerChars` | The owner contains invalid characters (allowed: a-z A-Z 0-9 . _ -). | form (form fields and errors — modals domain) |
| `form.repoChars` | The repo contains invalid characters (allowed: a-z A-Z 0-9 . _ -). | form (form fields and errors — modals domain) |
| `form.ownerDotDot` | The owner must not contain "..". | form (form fields and errors — modals domain) |
| `form.repoDotDot` | The repo must not contain "..". | form (form fields and errors — modals domain) |
| `form.refStart` | The ref must not start with "-" or "/". | form (form fields and errors — modals domain) |
| `form.refChars` | The ref must not contain "..", ":" or "@". | form (form fields and errors — modals domain) |
| `form.refAllowed` | The ref contains invalid characters (allowed: a-z A-Z 0-9 . _ - / +). | form (form fields and errors — modals domain) |
| `readme.aria` | Documentation reader | readme (README viewer — modals domain) |
| `readme.prev` | Previous | readme (README viewer — modals domain) |
| `readme.next` | Next | readme (README viewer — modals domain) |
<!-- INVENTORY:END -->
 */

export const en = {
  // ------------------------------------------------------------------
  // common — verbes et mots transverses (boutons, en-têtes de colonnes)
  // ------------------------------------------------------------------
  "common.cancel": "Cancel",
  "common.close": "Close",
  "common.retry": "Retry",
  "common.search": "Search",
  "common.reset": "Reset",
  "common.save": "Save",
  "common.saving": "Saving…",
  "common.delete": "Delete",
  "common.deleting": "Deleting…",
  "common.reload": "Reload",
  "common.loading": "Loading…",
  "common.allAuthors": "All authors",
  "common.date": "Date",
  "common.author": "Author",
  "common.hash": "Hash",
  "common.message": "Message",
  "common.project": "Project",
  "common.commits": "Commits",
  "common.added": "Added",
  "common.deleted": "Deleted",
  "common.roadmap": "Roadmap",
  "common.lastKnown": "Showing the last known values.",

  // ------------------------------------------------------------------
  // titles — document.title des cinq routes
  // ------------------------------------------------------------------
  "titles.dashboard": "Nexus // Katana — Dashboard",
  "titles.project": "Project — Nexus // Katana",
  "titles.projectNamed": "{name} — Nexus // Katana",
  "titles.search": "Nexus // Katana — Search",
  "titles.settings": "Settings — Nexus // Katana",
  "titles.notFound": "Not Found — Nexus // Katana",

  // ------------------------------------------------------------------
  // shell — rail, topbar, fil d'ariane, 404, contrôles de fenêtre,
  // période, refresh/auto, bande de scan, export CSV
  // ------------------------------------------------------------------
  "shell.ariaPrimary": "Primary",
  "shell.ariaBreadcrumb": "Breadcrumb",
  "shell.ariaDashboard": "Dashboard",
  "shell.logoAria": "Nexus // Katana — Dashboard",
  "shell.ariaSearch": "Search commits",
  "shell.exportCsv": "Export CSV",
  "shell.ariaSettings": "Settings",
  "shell.titleSettings": "Settings",
  "shell.refresh": "Refresh",
  "shell.refreshing": "Refreshing...",
  "shell.autoRefresh": "Auto",
  "shell.autoRefreshAria": "Auto-refresh",
  "shell.autoRefreshIntervalAria": "Auto-refresh interval",
  "shell.winMinimize": "Minimize window",
  "shell.winMaximize": "Maximize window",
  "shell.winRestore": "Restore window",
  "shell.winClose": "Close window",
  "shell.notFoundTitle": "Page not found",
  "shell.notFoundBody": "The page you are looking for does not exist.",
  "shell.backToDashboard": "← Back to dashboard",
  "shell.prevPage": "← Prev",
  "shell.nextPage": "Next →",
  "shell.pageOf": "Page {page} / {pages}",
  "shell.periodToday": "Today",
  "shell.periodNDays": "{n} days",
  "shell.periodAll": "All",
  "shell.exportSaved": "✓ Saved — {path}",
  "shell.exportFailed": "Export failed",

  // update — le bouton « mise à jour » du rail (SPEC-054) : aria du
  // bouton (et du badge passif), badge « dispo », états téléchargement /
  // redémarrer — les quatre libellés du contrat 7, dans les cinq langues.
  "shell.update.aria": "Update — open releases",
  "shell.update.available": "Update available — click to download",
  "shell.update.downloading": "Downloading update…",
  "shell.update.restart": "Restart to install the update",

  // scan — bande agrégée, étapes (libellés Title Case) et continuations
  // de bande (casse propre à chaque langue, pas de toLowerCase runtime)
  "scan.stepClone": "Download repository",
  "scan.stepFiles": "Reading files",
  "scan.stepLog": "Reading history",
  "scan.stepRoadmap": "Roadmaps",
  "scan.stepWrite": "Writing snapshots",
  "scan.stripClone": "download repository",
  "scan.stripFiles": "reading files",
  "scan.stripLog": "reading history",
  "scan.stripRoadmap": "roadmaps",
  "scan.stripWrite": "writing snapshots",
  "scan.stripStarted": "starting",
  "scan.scanningOne": "Scanning 1 project",
  "scan.scanningMany": "Scanning {n} projects",
  "scan.doneOf": "{done} of {total} done",
  "scan.progressTarget": "project {id}",
  "scan.progressDownload": "downloading repository",
  "scan.progressCounting": "counting files",
  "scan.progressHistory": "commit history",
  "scan.progressRoadmap": "roadmaps",
  "scan.progressWriting": "writing snapshots",
  "scan.progressStarting": "starting",
  "scan.progressFilesDone": "Scan {target} — {done}/{total} files",
  "scan.progressStep": "Scan {target} — {step}…",

  // gs — recherche globale (panneau du dashboard)
  "gs.title": "Search",
  "gs.placeholder": "message, author or hash prefix 7+",
  "gs.scopeAll": "All projects",
  "gs.scopeAria": "Search scope",
  "gs.queryAria": "Search query",
  "gs.resultsOne": "{n} result for “{q}”",
  "gs.resultsMany": "{n} results for “{q}”",
  "gs.noResults": "No results for “{q}”",
  "gs.noResultsHelp": "Try another word, a hash prefix (7 characters or more), or widen the scope to All projects.",
  "gs.prevPageAria": "Previous page",
  "gs.nextPageAria": "Next page",
  "gs.keyEsc": "Esc",
  "gs.helpOpen": "opens the search",
  "gs.helpClear": "clears the query",

  // ------------------------------------------------------------------
  // dashboard — vue dashboard : cartes, table projets, split code/tests
  // ------------------------------------------------------------------
  "dash.overview": "Overview",
  "dash.projectsTitle": "Projects",
  "dash.totalLines": "Total lines",
  "dash.addedCard": "Added",
  "dash.deletedCard": "Deleted",
  "dash.commitsCard": "Commits",
  "dash.code": "Code",
  "dash.tests": "Tests",
  "dash.headLines": "Lines",
  "dash.headCodeTests": "Code · Tests",
  "dash.ariaSortedTable": "Projects sorted by activity",
  "dash.noProjects": "No projects yet",
  "dash.noProjectsHint1": "Add a project with",
  "dash.noProjectsHintOr": "(or",
  "dash.noProjectsHint2": "), then scan it.",
  "dash.totals": "Totals",
  "dash.chipScanning": "Scanning",
  "dash.chipFailed": "Failed",
  "dash.chipNa": "N/A",
  "dash.readmeBtnTitle": "Read README.md",
  "dash.ariaCodeShare": "Code {pct}% of {total} lines",
  "dash.ariaRoadmap": "Roadmap {pct}% complete",
  "dash.roadmapRaw": "text",
  "dash.ariaCodeTestsTotal": "Code {code}% / Tests {tests}% of total lines",
  "dash.footCodeTests": "code {code} · tests {tests}",
  "dash.addedPerDay": "Lines added per day, {period}",
  "dash.deletedPerDay": "Lines deleted per day, {period}",
  "dash.commitsPerDay": "Commits per day, {period}",
  "dash.ariaSplitAdded": "Code {code}% / Tests {tests}% of lines added {period}",
  "dash.splitLabel": "{code} code · {tests} tests added {period}",
  "dash.errSummary": "Unable to load dashboard data",
  "dash.projectsFilterPlaceholder": "Filter projects…",
  "dash.projectsFilterAria": "Filter projects",
  "dash.projectsFilterToggle": "Filter projects",
  "dash.projectsNoMatch": "No project matches “{filter}”.",

  // time — périodes (deux contextes de casse) et âges relatifs
  "time.periodToday": "today",
  "time.periodAllTime": "all time",
  "time.periodLastNDays": "last {n} days",
  // SPEC-050 — tokens de fenêtre portés par les libellés : forme courte
  // pour les quatre métriques d'activité (« Commits · 7 j », « Δ LOC ·
  // tout »), forme longue (« 1 jour », « 30 jours », « tout
  // l'historique ») pour la ligne de comptage Commits et le titre
  // Historique.
  "time.windowNDays": "{n} d",
  "time.windowAllShort": "all",
  "time.windowOneDay": "1 day",
  "time.windowAllLong": "all history",
  "time.justNow": "just now",
  "time.minAgo": "{n} min ago",
  "time.hoursAgo": "{n} h ago",
  "time.yesterday": "yesterday",
  "time.daysAgo": "{n} days ago",
  "time.monthAgo": "{n} month ago",
  "time.monthsAgo": "{n} months ago",
  "time.yearAgo": "{n} year ago",
  "time.yearsAgo": "{n} years ago",
  "time.neverScanned": "never scanned",

  // ------------------------------------------------------------------
  // project — page détail : métriques, bannière d'échec de scan,
  // commits, table History, roadmap, statut de scan
  // ------------------------------------------------------------------
  "proj.title": "Project",
  "proj.notFoundTitle": "Project not found",
  "proj.notFoundBody1": "The project",
  "proj.notFoundBody2": " does not exist.",
  "proj.backToDashboard": "← Dashboard",
  "proj.scanning": "Scanning",
  "proj.scanningStep": "Scanning — {step}",
  "proj.scanFailed": "Scan failed",
  "proj.failedLastKnown": "the data shown is the last known state.",
  "proj.failedNoData": "this project has no data yet: the first scan did not finish.",
  "proj.unknownError": "unknown error",
  "proj.failedAfter": "Failed after {n} s",
  "proj.failedToday": "today at {time}",
  "proj.failedOn": "on {date} at {time}",
  "proj.retryRuns": "Retry runs the scan again.",
  "proj.retrying": "Retrying…",
  "proj.retryScan": "Retry scan",
  "proj.metricStockLines": "Lines (current stock)",
  "proj.metricCommitsWindow": "Commits · {window}",
  "proj.metricAddedWindow": "Added · {window}",
  "proj.metricDeletedWindow": "Deleted · {window}",
  "proj.metricDeltaLocWindow": "Δ LOC · {window}",
  "proj.noSnapshot": "No snapshot data available yet",
  "proj.sectionCommits": "Commits",
  "proj.sectionHistoryWindow": "History ({window})",
  "proj.headTotalLines": "Total Lines",
  "proj.roadmapProgress": "Roadmap — {pct}% ({done}/{total})",
  "proj.commitsWindowOne": "{n} commit · {window} · page {page}/{pages}",
  "proj.commitsWindowMany": "{n} commits · {window} · page {page}/{pages}",
  "proj.headFiles": "Files",
  "proj.noCommits": "No commits found for this period.",

  // cf — filtres de commits de la page détail
  "cf.placeholder": "Search commits...",

  // ------------------------------------------------------------------
  // errors — bannières, statuts refresh/export/scan
  // ------------------------------------------------------------------
  "err.unableCommits": "Unable to load commits",
  "err.unableAuthors": "Unable to load the author list.",
  "err.checkConnectionTail": ". Check your connection and try again.",
  "err.checkConnectionHint": "Check your connection and try again.",
  "err.unableDashboard": "Unable to load dashboard data",
  "err.unableSettings": "Unable to load settings",
  "err.unableProject": "Unable to load project",
  "err.refreshCancelled": "Refresh cancelled (page reloaded)",
  "err.refreshFailed": "Refresh failed: {message}",
  "err.refreshFailedHttp": "Refresh failed ({code}): {message}",
  "err.refreshTimedOut": "Refresh is still scanning in the background — live progress in Settings → Projects.",
  "err.scanFailedStatus": "Scan failed ({code}): {message}",
  "err.stoppedAfter": "stopped after {n} s",
  "err.stopped": "stopped",
  "err.notReached": "not reached",
  "err.firstScanFailed": "FIRST SCAN — FAILED",
  "err.firstScanLive": "FIRST SCAN — LIVE STEPS",
  "err.scanCreatedHint": "The project was created — it's already in Projects, marked failed. Retry runs the scan again; Close keeps it in the list.",
  "err.scanCloseAnytime": "You can close this dialog at any time — the scan keeps going and you'll find its progress in Projects.",
  "err.retryFailed": "Retry failed",
  "err.closeKeepWatching": "Close — keep watching in Projects",

  // chart — libellés des graphes de la page détail
  "chart.activity": "Activity",
  "chart.locTitle": "LoC +/−",
  "chart.codeVsTests": "Code vs Tests",
  "chart.commitsPerDay": "Commits/day",
  "chart.added": "Added",
  "chart.deleted": "Deleted",
  "chart.commits": "Commits",
  "chart.codeAdded": "Code added",
  "chart.testsAdded": "Tests added",
  "chart.ariaLoc": "Bar chart: lines added/deleted per day over the last {days} days — same data as the History table below",
  "chart.ariaCommits": "Line chart: commits per day over the last {days} days — same data as the History table below",
  "chart.failedToLoad": "Failed to load chart",
  "chart.noDataForPeriod": "No data for this period",
  "chart.noTestData": "No test data",
  "chart.ariaCodeTests": "Stacked bar chart: code vs tests added per day over the last {days} days",

  // ------------------------------------------------------------------
  // settings — nav + panes (Projects, GitHub, Storage, Import,
  // Advanced, Language, About)
  // ------------------------------------------------------------------
  "set.title": "Settings",
  "set.ariaPane": "Settings — {section}",
  "set.nav.projects": "Projects",
  "set.nav.github": "GitHub",
  "set.nav.storage": "Storage",
  "set.nav.advanced": "Advanced",
  "set.nav.language": "Language",
  "set.nav.about": "About",

  "set.projects.title": "Projects",
  "set.projects.sub": "Local folders and GitHub mirrors, scanned from the dashboard.",
  "set.projects.newProject": "New project",
  "set.projects.filterPlaceholder": "Filter projects…",
  "set.projects.filterAria": "Filter projects",
  "set.projects.emptyTitle": "No project yet.",
  "set.projects.emptySub": "Add a local folder or a GitHub repository — the first scan runs immediately.",
  "set.projects.noMatch": "No project matches “{filter}”.",
  "set.projects.chipLocal": "local",
  "set.projects.chipGithub": "github · {ref}",
  "set.projects.chipFailed": "failed",
  "set.projects.scanning": "Scanning",
  "set.projects.scanningStep": "Scanning — {step}",
  "set.projects.ariaActions": "Actions — {name}",
  "set.projects.editProject": "Edit project…",
  "set.projects.deleteEllipsis": "Delete…",
  "set.projects.hintIdle": "The dashboard scans these. Editing opens a dialog; deleting asks for confirmation.",
  "set.projects.hintFollow": "The dialog was closed — the scan keeps going, and this list keeps updating until it finishes.",
  "set.projects.mirrorTitle": "{source} — mirror: {path}",

  // gh — carte d'état GitHub (partagée par le pane et la modale)
  "gh.subChecking": "Connect the Nexus Katana GitHub App to scan private repositories. Read-only, revocable from GitHub at any time.",
  "gh.subFlow": "A short code appears in this card — enter it on {url}. Nothing opens automatically.",
  "gh.subNotInstalled": "The App must be installed on the account before its repositories become visible.",
  "gh.subConnected": "The list reflects the repositories where the Nexus Katana App is installed.",
  "gh.codeExpired": "This code expired — connect again.",
  "gh.authorizationDenied": "Authorization denied on github.com — nothing was stored.",
  "gh.deviceFlowError": "GitHub device flow error.",
  "gh.checking": "Checking connection…",
  "gh.readingKeyring": "Reading the keyring status…",
  "gh.waitingOnGithub": "Waiting for you on github.com",
  "gh.openPrefix": "Open",
  "gh.openSuffix": "and enter the code",
  "gh.waitingAuth": "Waiting for authorization — polling follows the interval sent by GitHub. The code expires in 15 minutes.",
  "gh.connectedAs": "connected · {login}",
  "gh.chipConnected": "connected",
  "gh.installPending": "installation pending",
  "gh.notInstalledBody": "You authorized the App, but it is not installed on any account yet — the repository list would be empty. Install it on yours (all repositories, or a selection). The App stays read-only:",
  "gh.install": "Install",
  "gh.checkAgain": "Check again",
  "gh.readOnlyThrough": "Read-only access through the installation",
  "gh.reposThroughOne": "{n} repository visible through the installation",
  "gh.reposThroughMany": "{n} repositories visible through the installation",
  "gh.connectedRoOpen": " — read-only (",
  "gh.connectedRoClose": "). ",
  "gh.connectedListNote": "The list reflects exactly what the installation can see: all repositories, or only the selected ones.",
  "gh.replace": "Replace",
  "gh.disconnect": "Disconnect",
  "gh.notConnected": "Not connected",
  "gh.publicWork": "Public repositories work without an account.",
  "gh.connect": "Connect",
  "gh.connecting": "Connecting…",
  "gh.sessionEnded": "Session ended",
  "gh.sessionEndedBody": "Your GitHub session expired, was revoked, or was issued by a previous app registration. The stored credentials were removed — connect again to continue.",
  "gh.copy": "Copy",
  "gh.copied": "Copied",
  "gh.copyFailed": "Copy failed",
  "gh.copiedStatus": "Code copied — paste it on {url}.",
  "gh.manageLink": "Settings → Installed GitHub Apps",
  "gh.legacyRemoved": "Your previous GitHub connection was removed — connect the Nexus Katana App again.",
  "gh.hintConnect1": "Connecting runs a device flow — a short code appears in this card, you enter it at ",
  "gh.hintConnect2": ". The App is then installed on your account (all repositories, or a selection) and can only ",
  "gh.readOnlyVerb": "read",
  "gh.hintConnect3": ": ",
  "gh.hintConnect4": " — no pushes, no issues, no webhooks.",
  "gh.hintFlow": "The link opens github.com in your browser. If you deny on github.com, the card returns to ",
  "gh.hintFlowTail": " with the refusal message — nothing was stored.",
  "gh.hintInstallFoot1": "Install opens github.com → ",
  "gh.hintInstallFoot2": ". Check again re-reads the installations from GitHub — no page reload.",
  "gh.hintManageFoot1": "Manage or remove the installation on github.com → ",
  "gh.hintManageFoot2": ". Removing it, or revoking the authorization, ends the session here — the card returns to ",
  "gh.hintManageFoot3": ".",
  "gh.docSummary": "How the GitHub mode works — what is downloaded and where",
  "gh.docIntro1": "Every scan of a GitHub project does this. The same explanation, with the paths and limits for your system, lives in ",
  "gh.docIntro2": " in the repository.",
  "gh.docCheckLabel": "1. Check",
  "gh.docCheckBody": " — git asks github.com for the repository's current commit id (sha). No code is downloaded at this step.",
  "gh.docSkipLabel": "2. Skip",
  "gh.docSkipBody": " — if the id is unchanged and today's numbers are already computed, the snapshot is rewritten from the local database: nothing is downloaded and nothing touches the network.",
  "gh.docCloneLabel": "3. Clone",
  "gh.docCloneBody": " — git downloads commits and directory trees into a private temporary folder (mode 0700, your user only). File contents are fetched only where the calculations need them.",
  "gh.docComputeLabel": "4. Compute",
  "gh.docComputeBody": " — line counts, README and roadmap text and commit statistics are computed locally, from the git objects. No number ever comes from an API.",
  "gh.docPurgeLabel": "5. Purge",
  "gh.docPurgeBody": " — the temporary folder is deleted: on success, on failure, and at the next start if the app was interrupted mid-scan.",
  "gh.docKeepLabel": "6. Keep (only if you asked)",
  "gh.docKeepBody1": " — with “Keep a local copy for offline scans” checked, the copy moves to ",
  "gh.docKeepBody2": ", counts against the storage quotas and appears in Storage with a Delete button.",
  "gh.docWhyLabel": "Why locally:",
  "gh.docWhyBody": " GitHub's API does not provide per-file line counts or per-day change counts. Computing every number from git objects is the only way to guarantee that a GitHub project and a local clone of the same commit show strictly identical numbers.",
  "gh.docKeepChangesLabel": "What “Keep a local copy” changes:",
  "gh.docKeepChangesBody": " unchecked (default), scans need the network and leave nothing behind. Checked, scans can run offline, at the price of one packed copy (a bare mirror) per repository, bounded by the quotas (2048 MB in total, 512 MB per repository, by default).",
  "gh.docDeletingLabel": "Deleting a kept copy:",
  "gh.docDeletingBody1": " Storage below → Delete on the mirror row; “Purge orphans” removes the copies no project uses any more; unchecking the box in “Edit project” deletes the copy immediately. The repository on GitHub is never touched. In a terminal, ",
  "gh.docDeletingBody2": " shows the same figures: ",
  "gh.docDeletingBody3": " and ",
  "gh.docDeletingBody4": " (never its value).",
  "gh.docFull1": "Full details: ",
  "gh.docFull2": " in the repository.",

  "set.storage.title": "Storage",
  "set.storage.sub": "Only kept mirrors take space. Ephemeral scans leave nothing behind.",
  "set.storage.purge": "Purge orphans",
  "set.storage.purging": "Purging…",
  "set.storage.usedTotal": "{size} used",
  "set.storage.mirrorsMetaOne": "{n} mirror · quota {quota} MB",
  "set.storage.mirrorsMetaMany": "{n} mirrors · quota {quota} MB",
  "set.storage.gaugeAria": "Storage used: {used} of {quota} MB quota",
  "set.storage.scansRunningOne": "{n} scan running",
  "set.storage.scansRunningMany": "{n} scans running",
  "set.storage.tmpPrefix": " · tmp ",
  "set.storage.tmpDirsOne": "{n} directory",
  "set.storage.tmpDirsMany": "{n} directories",
  "set.storage.tmpEmptyWord": "empty",
  "set.storage.tmpEmptyTail": " — nothing is left behind, even if the page was closed mid-scan",
  "set.storage.quotaHint1": "Quota read from ",
  "set.storage.quotaHint2": "; the bar is used / quota.",
  "set.storage.purgeReport": "Purged {tmp} temp dir(s) and {mirrors} orphan mirror(s) — {freed} freed.",
  "set.storage.ephemeral1": "GitHub scans run on an ephemeral copy: ",
  "set.storage.ephemeral2": " holds it during the scan only and is always purged. Mirrors below exist only for projects with “keep a local copy for offline scans” checked.",
  "set.storage.headMirror": "Mirror",
  "set.storage.headPath": "Path",
  "set.storage.headSize": "Size",
  "set.storage.headLastFetch": "Last fetch",
  "set.storage.headUsedBy": "Used by",
  "set.storage.headActions": "Actions",
  "set.storage.noMirrors": "No mirrors stored — ephemeral scans leave nothing behind.",
  "set.storage.orphan": "— (orphan)",

  "set.advanced.title": "Advanced",
  "set.advanced.sub": "Effective settings, exactly as the server applies them — read-only.",
  "set.advanced.headKey": "Key",
  "set.advanced.headValue": "Value",
  "set.advanced.hint": "No control here on purpose: this pane answers “what is the server actually using?”. Values are changed in the config, not by clicking.",

  "set.language.title": "Language",
  "set.language.sub": "Interface language — applied immediately, stored on this machine.",
  "set.language.field": "Language",
  "set.language.fieldAria": "Interface language",
  "set.language.help": "English is the source language. Français is fully translated; Deutsch, Español and Italiano are initial translations — flagged for review by a native speaker (fixing them never touches the code). On first launch the interface uses your browser's language when we support it, English otherwise.",

  "set.about.title": "About",
  "set.about.sub": "What this app is, which version you are running, and where its sources live.",
  "set.about.desc": "A local-first dashboard for your repositories: lines of code, tests and commit history, scanned on your machine.",
  "set.about.licence": "Licence",
  "set.about.licenseValue": "GPL-3.0-or-later",
  "set.about.repository": "Repository",
  "set.about.noteNewTab": "opens in a new tab",

  // ------------------------------------------------------------------
  // modals — modales projets (création, édition, suppression),
  // explorateur, viewer README, champs de formulaire
  // ------------------------------------------------------------------
  "modal.newProject": "New project",
  "modal.newProjectAria": "New project",
  "modal.scanInProgressAria": "New project — scan in progress",
  "modal.localFolder": "Local folder",
  "modal.github": "GitHub",
  "modal.ariaSource": "Project source",
  "modal.localPath": "Local path",
  "modal.browse": "Browse…",
  "modal.nameOptionalFolder": "Name — optional, defaults to the folder name",
  "modal.nameOptionalOwner": "Name — optional, defaults to owner/repo",
  "modal.dupPath": "Another project already uses this path — that's allowed (the legacy app could too), this will simply create a second project scanning the same repository.",
  "modal.moreOptionsLocal": "More options — test globs, roadmap, blacklist",
  "modal.moreOptionsGithub": "More options — name, offline mirror, test globs, roadmap, blacklist",
  "modal.keepMirror": "Keep a local mirror for offline scans",
  "modal.keepOfflineEdit": "Keep a local copy for offline scans — unchecking deletes the stored mirror now",
  "modal.serverChecks": "The server checks the path, then starts scanning — you can watch the progress here or in Projects. A duplicate path is allowed and creates a second project on the same repository.",
  "modal.yourRepos": "Your repositories",
  "modal.searchReposPlaceholder": "Search gateway, docs…",
  "modal.loadingRepos": "Loading your repositories…",
  "modal.reposOfOne": "{n} of {total} repository",
  "modal.reposOfMany": "{n} of {total} repositories",
  "modal.reposLoadedOne": "{n} repository loaded",
  "modal.reposLoadedMany": "{n} repositories loaded",
  "modal.noRepos": "No repository loaded.",
  "modal.noRepoMatch": "No repository matches the filter on the loaded page.",
  "modal.filterHint1": "Filter applies to the loaded page;",
  "modal.loadMore": "Load more",
  "modal.filterHint2": "asks the server for the next 100.",
  "modal.refOptional": "Ref — optional",
  "modal.defaultBranch": "default branch",
  "modal.addPublicByName": "Add a public repository by name…",
  "modal.backToRepos": "← My repositories",
  "modal.owner": "Owner",
  "modal.repository": "Repository",
  "modal.publicByHintPicker": "Public repositories need no account: the clone is anonymous and is deleted after the scan. This is the path for a repository you do not own.",
  "modal.publicByHintInstall": "Public repositories need no account — the clone is anonymous. Private ones require the App to be installed.",
  "modal.publicByHintConnect": "Public repositories need no account — the clone is anonymous. Private ones require connecting.",
  "modal.afterInstall": "After installing, Check again re-reads the installations — the repository picker appears here, in this dialog.",
  "modal.publicLegend": "or add a public repository by name",
  "modal.notConnectedTitle": "GitHub is not connected",
  "modal.notConnectedBody": "Connect to pick among your repositories, private ones included — read-only, no token to paste.",
  "modal.flowCodeHint": "A code will appear here — enter it on {url}, then pick a repository. Nothing opens automatically.",
  "modal.flowStep1": "1. Open ",
  "modal.flowStep2": " in your browser. 2. Enter the code:",
  "modal.adding": "Adding…",
  "modal.addNamed": "Add {repo}",
  "modal.addProject": "Add project",
  "modal.chipPrivate": "private",
  "modal.chipPublic": "public",
  "modal.editTitle": "Edit project",
  "modal.editPathFixed": " — the path itself is fixed; changed globs apply to the next scan.",
  "modal.editSameForm": "Same form as creation, same validations. Timezone is not editable — the server does not accept it here.",
  "modal.fieldName": "Name",
  "modal.colorOptional": "Dot colour — optional",
  "modal.deleteTitle": "Delete project",
  "modal.deleteBody1": "Delete ",
  "modal.deleteBody2": " and all its data? This removes the project with its snapshots, commits and scan history. The repository on disk is untouched.",
  "modal.deleteNamed": "Delete {name}",
  "modal.explorerAria": "Current folder",
  "modal.explorerNoSubfolder": "No subfolder here.",
  "modal.useThisFolder": "Use this folder",

  // form — champs et erreurs des formulaires projet (lib + modales)
  "form.testsGlobs": "Tests globs",
  "form.roadmapGlobs": "Roadmap globs",
  "form.blacklist": "Blacklist",
  "form.pathRequired": "A local repository path is required.",
  "form.githubUrl": "This looks like a GitHub URL — use the \"GitHub\" source selector below instead.",
  "form.globCharClasses": "character classes ([…]) are not supported (only * and **)",
  "form.globBraces": "brace alternation ({a,b}) is not supported (only * and **)",
  "form.globInvalid": "invalid glob \"{pattern}\": {error}",
  "form.ownerRequired": "An owner is required.",
  "form.repoRequired": "A repo is required.",
  "form.ownerStart": "The owner must start with an alphanumeric character.",
  "form.repoStart": "The repo must start with an alphanumeric character.",
  "form.ownerChars": "The owner contains invalid characters (allowed: a-z A-Z 0-9 . _ -).",
  "form.repoChars": "The repo contains invalid characters (allowed: a-z A-Z 0-9 . _ -).",
  "form.ownerDotDot": "The owner must not contain \"..\".",
  "form.repoDotDot": "The repo must not contain \"..\".",
  "form.refStart": "The ref must not start with \"-\" or \"/\".",
  "form.refChars": "The ref must not contain \"..\", \":\" or \"@\".",
  "form.refAllowed": "The ref contains invalid characters (allowed: a-z A-Z 0-9 . _ - / +).",

  // readme — viewer README (modale de lecture de documents)
  "readme.aria": "Documentation reader",
  "readme.prev": "Previous",
  "readme.next": "Next",
} as const;

/** Le type que chaque autre langue doit porter EXACTEMENT. */
export type Catalogue = { [K in keyof typeof en]: string };
