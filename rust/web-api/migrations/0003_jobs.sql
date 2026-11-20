-- Phase 3: analysis jobs, chains and saved recipes (decision 0018).
-- Workers claim queued jobs with a short row lock (FOR UPDATE SKIP LOCKED) and hold an expiring
-- lease; heartbeats extend it outside the claim transaction and every later write is fenced by
-- the lease token.

CREATE TABLE job_chains (
    id           TEXT PRIMARY KEY,
    owner_id     TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    project_id   TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    max_parallel INTEGER NOT NULL DEFAULT 1,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE jobs (
    id            TEXT PRIMARY KEY,
    owner_id      TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    project_id    TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    chain_id      TEXT REFERENCES job_chains(id) ON DELETE CASCADE,
    step          INTEGER,
    depends_on    TEXT[] NOT NULL DEFAULT '{}',
    class         TEXT NOT NULL CHECK (class IN ('interactive', 'slow')),
    state         TEXT NOT NULL CHECK (state IN ('queued', 'running', 'cancel_requested', 'cancelled', 'failed', 'succeeded')),
    spec          JSONB NOT NULL,
    progress      JSONB NOT NULL DEFAULT '{}',
    error         JSONB,
    result        JSONB,
    generation    INTEGER NOT NULL DEFAULT 1,
    attempts      INTEGER NOT NULL DEFAULT 0,
    lease_token   TEXT,
    lease_expires TIMESTAMPTZ,
    worker        TEXT,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    started_at    TIMESTAMPTZ,
    finished_at   TIMESTAMPTZ,
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX jobs_queue ON jobs (state, class, created_at);
CREATE INDEX jobs_project ON jobs (owner_id, project_id, created_at DESC);
CREATE INDEX jobs_chain ON jobs (chain_id, step);
CREATE INDEX jobs_lease ON jobs (lease_expires) WHERE state IN ('running', 'cancel_requested');

CREATE TABLE job_recipes (
    id         TEXT PRIMARY KEY,
    owner_id   TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    definition JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX job_recipes_project ON job_recipes (owner_id, project_id);
