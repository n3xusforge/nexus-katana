-- SPEC-023 — async project addition: two vocabulary widenings and a
-- restore column.
--
-- 1. `projects.status` gains `'running'`: the HYDRATION channel — any page
--    loaded mid-scan sees the "in progress" row without SSE replay
--    (SPEC-023 §1 contract). SQLite cannot modify a CHECK constraint:
--    table rebuild (row-by-row copy, otherwise identical schema, including
--    0005's keep_offline column).
-- 2. `scan_runs.status` gains `'cancelled'`: an interrupted run (server
--    stopped during a job, orphan run at boot) is closed `'cancelled'` —
--    NEVER `'running'` ever again (SPEC-023 §4 contract).
-- 3. `scan_runs.prev_project_status`: the project state captured at run
--    open. A cancelled scan RESTORES that state (never degrade a previous
--    `ok`); `NULL` = first indexing (no known state) → the project moves to
--    a cancel-specific error.

CREATE TABLE projects_new (
  id            INTEGER PRIMARY KEY,
  legacy_id     TEXT UNIQUE,
  name          TEXT NOT NULL,
  path          TEXT NOT NULL,
  source_kind   TEXT NOT NULL CHECK (source_kind IN ('local','github')),
  github_owner  TEXT,
  github_repo   TEXT,
  github_ref    TEXT,
  tests_globs   TEXT NOT NULL,
  blacklist     TEXT NOT NULL,
  roadmap_globs TEXT NOT NULL,
  color         TEXT,
  timezone      TEXT NOT NULL DEFAULT 'Europe/Paris',
  status        TEXT NOT NULL DEFAULT 'ok' CHECK (status IN ('ok','running','error')),
  error         TEXT,
  imported_until TEXT,
  created_at    TEXT NOT NULL,
  updated_at    TEXT NOT NULL,
  keep_offline  INTEGER NOT NULL DEFAULT 0
);

INSERT INTO projects_new
  (id, legacy_id, name, path, source_kind, github_owner, github_repo, github_ref,
   tests_globs, blacklist, roadmap_globs, color, timezone, status, error,
   imported_until, created_at, updated_at, keep_offline)
SELECT
  id, legacy_id, name, path, source_kind, github_owner, github_repo, github_ref,
  tests_globs, blacklist, roadmap_globs, color, timezone, status, error,
  imported_until, created_at, updated_at, keep_offline
FROM projects;

DROP TABLE projects;
ALTER TABLE projects_new RENAME TO projects;

CREATE TABLE scan_runs_new (
  id         INTEGER PRIMARY KEY,
  project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  kind       TEXT NOT NULL CHECK (kind IN ('cold','warm','incremental-log')),
  started_at TEXT NOT NULL,
  finished_at TEXT,
  status     TEXT NOT NULL CHECK (status IN ('running','ok','error','cancelled')),
  error      TEXT,
  warnings   TEXT,
  duration_ms INTEGER,
  head_sha   TEXT,
  prev_project_status TEXT CHECK (prev_project_status IS NULL OR prev_project_status IN ('ok','error'))
);

INSERT INTO scan_runs_new
  (id, project_id, kind, started_at, finished_at, status, error, warnings,
   duration_ms, head_sha)
SELECT
  id, project_id, kind, started_at, finished_at, status, error, warnings,
  duration_ms, head_sha
FROM scan_runs;

DROP TABLE scan_runs;
ALTER TABLE scan_runs_new RENAME TO scan_runs;

-- The `commits` index survives (table not rebuilt); the `scan_runs` one
-- goes away with the DROPped table — it is recreated here identically.
CREATE INDEX idx_scan_runs_project ON scan_runs(project_id, started_at);
