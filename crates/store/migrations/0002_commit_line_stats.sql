-- SPEC-005 — "commit line" figures of the legacy API (golden master parity,
-- SPEC-002): the legacy app displayed, per commit, the RAW `git diff
-- --shortstat hash^..hash` (no blacklist filter, binaries counted as files,
-- root commit without parent → 0/0/0), while the `additions`/`deletions`/
-- `files_changed` columns of `commits` carry the numstat sum AFTER blacklist
-- (SPEC-003/004 semantics, dashboard flow). Both series therefore coexist:
-- this table adds the display figures without touching the existing
-- semantics.
--
-- Strictly additive addition (SPEC-005 mission): new table, no existing
-- column or row modified. A project's rows are deleted by cascade when its
-- commits are (`ON DELETE CASCADE` on the composite PK of `commits`) and
-- when the project is (cascade `projects → commits → commit_line_stats`).
--
-- For a commit imported from the legacy (SPEC-004), the table has no row:
-- the API falls back to the commit's `additions`/`deletions`/`files_changed`
-- columns, which already carry the legacy reporter figures (COALESCE
-- query-side).

CREATE TABLE commit_line_stats (
  project_id    INTEGER NOT NULL,
  hash          TEXT NOT NULL,
  insertions    INTEGER NOT NULL,      -- legacy `insertions` (root = 0)
  deletions     INTEGER NOT NULL,      -- legacy `deletions` (root = 0)
  files_changed INTEGER NOT NULL,      -- legacy `files_changed` (root = 0)
  PRIMARY KEY (project_id, hash),
  FOREIGN KEY (project_id, hash)
    REFERENCES commits(project_id, hash) ON DELETE CASCADE
);
