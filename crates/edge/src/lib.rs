mod db;
mod github;

use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use detective_core::{RepositoryUrl, valid_sha};
use serde::Deserialize;
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use tower::ServiceExt;
use worker::{Context, Env, ScheduleContext, ScheduledEvent, event};

struct ApiError(StatusCode, &'static str, &'static str);

impl ApiError {
    fn bad(message: &'static str) -> Self {
        Self(StatusCode::BAD_REQUEST, "invalid_input", message)
    }
    fn missing(message: &'static str) -> Self {
        Self(StatusCode::NOT_FOUND, "not_found", message)
    }
    fn database() -> Self {
        Self(
            StatusCode::SERVICE_UNAVAILABLE,
            "database",
            "PostgreSQL no está disponible.",
        )
    }
    fn upstream() -> Self {
        Self(
            StatusCode::BAD_GATEWAY,
            "github",
            "GitHub no respondió correctamente.",
        )
    }
    fn limited() -> Self {
        Self(
            StatusCode::TOO_MANY_REQUESTS,
            "github_rate_limit",
            "GitHub ha limitado las solicitudes.",
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"code": self.1, "message": self.2}))).into_response()
    }
}

fn authorize(env: &Env, headers: &HeaderMap) -> Result<(), ApiError> {
    let expected = env
        .secret("ACCESS_TOKEN")
        .ok()
        .map(|token| token.to_string())
        .filter(|token| token.len() >= 24)
        .ok_or(ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "access_unconfigured",
            "Configura ACCESS_TOKEN en Cloudflare.",
        ))?;
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or("");
    if bool::from(expected.as_bytes().ct_eq(token.as_bytes())) {
        Ok(())
    } else {
        Err(ApiError(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "Introduce un token de acceso válido.",
        ))
    }
}

#[derive(Deserialize)]
struct Import {
    url: String,
}

#[derive(Default, Deserialize)]
struct Paging {
    page: Option<u32>,
    q: Option<String>,
}

impl Paging {
    fn page(&self) -> Result<u32, ApiError> {
        let page = self.page.unwrap_or(1);
        if (1..=1000).contains(&page) {
            Ok(page)
        } else {
            Err(ApiError::bad("Página fuera de rango."))
        }
    }
}

#[worker::send]
async fn ready(State(env): State<Env>) -> Result<Json<Value>, ApiError> {
    db::ready(&env).await?;
    Ok(Json(json!({"status": "ready"})))
}

#[worker::send]
async fn list(
    State(env): State<Env>,
    headers: HeaderMap,
    Query(paging): Query<Paging>,
) -> Result<impl IntoResponse, ApiError> {
    authorize(&env, &headers)?;
    Ok(Json(db::repositories(&env, paging.page()?).await?))
}

#[worker::send]
async fn import(
    State(env): State<Env>,
    headers: HeaderMap,
    Json(input): Json<Import>,
) -> Result<impl IntoResponse, ApiError> {
    authorize(&env, &headers)?;
    let repo = RepositoryUrl::parse(&input.url)
        .ok_or_else(|| ApiError::bad("Usa una URL HTTPS de un repositorio de GitHub."))?;
    let metadata = github::metadata(&env, &repo).await?;
    let canonical = RepositoryUrl::parse(&format!("https://github.com/{}", metadata.full_name))
        .ok_or_else(ApiError::upstream)?;
    let id = db::register(&env, &metadata, &canonical.owner, &canonical.name).await?;
    Ok((StatusCode::ACCEPTED, Json(db::repository(&env, id).await?)))
}

#[worker::send]
async fn repository(
    State(env): State<Env>,
    headers: HeaderMap,
    Path(id): Path<i32>,
) -> Result<impl IntoResponse, ApiError> {
    authorize(&env, &headers)?;
    Ok(Json(db::repository(&env, id).await?))
}

#[worker::send]
async fn sync(
    State(env): State<Env>,
    headers: HeaderMap,
    Path(id): Path<i32>,
) -> Result<impl IntoResponse, ApiError> {
    authorize(&env, &headers)?;
    db::requeue(&env, id).await?;
    Ok(StatusCode::ACCEPTED)
}

#[worker::send]
async fn timeline(
    State(env): State<Env>,
    headers: HeaderMap,
    Path(id): Path<i32>,
    Query(paging): Query<Paging>,
) -> Result<impl IntoResponse, ApiError> {
    authorize(&env, &headers)?;
    let search = paging.q.as_deref().unwrap_or_default();
    if search.len() > 200 {
        return Err(ApiError::bad("La búsqueda supera 200 bytes."));
    }
    Ok(Json(db::timeline(&env, id, paging.page()?, search).await?))
}

#[worker::send]
async fn detail(
    State(env): State<Env>,
    headers: HeaderMap,
    Path((id, sha)): Path<(i32, String)>,
    Query(paging): Query<Paging>,
) -> Result<impl IntoResponse, ApiError> {
    authorize(&env, &headers)?;
    if !valid_sha(&sha) {
        return Err(ApiError::bad(
            "El hash completo debe tener 40 caracteres hexadecimales.",
        ));
    }
    let sha = sha.to_ascii_lowercase();
    let (owner, name) = db::commit_repository(&env, id, &sha).await?;
    Ok(Json(
        github::detail(&env, &owner, &name, &sha, paging.page()?).await?,
    ))
}

#[derive(Deserialize)]
struct Analysis {
    path: String,
    terms: String,
}

#[worker::send]
async fn snapshot(
    State(env): State<Env>,
    headers: HeaderMap,
    Path(id): Path<i32>,
) -> Result<impl IntoResponse, ApiError> {
    authorize(&env, &headers)?;
    db::repository(&env, id).await?;
    Ok(Json(db::snapshot(&env, id).await?))
}

#[worker::send]
async fn analyze(
    State(env): State<Env>,
    headers: HeaderMap,
    Path(id): Path<i32>,
    Json(input): Json<Analysis>,
) -> Result<impl IntoResponse, ApiError> {
    authorize(&env, &headers)?;
    let path = input.path.trim();
    let terms = input.terms.trim();
    if path.len() > 400
        || terms.len() > 200
        || (path.is_empty() && terms.is_empty())
        || path.contains('\\')
        || path.chars().any(char::is_control)
        || (!path.is_empty()
            && path
                .split('/')
                .any(|segment| matches!(segment, "" | "." | "..")))
    {
        return Err(ApiError::bad(
            "Introduce una ruta relativa al repositorio o términos de búsqueda válidos.",
        ));
    }
    let repo = db::repository(&env, id).await?;
    let commits = db::snapshot(&env, id).await?;
    let touched = match commits.first() {
        Some(head) if !path.is_empty() => {
            github::touching(&env, &repo.owner, &repo.name, &head.sha, path).await?
        }
        _ => Default::default(),
    };
    Ok(Json(detective_core::suspects(
        commits, &touched, path, terms,
    )))
}

#[event(fetch)]
async fn fetch(
    request: worker::HttpRequest,
    env: Env,
    _: Context,
) -> worker::Result<axum::http::Response<Body>> {
    let app = Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route("/ready", get(ready))
        .route("/api/v1/repositories/{id}/snapshot", get(snapshot))
        .route("/api/v1/repositories/{id}/suspects", post(analyze))
        .route("/api/v1/repositories", get(list).post(import))
        .route("/api/v1/repositories/{id}", get(repository))
        .route("/api/v1/repositories/{id}/sync", post(sync))
        .route("/api/v1/repositories/{id}/commits", get(timeline))
        .route("/api/v1/repositories/{id}/commits/{sha}", get(detail))
        .fallback(|| async { ApiError::missing("Ruta desconocida.") })
        .layer(DefaultBodyLimit::max(1024))
        .with_state(env);
    let mut response = app.oneshot(request).await?;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse()?);
    Ok(response)
}

#[event(scheduled)]
async fn scheduled(_: ScheduledEvent, env: Env, _: ScheduleContext) {
    if let Err(error) = process_job(&env).await {
        worker::console_error!("Synchronization failed: {}", error.1);
    }
}

async fn process_job(env: &Env) -> Result<(), ApiError> {
    let Some(job) = db::claim(env).await? else {
        return Ok(());
    };
    let limit = env
        .var("MAX_IMPORT_COMMITS")
        .ok()
        .and_then(|value| value.to_string().parse::<u32>().ok())
        .unwrap_or(100)
        .clamp(1, 100);
    match github::history(env, &job.owner, &job.name, &job.default_branch, limit).await {
        Ok((commits, partial)) => db::finish(env, &job, commits, partial).await,
        Err(error) => db::fail(env, &job, &error).await,
    }
}
