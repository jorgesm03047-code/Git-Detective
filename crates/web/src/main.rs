mod automatic;
mod investigation;

use detective_core::{CommitDetail, Repository, Timeline};
use gloo_net::http::Request;
use leptos::{prelude::*, task::spawn_local};
use serde::de::DeserializeOwned;
use serde_json::json;

const API: &str = "/api/v1/repositories";

async fn api<T: DeserializeOwned>(
    token: String,
    path: String,
    body: Option<serde_json::Value>,
) -> Result<T, String> {
    let authorization = format!("Bearer {token}");
    let request = match body {
        Some(body) => Request::post(&path)
            .header("Authorization", &authorization)
            .json(&body)
            .map_err(|_| "No se pudo preparar la solicitud.")?,
        None => Request::get(&path)
            .header("Authorization", &authorization)
            .build()
            .map_err(|_| "No se pudo preparar la solicitud.")?,
    };
    let response = request
        .send()
        .await
        .map_err(|_| "No se pudo conectar al servidor.")?;
    if !response.ok() {
        let status = response.status();
        let message = response
            .json::<serde_json::Value>()
            .await
            .ok()
            .and_then(|value| value["message"].as_str().map(str::to_owned));
        return Err(message.unwrap_or_else(|| format!("La solicitud falló (HTTP {status}).")));
    }
    response
        .json()
        .await
        .map_err(|_| "La respuesta no tiene el formato esperado.".into())
}

#[component]
fn App() -> impl IntoView {
    let token_input = RwSignal::new(String::new());
    let token = RwSignal::new(String::new());
    let url = RwSignal::new(String::new());
    let query = RwSignal::new(String::new());
    let selected = RwSignal::new(None::<i32>);
    let repo = RwSignal::new(None::<Repository>);
    let repos = RwSignal::new(Vec::<Repository>::new());
    let timeline = RwSignal::new(None::<Timeline>);
    let detail = RwSignal::new(None::<CommitDetail>);
    let page = RwSignal::new(1_u32);
    let file_page = RwSignal::new(1_u32);
    let repo_page = RwSignal::new(1_u32);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(String::new());

    let refresh_repos = move |next: u32| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(String::new());
        spawn_local(async move {
            match api(token.get_untracked(), format!("{API}?page={next}"), None).await {
                Ok(data) => {
                    repos.set(data);
                    repo_page.set(next);
                }
                Err(message) => error.set(message),
            }
            busy.set(false);
        });
    };

    let load = move |id: i32, next: u32| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(String::new());
        let q = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("q", &query.get_untracked())
            .finish();
        spawn_local(async move {
            let access = token.get_untracked();
            let result = async {
                let repository = api(access.clone(), format!("{API}/{id}"), None).await?;
                let history =
                    api(access, format!("{API}/{id}/commits?page={next}&{q}"), None).await?;
                Ok::<_, String>((repository, history))
            }
            .await;
            match result {
                Ok((repository, history)) => {
                    selected.set(Some(id));
                    repo.set(Some(repository));
                    timeline.set(Some(history));
                    detail.set(None);
                    page.set(next);
                }
                Err(message) => error.set(message),
            }
            busy.set(false);
        });
    };

    let load_detail = move |id: i32, sha: String, next: u32| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(String::new());
        spawn_local(async move {
            match api(
                token.get_untracked(),
                format!("{API}/{id}/commits/{sha}?page={next}"),
                None,
            )
            .await
            {
                Ok(data) => {
                    detail.set(Some(data));
                    file_page.set(next);
                }
                Err(message) => error.set(message),
            }
            busy.set(false);
        });
    };

    view! {
        <header class="mast"><a class="brand" href="/"><span class="mark" aria-hidden="true">"⌕"</span> "Git Detective"</a>
            <span class="mast-note">"Investigate every commit."</span>
        </header>
        <main>
            <section class="hero">
                <h1>"Encuentra el commit que introdujo el fallo."</h1>
                <p>"Ejecuta una prueba sobre el historial y obtén el informe de la regresión." </p>
                <form on:submit=move |ev| {
                    ev.prevent_default();
                    token.set(token_input.get_untracked());
                    repo.set(None);
                    selected.set(None);
                    timeline.set(None);
                    detail.set(None);
                    repos.set(Vec::new());
                    refresh_repos(1);
                }>
                    <label for="access">"Token de acceso"</label>
                    <div class="controls">
                        <input id="access" type="password" required minlength="24" autocomplete="off" prop:value=move || token_input.get() on:input=move |ev| token_input.set(event_target_value(&ev)) />
                        <button disabled=move || busy.get()>"Desbloquear"</button>
                    </div>
                </form>
                <p class="status" role="status">{move || if busy.get() { "Cargando…" } else { "" }}</p>
                <p class="error" role="alert">{move || error.get()}</p>
            </section>
            <automatic::Automatic access=token />
            <details class="explorer"><summary>"Explorar historial y herramientas manuales"</summary>
            <section class="repository-import">
                <h2>"Explorar un repositorio"</h2>
                <form on:submit=move |ev| {
                    ev.prevent_default();
                    if busy.get_untracked() || token.get_untracked().is_empty() { return; }
                    busy.set(true);
                    error.set(String::new());
                    spawn_local(async move {
                        match api::<Repository>(token.get_untracked(), API.to_string(), Some(json!({"url":url.get_untracked()}))).await {
                            Ok(repository) => {
                                url.set(String::new());
                                query.set(String::new());
                                busy.set(false);
                                load(repository.id, 1);
                            }
                            Err(message) => { error.set(message); busy.set(false); }
                        }
                    });
                }>
                    <label for="repo">"Repositorio público"</label>
                    <div class="controls">
                        <input id="repo" type="url" required placeholder="https://github.com/owner/repository" prop:value=move || url.get() on:input=move |ev| url.set(event_target_value(&ev)) />
                        <button class="primary" disabled=move || busy.get() || token.get().is_empty()>"Importar repositorio"</button>
                    </div>
                </form>
            </section>
            <div class="workspace">
                <aside>
                    <h2>"Repositorios"</h2>
                    <button type="button" disabled=move || busy.get() || token.get().is_empty() on:click=move |_| refresh_repos(repo_page.get_untracked())>"Actualizar lista"</button>
                    <ul class="repos">{move || repos.get().into_iter().map(|item| {
                        let id = item.id;
                        view! { <li><button disabled=move || busy.get() class:active=move || selected.get()==Some(id) on:click=move |_| {
                            query.set(String::new()); load(id, 1);
                        }>{format!("{}/{}", item.owner, item.name)}</button></li> }
                    }).collect_view()}</ul>
                    <div class="controls">
                        <button disabled=move || busy.get() || repo_page.get() == 1 on:click=move |_| refresh_repos(repo_page.get_untracked() - 1)>"Anterior"</button>
                        <button disabled=move || busy.get() || repos.with(|items| items.len() < 20) on:click=move |_| refresh_repos(repo_page.get_untracked() + 1)>"Siguiente"</button>
                    </div>
                </aside>
                <section class="history">
                    {move || repo.get().map(|item| {
                        let id = item.id;
                        let origin = format!("https://github.com/{}/{}", item.owner, item.name);
                        let commit_origin = origin.clone();
                        let state = match item.status.as_str() {
                            "queued" => "En cola. Revisa el estado después del próximo minuto.",
                            "running" => "Sincronizando historial…",
                            "ready" => "Historial sincronizado",
                            _ => "La sincronización falló",
                        };
                        let retry = matches!(item.status.as_str(), "ready" | "failed");
                        view! {
                            <div class="repo-head">
                                <a href=origin>{format!("{}/{}", item.owner, item.name)}</a>
                                <h2>"Historial de commits"</h2>
                                <p>{item.description}</p>
                                <p class="mono">{format!("{} · {} commits · {} autores", item.default_branch, item.commit_count, item.author_count)}</p>
                                <p>{state}{if item.partial { " · Historial parcial" } else { "" }}</p>
                                <p>{item.synced_at}</p>
                                <p class="error">{item.error}</p>
                                <div class="controls">
                                    <button disabled=move || busy.get() on:click=move |_| load(id, page.get_untracked())>"Actualizar estado"</button>
                                    <button disabled=move || busy.get() || !retry on:click=move |_| {
                                        busy.set(true);
                                        spawn_local(async move {
                                            let result = Request::post(&format!("{API}/{id}/sync"))
                                                .header("Authorization", &format!("Bearer {}", token.get_untracked())).send().await;
                                            busy.set(false);
                                            if result.is_ok_and(|response| response.ok()) { load(id, 1); }
                                            else { error.set("No se pudo solicitar la sincronización.".into()); }
                                        });
                                    }>"Volver a sincronizar"</button>
                                </div>
                            </div>
                            <investigation::Investigation id=id origin=commit_origin.clone() access=token />
                            <form class="controls search" on:submit=move |ev| { ev.prevent_default(); load(id, 1); }>
                                <input aria-label="Buscar en el historial" placeholder="Mensaje, autor o hash" maxlength="200" on:input=move |ev| query.set(event_target_value(&ev)) prop:value=move || query.get() />
                                <button disabled=move || busy.get()>"Buscar"</button>
                            </form>
                            <ul class="commits">{move || timeline.get().into_iter().flat_map(|value| value.commits).map(|commit| {
                                let sha = commit.sha;
                                let short: String = sha.chars().take(8).collect();
                                let full = sha.clone();
                                let summary = commit.message.lines().next().unwrap_or_default().to_owned();
                                view! { <li><button disabled=move || busy.get() on:click=move |_| load_detail(id, sha.clone(), 1)>
                                    <span class="hash" title=full>{short}</span>
                                    <span><strong>{summary}</strong><small>{commit.author.unwrap_or_else(|| "Autor desconocido".into())}" · "{commit.authored_at}</small></span>
                                </button></li> }
                            }).collect_view()}</ul>
                            {move || timeline.with(|value| value.as_ref().is_some_and(|history| history.commits.is_empty())).then(|| view! { <p>"No hay commits en esta página."</p> })}
                            <div class="controls paging">
                                <button disabled=move || busy.get() || page.get() == 1 on:click=move |_| load(id, page.get_untracked() - 1)>"Anterior"</button>
                                <span>{move || format!("Página {}", page.get())}</span>
                                <button disabled=move || busy.get() || !timeline.with(|value| value.as_ref().is_some_and(|h| h.has_next)) on:click=move |_| load(id, page.get_untracked() + 1)>"Siguiente"</button>
                            </div>
                            {move || detail.get().map(|data| {
                                let sha = data.commit.sha.clone();
                                let previous = sha.clone();
                                let next = sha.clone();
                                let commit_link = format!("{commit_origin}/commit/{sha}");
                                view! {
                                    <article class="detail">
                                        <div class="controls"><h2>"Cambios del commit"</h2><button on:click=move |_| detail.set(None)>"Cerrar"</button></div>
                                        <a class="mono" href=commit_link>{sha}</a>
                                        <pre class="message">{data.commit.message}</pre>
                                        <p>{data.commit.author}" · "{data.commit.authored_at}</p>
                                        <p class="mono">{format!("Padres: {}", if data.commit.parents.is_empty() { "commit inicial".into() } else { data.commit.parents.join(", ") })}</p>
                                        {data.files.into_iter().map(|file| view! {
                                            <details>
                                                <summary><span>{file.filename}</span><small>{format!("{} · +{} −{}", file.status, file.additions, file.deletions)}</small></summary>
                                                {file.previous_filename.map(|name| view! { <p>{format!("Ruta anterior: {name}")}</p> })}
                                                {match file.patch {
                                                    Some(patch) => view! { <Diff patch=patch /> }.into_any(),
                                                    None => view! { <p>"GitHub no incluye un parche de texto para este archivo."</p> }.into_any(),
                                                }}
                                            </details>
                                        }).collect_view()}
                                        <div class="controls paging">
                                            <button disabled=move || busy.get() || file_page.get()==1 on:click=move |_| load_detail(id, previous.clone(), file_page.get_untracked()-1)>"Archivos anteriores"</button>
                                            <button disabled=move || busy.get() || !data.partial on:click=move |_| load_detail(id, next.clone(), file_page.get_untracked()+1)>"Más archivos"</button>
                                        </div>
                                    </article>
                                }
                            })}
                        }
                    })}
                    {move || selected.get().is_none().then(|| view! {
                        <div class="empty"><h2>"Línea de tiempo"</h2><p>"Importa o selecciona un repositorio para consultar sus commits."</p></div>
                    })}
                </section>
            </div>
            </details>
        </main>
    }
}

#[component]
fn Diff(patch: String) -> impl IntoView {
    let (mut old, mut new) = (0_u32, 0_u32);
    let lines = patch.lines().map(|line| {
        let (class, left, right) = match line.as_bytes().first() {
            Some(b'@') => {
                let mut ranges = line.split_whitespace().skip(1);
                let start = |part: Option<&str>| part.and_then(|r| r.get(1..))
                    .and_then(|r| r.split(',').next()).and_then(|n| n.parse().ok()).unwrap_or(0);
                old = start(ranges.next());
                new = start(ranges.next());
                ("hunk", None, None)
            }
            Some(b'+') => { let n = new; new += 1; ("added", None, Some(n)) }
            Some(b'-') => { let n = old; old += 1; ("removed", Some(n), None) }
            Some(b' ') => { let pair = (old, new); old += 1; new += 1; ("context", Some(pair.0), Some(pair.1)) }
            _ => ("context", None, None),
        };
        view! { <div class=class><span>{left}</span><span>{right}</span><code>{line.to_owned()}</code></div> }
    }).collect_view();
    view! { <div class="diff" tabindex="0" aria-label="Diferencias unificadas">{lines}</div> }
}

fn main() {
    mount_to_body(App);
}
