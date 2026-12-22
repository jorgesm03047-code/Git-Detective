use axum::http::StatusCode;
use detective_core::{ChangedFile, Commit, CommitDetail, RepositoryUrl, valid_sha};
use futures_util::StreamExt;
use serde::{Deserialize, de::DeserializeOwned};
use worker::{AbortController, Delay, Env, Fetch, Request, RequestInit, RequestRedirect};

use crate::ApiError;

const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Deserialize)]
pub struct Metadata {
    pub id: i64,
    pub full_name: String,
    pub description: Option<String>,
    pub default_branch: String,
    pub private: bool,
    pub visibility: String,
}

#[derive(Deserialize)]
pub struct GitHubCommit {
    sha: String,
    commit: GitData,
    parents: Vec<Parent>,
}

#[derive(Deserialize)]
struct GitData {
    message: String,
    author: Option<Author>,
}

#[derive(Deserialize)]
struct Author {
    name: Option<String>,
    date: Option<String>,
}

#[derive(Deserialize)]
struct Parent {
    sha: String,
}

impl GitHubCommit {
    fn normalize(self) -> Commit {
        let (author, authored_at) = self
            .commit
            .author
            .map(|author| (author.name, author.date))
            .unwrap_or_default();
        Commit {
            sha: self.sha,
            message: self.commit.message,
            author,
            authored_at,
            parents: self.parents.into_iter().map(|parent| parent.sha).collect(),
        }
    }
}

pub async fn metadata(env: &Env, repo: &RepositoryUrl) -> Result<Metadata, ApiError> {
    let path = format!("/repos/{}/{}", repo.owner, repo.name);
    let (meta, _): (Metadata, _) = get(env, &path).await?;
    if meta.private || meta.visibility != "public" {
        return Err(ApiError::missing(
            "Solo se pueden importar repositorios públicos.",
        ));
    }
    Ok(meta)
}

pub async fn history(
    env: &Env,
    owner: &str,
    name: &str,
    branch: &str,
    limit: u32,
) -> Result<(Vec<Commit>, bool), ApiError> {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("sha", branch)
        .append_pair("per_page", &limit.to_string())
        .finish();
    let path = format!("/repos/{owner}/{name}/commits?{query}");
    match get::<Vec<GitHubCommit>>(env, &path).await {
        Ok((commits, partial)) => {
            if commits.iter().any(|commit| !valid_sha(&commit.sha)) {
                return Err(ApiError::upstream());
            }
            Ok((
                commits.into_iter().map(GitHubCommit::normalize).collect(),
                partial,
            ))
        }
        Err(error) if error.1 == "empty_repository" => Ok((Vec::new(), false)),
        Err(error) => Err(error),
    }
}

#[derive(Deserialize)]
struct GitHubDetail {
    #[serde(flatten)]
    commit: GitHubCommit,
    files: Vec<ChangedFile>,
}

pub async fn detail(
    env: &Env,
    owner: &str,
    name: &str,
    sha: &str,
    page: u32,
) -> Result<CommitDetail, ApiError> {
    let path = format!("/repos/{owner}/{name}/commits/{sha}?per_page=20&page={page}");
    let (data, partial): (GitHubDetail, _) = get(env, &path).await?;
    Ok(CommitDetail {
        commit: data.commit.normalize(),
        files: data.files,
        partial,
    })
}

async fn get<T: DeserializeOwned>(env: &Env, path: &str) -> Result<(T, bool), ApiError> {
    let mut request = Request::new_with_init(
        &format!("https://api.github.com{path}"),
        RequestInit::new().with_redirect(RequestRedirect::Manual),
    )
    .map_err(|_| ApiError::upstream())?;
    let headers = request.headers_mut().map_err(|_| ApiError::upstream())?;
    headers
        .set("User-Agent", "Git-Detective")
        .map_err(|_| ApiError::upstream())?;
    headers
        .set("Accept", "application/vnd.github+json")
        .map_err(|_| ApiError::upstream())?;
    if let Ok(token) = env.secret("GITHUB_TOKEN") {
        let token = token.to_string();
        if !token.is_empty() {
            headers
                .set("Authorization", &format!("Bearer {token}"))
                .map_err(|_| ApiError::upstream())?;
        }
    }
    let controller = AbortController::default();
    let signal = controller.signal();
    let response = async {
        let mut response = Fetch::Request(request)
            .send_with_signal(&signal)
            .await
            .map_err(|_| ApiError::upstream())?;
        let status = response.status_code();
        let rate_limited = response
            .headers()
            .get("x-ratelimit-remaining")
            .ok()
            .flatten()
            .as_deref()
            == Some("0")
            || response.headers().has("retry-after").unwrap_or(false);
        match status {
            200 => {}
            404 => return Err(ApiError::missing("GitHub no encuentra el recurso público.")),
            409 => {
                return Err(ApiError(
                    StatusCode::CONFLICT,
                    "empty_repository",
                    "El repositorio está vacío.",
                ));
            }
            429 => return Err(ApiError::limited()),
            403 if rate_limited => return Err(ApiError::limited()),
            _ => return Err(ApiError::upstream()),
        }
        let partial = response
            .headers()
            .get("link")
            .ok()
            .flatten()
            .is_some_and(|links| links.contains("rel=\"next\""));
        let mut stream = response.stream().map_err(|_| ApiError::upstream())?;
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| ApiError::upstream())?;
            if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
                return Err(ApiError(
                    StatusCode::BAD_GATEWAY,
                    "github_response_too_large",
                    "La respuesta de GitHub es demasiado grande. Abre el cambio en GitHub.",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        let data = serde_json::from_slice(&bytes).map_err(|_| ApiError::upstream())?;
        Ok((data, partial))
    };
    futures_util::pin_mut!(response);
    match futures_util::future::select(response, Delay::from(std::time::Duration::from_secs(12)))
        .await
    {
        futures_util::future::Either::Left((result, _)) => result,
        futures_util::future::Either::Right(_) => {
            controller.abort();
            Err(ApiError::upstream())
        }
    }
}

pub async fn touching(
    env: &Env,
    owner: &str,
    repo: &str,
    head: &str,
    file: &str,
) -> Result<std::collections::BTreeSet<String>, ApiError> {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("path", file)
        .append_pair("sha", head)
        .append_pair("per_page", "100")
        .finish();
    let path = format!("/repos/{owner}/{repo}/commits?{query}");
    match get::<Vec<Parent>>(env, &path).await {
        Ok((commits, _)) => Ok(commits.into_iter().map(|commit| commit.sha).collect()),
        Err(error) if error.1 == "empty_repository" => Ok(Default::default()),
        Err(error) => Err(error),
    }
}
