BEGIN;

CREATE TABLE repositories (
    id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    github_id bigint UNIQUE NOT NULL,
    owner text NOT NULL,
    name text NOT NULL,
    description text,
    default_branch text NOT NULL,
    status text NOT NULL DEFAULT 'queued' CHECK (status IN ('queued', 'running', 'ready', 'failed')),
    error text,
    partial boolean NOT NULL DEFAULT false,
    synced_at timestamptz,
    next_attempt_at timestamptz DEFAULT now(),
    attempts integer NOT NULL DEFAULT 0,
    generation integer NOT NULL DEFAULT 0,
    UNIQUE (owner, name)
);

CREATE INDEX repositories_due ON repositories (next_attempt_at, id)
    WHERE status IN ('queued', 'running');

CREATE TABLE commits (
    repository_id integer NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    sha text NOT NULL CHECK (sha ~ '^[0-9a-f]{40}$'),
    message text NOT NULL,
    author text,
    authored_at timestamptz,
    parents jsonb NOT NULL,
    position integer NOT NULL CHECK (position >= 0),
    PRIMARY KEY (repository_id, sha)
);

CREATE INDEX commits_timeline ON commits (repository_id, position, sha);

COMMIT;
