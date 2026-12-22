use crate::api;
use gloo_timers::future::TimeoutFuture;
use leptos::{prelude::*, task::spawn_local};
use serde::Deserialize;
use serde_json::json;

const ENDPOINT: &str = "/local/investigations";

#[derive(Clone, Deserialize)]
struct Test {
    sha: String,
    status: String,
    output: String,
}

#[derive(Clone, Deserialize)]
struct Job {
    id: String,
    state: String,
    stage: String,
    tests: Vec<Test>,
    url: Option<String>,
    commit: Option<String>,
    change: Option<String>,
    report: Option<String>,
}

#[component]
pub fn Automatic(access: RwSignal<String>) -> impl IntoView {
    let url = RwSignal::new(String::new());
    let good = RwSignal::new(String::new());
    let bad = RwSignal::new(String::new());
    let script = RwSignal::new(String::new());
    let running = RwSignal::new(false);
    let job = RwSignal::new(None::<Job>);
    let error = RwSignal::new(String::new());

    if window().location().port().ok().as_deref() != Some("8788") {
        return view! {
            <section class="repository-import">
                <h2>"Investigación automática"</h2>
                <p><a href="http://localhost:8788">"Abrir el entorno local de investigación"</a></p>
            </section>
        }
        .into_any();
    }

    let run = move |input: serde_json::Value| {
        if running.get_untracked() {
            return;
        }
        running.set(true);
        job.set(None);
        error.set(String::new());
        let token = access.get_untracked();
        spawn_local(async move {
            let result = async {
                let mut current: Job = api(token.clone(), ENDPOINT.into(), Some(input)).await?;
                loop {
                    let done = current.report.is_some();
                    let id = current.id.clone();
                    job.set(Some(current));
                    if done {
                        return Ok::<(), String>(());
                    }
                    TimeoutFuture::new(750).await;
                    current = api(token.clone(), format!("{ENDPOINT}/{id}"), None).await?;
                }
            }
            .await;
            if let Err(message) = result {
                error.set(message);
            }
            running.set(false);
        });
    };

    view! {
        <section class="automatic" aria-labelledby="auto-title">
            <div class="automatic-form">
                <h2 id="auto-title">"Investigar una regresión"</h2>
                <p>"Git Detective ejecuta tu prueba en varias revisiones y prepara el informe con el primer commit que falla."</p>
                {move || access.with(String::is_empty).then(|| view! {
                    <p class="access-hint"><a href="#access">"Desbloquea el espacio"</a>" para iniciar una investigación."</p>
                })}
                <div class="demo-action">
                    <button class="primary" type="button" disabled=move || running.get() || access.with(String::is_empty) on:click=move |_| {
                        run(json!({
                            "url":"https://github.com/markedjs/marked",
                            "good":"244941a19225303f94aa60cb728373dc56e1dadf",
                            "bad":"9657f0bd4104c93e8a8cb8e54a4cc36615bf68a3",
                            "script":include_str!("../../../scripts/marked-regression.sh"),
                        }));
                    }>"Ejecutar ejemplo real"</button>
                    <small>"Marked · fallo al representar listas de tareas"</small>
                </div>
                <details class="custom-run"><summary>"Investigar mi repositorio"</summary>
                <form on:submit=move |event| {
                    event.prevent_default();
                    run(json!({
                        "url": url.get_untracked(), "good": good.get_untracked(),
                        "bad": bad.get_untracked(), "script": script.get_untracked(),
                    }));
                }>
                    <label for="auto-repo">"Repositorio público de GitHub"</label>
                    <input id="auto-repo" type="url" placeholder="https://github.com/owner/repo" required
                        disabled=move || running.get() prop:value=move || url.get() on:input=move |event| url.set(event_target_value(&event)) />
                    <div class="revision-pair">
                        <div><label for="auto-good">"Último commit bueno"</label>
                            <input id="auto-good" spellcheck="false" pattern="[0-9a-fA-F]{40}" required
                                placeholder="SHA de 40 caracteres" disabled=move || running.get()
                                prop:value=move || good.get() on:input=move |event| good.set(event_target_value(&event)) /></div>
                        <div><label for="auto-bad">"Commit con el fallo"</label>
                            <input id="auto-bad" spellcheck="false" pattern="[0-9a-fA-F]{40}" required
                                placeholder="SHA de 40 caracteres" disabled=move || running.get()
                                prop:value=move || bad.get() on:input=move |event| bad.set(event_target_value(&event)) /></div>
                    </div>
                    <label for="auto-script">"Prueba de regresión"</label>
                    <textarea id="auto-script" spellcheck="false" placeholder="node --test test/regresion.test.js"
                        required maxlength="8000" disabled=move || running.get()
                        prop:value=move || script.get() on:input=move |event| script.set(event_target_value(&event)) />
                    <p class="exit-help">"Devuelve 0 si pasa, 1 si reproduce el fallo y 125 si esa revisión no se puede probar."</p>
                    <button class="primary" disabled=move || running.get() || access.with(String::is_empty)>
                        {move || if running.get() { "Investigando…" } else { "Iniciar investigación" }}
                    </button>
                </form>
                </details>
            </div>
            <div class="automatic-result">
                <h2>"Resultado"</h2>
                <p class="error" role="alert">{move || error.get()}</p>
                {move || match job.get() {
                    None => view! { <p>"Aquí verás las revisiones probadas, el commit identificado y el informe."</p> }.into_any(),
                    Some(current) => view! {
                        <p class="run-status" class:error=current.state=="error" role="status">{current.stage}</p>
                        {current.url.zip(current.commit).map(|(url, sha)| view! { <p><a class="mono" href=url>{sha}</a></p> })}
                        {current.change.map(|summary| view! { <pre class="message">{summary}</pre> })}
                        <ol class="runs">{current.tests.into_iter().map(|test| {
                            let label = match test.status.as_str() { "passed" => "Pasa", "failed" => "Falla", _ => "Indeterminada" };
                            view! { <li><details><summary><code>{test.sha.chars().take(8).collect::<String>()}</code><span>{label}</span></summary>
                                <pre class="message">{test.output}</pre></details></li> }
                        }).collect_view()}</ol>
                        {current.report.map(|report| {
                            let encoded: String = url::form_urlencoded::byte_serialize(report.as_bytes()).collect();
                            view! { <a class="report-download" download="investigacion-automatica.md"
                                href=format!("data:text/markdown;charset=utf-8,{}", encoded.replace('+', "%20"))>"Descargar informe"</a> }
                        })}
                    }.into_any(),
                }}
            </div>
        </section>
    }.into_any()
}
