-- SPEC-014 — opt-in persistence of the GitHub cache (`keep_offline`).
--
-- SPEC-008 created a persistent mirror for every GitHub project;
-- SPEC-014 turns it into an EXPLICIT choice, project by project, revocable
-- at any time (the copy is deleted). Default 0 (false): the ephemeral copy
-- leaves nothing on disk.
--
-- Strictly additive addition (0001 policy: forward-only, new column, no
-- existing column modified) — `NOT NULL DEFAULT 0`: all existing projects
-- (and non-GitHub projects) stay in ephemeral mode without rewrite.

ALTER TABLE projects ADD COLUMN keep_offline INTEGER NOT NULL DEFAULT 0;
