-- Phase 2: user datasets (one table each in schema userdata), registry and edit history.
CREATE SCHEMA IF NOT EXISTS userdata;

CREATE TABLE solvor_datasets (
    id         TEXT PRIMARY KEY,
    owner_id   TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
    record     JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX solvor_datasets_owner ON solvor_datasets (owner_id, project_id);

CREATE TABLE solvor_edits (
    seq        BIGSERIAL PRIMARY KEY,
    dataset    TEXT NOT NULL,
    revision   BIGINT NOT NULL,
    label      TEXT NOT NULL,
    state      TEXT NOT NULL,
    patch      JSONB NOT NULL,
    features   BIGINT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX solvor_edits_dataset ON solvor_edits (dataset, seq);

-- Uploaded and imported rasters (COG files in the content-addressed data directory).
CREATE TABLE solvor_blobs (
    sha256     TEXT PRIMARY KEY,
    bytes      BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Service sources: refresh state is kept apart from the dataset so a failing upstream never
-- replaces the last verified snapshot.
CREATE TABLE solvor_refresh_log (
    id         BIGSERIAL PRIMARY KEY,
    dataset    TEXT NOT NULL,
    owner_id   TEXT NOT NULL,
    at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    outcome    TEXT NOT NULL,
    detail     JSONB NOT NULL
);
CREATE INDEX solvor_refresh_log_dataset ON solvor_refresh_log (dataset, at DESC);

-- Offline packages built for download (files live in the content-addressed package store).
CREATE TABLE solvor_packages (
    token      TEXT PRIMARY KEY,
    owner_id   TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
    manifest   JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX solvor_packages_owner ON solvor_packages (owner_id, created_at DESC);
