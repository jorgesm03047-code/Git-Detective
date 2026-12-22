use detective_core::{Commit, Repository, Timeline};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio_postgres::types::{ToSql, Type};
use tokio_postgres::{Row, config::SslMode};
use worker::{Env, SecureTransport, Socket, postgres_tls::PassthroughTls};

use crate::ApiError;

type Param<'a> = (&'a (dyn ToSql + Sync), Type);

async fn query(env: &Env, statement: &str, params: &[Param<'_>]) -> Result<Vec<Row>, ApiError> {
    let drive = env.hyperdrive("DB").map_err(|_| ApiError::database())?;
    let config: tokio_postgres::Config = drive
        .connection_string()
        .parse()
        .map_err(|_| ApiError::database())?;
    let transport = if config.get_ssl_mode() == SslMode::Disable {
        SecureTransport::Off
    } else {
        SecureTransport::StartTls
    };
    let socket = Socket::builder()
        .secure_transport(transport)
        .connect(drive.host(), drive.port())
        .map_err(|_| ApiError::database())?;
    let (client, connection) = config
        .connect_raw(socket, PassthroughTls)
        .await
        .map_err(|_| ApiError::database())?;
    wasm_bindgen_futures::spawn_local(async move {
        if connection.await.is_err() {
            worker::console_error!("PostgreSQL connection failed");
        }
    });
    client
        .query_typed(statement, params)
        .await
        .map_err(|error| {
            worker::console_error!(
                "PostgreSQL query failed, SQLSTATE={}",
                error.code().map_or("unknown", |code| code.code())
            );
            ApiError::database()
        })
}

fn decode<T: DeserializeOwned>(row: Row) -> Result<T, ApiError> {
    let json = row
        .try_get::<_, serde_json::Value>(0)
        .map_err(|_| ApiError::database())?;
    serde_json::from_value(json).map_err(|_| ApiError::database())
}

const REPOSITORY_FIELDS: &str = "r.id, r.owner, r.name, r.description, r.default_branch,
    r.status, r.error, r.partial, r.synced_at, count(c.sha) AS commit_count,
    count(DISTINCT c.author) AS author_count";

pub async fn ready(env: &Env) -> Result<(), ApiError> {
    query(
        env,
        "SELECT (SELECT id FROM repositories LIMIT 1),
                       (SELECT sha FROM commits LIMIT 1)",
        &[],
    )
    .await
    .map(|_| ())
}

pub async fn repository(env: &Env, id: i32) -> Result<Repository, ApiError> {
    let statement = format!(
        "SELECT to_jsonb(summary) FROM (
        SELECT {REPOSITORY_FIELDS} FROM repositories r
        LEFT JOIN commits c ON c.repository_id = r.id
        WHERE r.id = $1 GROUP BY r.id) summary"
    );
    query(env, &statement, &[(&id, Type::INT4)])
        .await?
        .into_iter()
        .next()
        .map(decode)
        .transpose()?
        .ok_or_else(|| ApiError::missing("No existe ese repositorio."))
}

pub async fn repositories(env: &Env, page: u32) -> Result<Vec<Repository>, ApiError> {
    let offset = i64::from(page - 1) * 20;
    let statement = format!("SELECT to_jsonb(summary) FROM (
        SELECT {REPOSITORY_FIELDS} FROM
        (SELECT * FROM repositories ORDER BY id DESC LIMIT 20 OFFSET $1) r
        LEFT JOIN commits c ON c.repository_id = r.id
        GROUP BY r.id, r.owner, r.name, r.description, r.default_branch, r.status, r.error, r.partial, r.synced_at
        ORDER BY r.id DESC) summary");
    query(env, &statement, &[(&offset, Type::INT8)])
        .await?
        .into_iter()
        .map(decode)
        .collect()
}

pub async fn register(
    env: &Env,
    repo: &crate::github::Metadata,
    owner: &str,
    name: &str,
) -> Result<i32, ApiError> {
    let rows = query(env, "INSERT INTO repositories (github_id, owner, name, description, default_branch)
        VALUES ($1, $2, $3, $4, $5)
        ON CONFLICT (github_id) DO UPDATE SET owner = EXCLUDED.owner, name = EXCLUDED.name,
            description = EXCLUDED.description, default_branch = EXCLUDED.default_branch,
            generation = repositories.generation + (repositories.default_branch <> EXCLUDED.default_branch)::int,
            attempts = CASE WHEN repositories.default_branch <> EXCLUDED.default_branch THEN 0 ELSE repositories.attempts END,
            status = CASE WHEN repositories.default_branch <> EXCLUDED.default_branch THEN 'queued' ELSE repositories.status END,
            next_attempt_at = CASE WHEN repositories.default_branch <> EXCLUDED.default_branch THEN now() ELSE repositories.next_attempt_at END
        RETURNING id", &[
        (&repo.id, Type::INT8), (&owner, Type::TEXT), (&name, Type::TEXT),
        (&repo.description, Type::TEXT), (&repo.default_branch, Type::TEXT),
    ]).await?;
    rows.first()
        .and_then(|row| row.try_get(0).ok())
        .ok_or_else(ApiError::database)
}

pub async fn requeue(env: &Env, id: i32) -> Result<(), ApiError> {
    let rows = query(
        env,
        "UPDATE repositories SET status = 'queued', error = NULL,
        next_attempt_at = now(), attempts = 0 WHERE id = $1 AND status IN ('ready','failed')
        RETURNING id",
        &[(&id, Type::INT4)],
    )
    .await?;
    if rows.is_empty() {
        return Err(ApiError(
            axum::http::StatusCode::CONFLICT,
            "sync_unavailable",
            "El repositorio no existe o ya tiene una sincronización pendiente.",
        ));
    }
    Ok(())
}

pub async fn timeline(env: &Env, id: i32, page: u32, search: &str) -> Result<Timeline, ApiError> {
    let offset = i64::from(page - 1) * 20;
    let rows = query(env, "SELECT jsonb_build_object('commits', COALESCE((
        SELECT jsonb_agg(to_jsonb(c) - 'position' ORDER BY c.position, c.sha)
        FROM (SELECT sha, message, author, authored_at, parents, position
              FROM commits WHERE repository_id = $1 AND ($2 = '' OR strpos(lower(message), lower($2)) > 0
              OR strpos(lower(coalesce(author, '')), lower($2)) > 0 OR strpos(sha, lower($2)) = 1)
              ORDER BY position, sha LIMIT 21 OFFSET $3) c), '[]'::jsonb))
        FROM repositories WHERE id = $1", &[(&id, Type::INT4), (&search, Type::TEXT), (&offset, Type::INT8)]).await?;
    #[derive(Deserialize)]
    struct Rows {
        commits: Vec<Commit>,
    }
    let rows: Rows = rows
        .into_iter()
        .next()
        .ok_or_else(|| ApiError::missing("No existe ese repositorio."))
        .and_then(decode)?;
    let mut commits = rows.commits;
    let has_next = commits.len() > 20;
    commits.truncate(20);
    Ok(Timeline { commits, has_next })
}

pub async fn commit_repository(
    env: &Env,
    id: i32,
    sha: &str,
) -> Result<(String, String), ApiError> {
    let rows = query(
        env,
        "SELECT r.owner, r.name FROM repositories r JOIN commits c
        ON c.repository_id = r.id WHERE r.id = $1 AND c.sha = $2",
        &[(&id, Type::INT4), (&sha, Type::TEXT)],
    )
    .await?;
    let row = rows
        .first()
        .ok_or_else(|| ApiError::missing("El commit no está en el historial importado."))?;
    Ok((row.get(0), row.get(1)))
}

#[derive(Deserialize)]
pub struct Job {
    pub id: i32,
    pub owner: String,
    pub name: String,
    pub default_branch: String,
    pub generation: i32,
    pub attempts: i32,
}

pub async fn claim(env: &Env) -> Result<Option<Job>, ApiError> {
    query(env, "WITH expired AS (
        UPDATE repositories SET status = 'failed', error = 'Se agotaron los intentos.', next_attempt_at = NULL
        WHERE status = 'running' AND attempts >= 3 AND next_attempt_at <= now()
    ), claimed AS (
        UPDATE repositories SET status = 'running', attempts = attempts + 1,
            generation = generation + 1, next_attempt_at = now() + interval '3 minutes'
        WHERE id = (SELECT id FROM repositories WHERE status IN ('queued','running')
            AND attempts < 3 AND next_attempt_at <= now() ORDER BY next_attempt_at, id LIMIT 1
            FOR UPDATE SKIP LOCKED)
        RETURNING id, owner, name, default_branch, generation, attempts
    ) SELECT to_jsonb(claimed) FROM claimed", &[]).await?.into_iter().next().map(decode).transpose()
}

pub async fn finish(
    env: &Env,
    job: &Job,
    commits: Vec<Commit>,
    partial: bool,
) -> Result<(), ApiError> {
    #[derive(Serialize)]
    struct Positioned {
        #[serde(flatten)]
        commit: Commit,
        position: usize,
    }
    let data = serde_json::to_value(
        commits
            .into_iter()
            .enumerate()
            .map(|(position, commit)| Positioned { commit, position })
            .collect::<Vec<_>>(),
    )
    .map_err(|_| ApiError::database())?;
    query(env, "WITH job AS (
        UPDATE repositories SET status = 'ready', partial = $3, synced_at = now(), error = NULL,
            next_attempt_at = NULL WHERE id = $1 AND generation = $2 AND status = 'running' RETURNING id
    ), incoming AS MATERIALIZED (
        SELECT * FROM jsonb_to_recordset($4) AS x(sha text, message text, author text,
            authored_at timestamptz, parents jsonb, position integer)
    ), saved AS (
        INSERT INTO commits (repository_id, sha, message, author, authored_at, parents, position)
        SELECT job.id, i.sha, i.message, i.author, i.authored_at, i.parents, i.position FROM job CROSS JOIN incoming i
        ON CONFLICT (repository_id, sha) DO UPDATE SET message = EXCLUDED.message,
        author = EXCLUDED.author, authored_at = EXCLUDED.authored_at, parents = EXCLUDED.parents,
        position = EXCLUDED.position
    ) DELETE FROM commits c USING job WHERE c.repository_id = job.id
        AND NOT EXISTS (SELECT 1 FROM incoming i WHERE i.sha = c.sha)",
        &[(&job.id, Type::INT4), (&job.generation, Type::INT4), (&partial, Type::BOOL), (&data, Type::JSONB)]).await?;
    Ok(())
}

pub async fn fail(env: &Env, job: &Job, error: &ApiError) -> Result<(), ApiError> {
    let retry = job.attempts < 3 && (error.0.is_server_error() || error.0.as_u16() == 429);
    let minutes = if error.0.as_u16() == 429 {
        60
    } else {
        job.attempts * 2
    };
    query(
        env,
        "UPDATE repositories SET error = $3, status = CASE WHEN $4 THEN 'queued' ELSE 'failed' END,
        next_attempt_at = CASE WHEN $4 THEN now() + make_interval(mins => $5) ELSE NULL END
        WHERE id = $1 AND generation = $2 AND status = 'running'",
        &[
            (&job.id, Type::INT4),
            (&job.generation, Type::INT4),
            (&error.2, Type::TEXT),
            (&retry, Type::BOOL),
            (&minutes, Type::INT4),
        ],
    )
    .await?;
    Ok(())
}

pub async fn snapshot(env: &Env, id: i32) -> Result<Vec<Commit>, ApiError> {
    query(
        env,
        "SELECT to_jsonb(c) - 'repository_id' - 'position' FROM commits c
        WHERE repository_id = $1 ORDER BY position, sha LIMIT 100",
        &[(&id, Type::INT4)],
    )
    .await?
    .into_iter()
    .map(decode)
    .collect()
}
