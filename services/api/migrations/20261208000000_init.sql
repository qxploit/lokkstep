-- First migration: database-wide prerequisites.
--
-- pgvector stores embeddings for AI features (semantic search, similarity).
-- The local Docker image and the production database both ship the extension;
-- it only has to be enabled once per database.
CREATE EXTENSION IF NOT EXISTS vector;

-- Small key/value table for facts about the database itself (when it was
-- initialized, feature flags that must survive deploys...). Not for user data.
CREATE TABLE IF NOT EXISTS app_meta (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

INSERT INTO app_meta (key, value)
VALUES ('initialized_at', now()::text)
ON CONFLICT (key) DO NOTHING;
