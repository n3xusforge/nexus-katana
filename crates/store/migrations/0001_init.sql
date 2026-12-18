-- SPEC-004 — SQLite persistence & legacy import — initial schema (0001).
-- Forward-only: this file must no longer be edited once applied;
-- any evolution = new 000N_*.sql file (sqlx checksum).

CREATE TABLE projects (
  id            INTEGER PRIMARY KEY,
  legacy_id     TEXT UNIQUE,             -- id in the legacy reporter (import)
  name          TEXT NOT NULL,
  path          TEXT NOT NULL,           -- absolute local path (local source)
  source_kind   TEXT NOT NULL CHECK (source_kind IN ('local','github')),
  github_owner  TEXT,
  github_repo   TEXT,
  github_ref    TEXT,                    -- branch / tag / sha (github source)
  tests_globs   TEXT NOT NULL,           -- JSON array
  blacklist     TEXT NOT NULL,           -- JSON array
  roadmap_globs TEXT NOT NULL,           -- JSON array
  color         TEXT,                    -- rail color (legacy import)
  timezone      TEXT NOT NULL DEFAULT 'Europe/Paris', -- IANA; inherits legacy SNAPSHOT_TIMEZONE
  status        TEXT NOT NULL DEFAULT 'ok' CHECK (status IN ('ok','error')),
  error         TEXT,
  imported_until TEXT,                   -- day of the last imported snapshot (YYYY-MM-DD)
  created_at    TEXT NOT NULL,
  updated_at    TEXT NOT NULL
);

CREATE TABLE snapshots (
  project_id   INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  date         TEXT NOT NULL,           -- YYYY-MM-DD in the project timezone (see tz)
  tz           TEXT NOT NULL,           -- IANA; an imported snapshot keeps its origin timezone
  total_lines  INTEGER NOT NULL,        -- legacy totalLines
  code         INTEGER NOT NULL,        -- legacy codeLines
  tests        INTEGER NOT NULL,        -- legacy testLines
  added        INTEGER NOT NULL,        -- legacy added    (window flow, tests included)
  deleted      INTEGER NOT NULL,        -- legacy deleted
  test_added   INTEGER NOT NULL,        -- legacy testAdded
  test_deleted INTEGER NOT NULL,        -- legacy testDeleted
  test_commits INTEGER NOT NULL,        -- legacy testCommits
  commits      INTEGER NOT NULL,        -- legacy commitCount
  head_hash    TEXT,                    -- legacy headHash
  created_at   TEXT NOT NULL,           -- legacy createdAt (RFC 3339)
  UNIQUE(project_id, date)
);

CREATE TABLE commits (
  project_id    INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  hash          TEXT NOT NULL,
  date          TEXT NOT NULL,          -- author date, ISO 8601 with original offset
  message       TEXT NOT NULL,
  author        TEXT,                   -- legacy %an
  additions     INTEGER NOT NULL,
  deletions     INTEGER NOT NULL,
  files_changed INTEGER NOT NULL,       -- non-blacklisted files of the commit
  PRIMARY KEY (project_id, hash)
);

CREATE TABLE file_index (                -- incremental scan cache (SPEC-003)
  project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  path       TEXT NOT NULL,
  size       INTEGER NOT NULL,
  mtime      INTEGER NOT NULL,
  lines      INTEGER NOT NULL,
  is_test    INTEGER NOT NULL,           -- 0/1 at the time of the last scan
  PRIMARY KEY (project_id, path)
);

CREATE TABLE scan_runs (
  id         INTEGER PRIMARY KEY,
  project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  kind       TEXT NOT NULL CHECK (kind IN ('cold','warm','incremental-log')),
  started_at TEXT NOT NULL,
  finished_at TEXT,
  status     TEXT NOT NULL CHECK (status IN ('running','ok','error')),
  error      TEXT,
  warnings   TEXT,                       -- JSON array
  duration_ms INTEGER
);

CREATE TABLE settings (
  key   TEXT PRIMARY KEY,                -- e.g. mirror_quota_mb, github_api_base
  value TEXT NOT NULL                    -- JSON
);

CREATE INDEX idx_commits_project_date ON commits(project_id, date);
CREATE INDEX idx_scan_runs_project    ON scan_runs(project_id, started_at);
