-- SPEC-004 — keep the legacy's duplicated commits ("commit duplicates"
-- mission): the legacy app does not deduplicate — `getAllFilteredCommits`
-- returns ALL commits whose `snapshotId` is in the window, so the same hash
-- can appear twice (attached to two snapshots of different days) and
-- `total` counts it twice. The `(project_id, hash)` PK dropped the second
-- row at import (`ON CONFLICT DO NOTHING`): 189 commits lost on the real
-- dump. 1:1 parity requires storing the rows as-is: the key becomes
-- `(project_id, hash, snapshot_day)`.
--
-- `snapshot_day` = day (`YYYY-MM-DD`) of the **original snapshot**:
-- - at legacy import, the day of the snapshot the commit is attached to
--   (`snapshotId` → `snapshots[].date`; nested shape without `snapshotId`:
--   the commit's day in the project timezone);
-- - at scan write, the rewritten day (`replace_commits_for_day`).
-- SQLite cannot modify a primary key: the table is rebuilt
-- (create/copy/drop/rename). For existing rows, `snapshot_day =
-- substr(date, 1, 10)` — the raw calendar day of the author date; scans
-- rewrite their day anyway with the exact day.
--
-- `commit_line_stats` references `commits(project_id, hash)`: that pair
-- stops being unique, the child table is rebuilt with the full parent key
-- — a single stats row per hash (same hash = same commit, the display does
-- not need to distinguish it by day), attached to one row of `commits` for
-- the cascade.

CREATE TABLE commits_new (
  project_id    INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  hash          TEXT NOT NULL,
  snapshot_day  TEXT NOT NULL,          -- day of the original snapshot (YYYY-MM-DD)
  date          TEXT NOT NULL,          -- author date, ISO 8601 with original offset
  message       TEXT NOT NULL,
  author        TEXT,                   -- legacy %an
  additions     INTEGER NOT NULL,
  deletions     INTEGER NOT NULL,
  files_changed INTEGER NOT NULL,       -- non-blacklisted files of the commit
  PRIMARY KEY (project_id, hash, snapshot_day)
);

INSERT INTO commits_new (project_id, hash, snapshot_day, date, message, author,
                         additions, deletions, files_changed)
SELECT project_id, hash, substr(date, 1, 10), date, message, author,
       additions, deletions, files_changed
FROM commits;

CREATE TABLE commit_line_stats_new (
  project_id    INTEGER NOT NULL,
  hash          TEXT NOT NULL,
  snapshot_day  TEXT NOT NULL,          -- referenced `commits` row (cascade)
  insertions    INTEGER NOT NULL,       -- legacy `insertions` (root = 0)
  deletions     INTEGER NOT NULL,       -- legacy `deletions` (root = 0)
  files_changed INTEGER NOT NULL,       -- legacy `files_changed` (root = 0)
  PRIMARY KEY (project_id, hash),
  FOREIGN KEY (project_id, hash, snapshot_day)
    REFERENCES commits_new(project_id, hash, snapshot_day) ON DELETE CASCADE
);

INSERT INTO commit_line_stats_new (project_id, hash, snapshot_day,
                                   insertions, deletions, files_changed)
SELECT s.project_id, s.hash, n.snapshot_day, s.insertions, s.deletions, s.files_changed
FROM commit_line_stats s
JOIN commits_new n ON n.project_id = s.project_id AND n.hash = s.hash;

DROP TABLE commit_line_stats;
DROP TABLE commits;
ALTER TABLE commits_new RENAME TO commits;
ALTER TABLE commit_line_stats_new RENAME TO commit_line_stats;

CREATE INDEX idx_commits_project_date ON commits(project_id, date);
CREATE INDEX idx_commits_project_snapshot_day ON commits(project_id, snapshot_day);
