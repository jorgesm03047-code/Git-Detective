use crate::{API, api};
use detective_core::{Bisect, BisectState, Candidate, Commit, Verdict};
use leptos::{prelude::*, task::spawn_local};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Clone, Default, Deserialize, Serialize)]
struct Case {
    title: String,
    problem: String,
    notes: String,
    conclusion: String,
    path: String,
    terms: String,
    analyzed_path: String,
    analyzed_terms: String,
    candidates: Vec<Candidate>,
    bisect: Option<Bisect>,
}

fn text(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

impl Case {
    fn report(&self, origin: &str) -> String {
        let title = if self.title.trim().is_empty() {
            "Investigación de Git Detective"
        } else {
            &self.title
        };
        let mut report = format!(
            "# {}\n\nRepositorio: {origin}\n\n## Problema observado\n\n{}\n\n## Candidatos e hipótesis\n\nLas puntuaciones son heurísticas.\n\n",
            text(title),
            text(&self.problem)
        );
        if !self.analyzed_path.is_empty() || !self.analyzed_terms.is_empty() {
            report.push_str(&format!(
                "Ruta: {}\n\nTérminos: {}\n\n",
                text(&self.analyzed_path),
                text(&self.analyzed_terms)
            ));
        }
        for candidate in &self.candidates {
            let sha = &candidate.commit.sha;
            report.push_str(&format!(
                "- {}/100 · [{}]({origin}/commit/{sha}) · {}\n",
                candidate.score,
                &sha[..sha.len().min(8)],
                text(candidate.commit.message.lines().next().unwrap_or_default())
            ));
            for evidence in &candidate.evidence {
                report.push_str(&format!("  - {}\n", text(evidence)));
            }
        }
        report.push_str("\n## Pruebas manuales de bisect\n\n");
        if let Some(bisect) = &self.bisect {
            report.push_str(&format!(
                "Bueno: `{}`\n\nMalo: `{}`\n\n",
                bisect.good, bisect.bad
            ));
            for (sha, decision) in &bisect.decisions {
                report.push_str(&format!("- `{sha}` · {}\n", decision.label()));
            }
            let result = match bisect.state() {
                BisectState::Found(sha) => {
                    format!("Primer commit defectuoso según las pruebas: `{sha}`")
                }
                BisectState::Ambiguous(shas) => format!("Resultado ambiguo: {}", shas.join(", ")),
                BisectState::Test { remaining, .. } => {
                    format!("En curso. Revisiones posibles: {remaining}.")
                }
            };
            report.push_str(&format!("\n{result}\n"));
        } else {
            report.push_str("Sin sesión.\n");
        }
        report.push_str(&format!(
            "\n## Notas\n\n{}\n\n## Conclusión del investigador\n\n{}\n",
            text(&self.notes),
            text(&self.conclusion)
        ));
        report
    }
}

#[component]
pub fn Investigation(id: i32, origin: String, access: RwSignal<String>) -> impl IntoView {
    let key = format!("git-detective:case:{id}:{origin}");
    let storage: Option<web_sys::Storage> = window().local_storage().ok().flatten();
    let initial = storage
        .as_ref()
        .and_then(|store| store.get_item(&key).ok().flatten())
        .and_then(|json| serde_json::from_str::<Case>(&json).ok())
        .unwrap_or_default();
    let case = RwSignal::new(initial);
    let warning = RwSignal::new(String::new());
    Effect::new(move |_| {
        let data = case.get();
        let saved = storage.as_ref().is_some_and(|store| {
            serde_json::to_string(&data).is_ok_and(|json| store.set_item(&key, &json).is_ok())
        });
        warning.set(if saved {
            String::new()
        } else {
            "El navegador no pudo guardar el expediente.".into()
        });
    });
    let revisions = RwSignal::new(Vec::<Commit>::new());
    let good = RwSignal::new(String::new());
    let bad = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(String::new());
    let result_origin = origin.clone();
    let candidate_origin = origin.clone();
    let draft_origin = origin.clone();
    let report_origin = origin;

    view! {
        <section class="investigation" aria-label="Investigación">
            <h2>"Investigación"</h2>
            <p class="error" role="alert">{move || error.get()}</p>
            <p role="status">{move || if busy.get() { "Consultando historial…" } else { "" }}</p>
            <details class="tool">
                <summary>"Commits sospechosos"</summary>
                <div class="tool-body">
                    <p>"Busca por ruta exacta o por términos del mensaje. La puntuación indica qué revisar primero."</p>
                    <form on:submit=move |event| {
                        event.prevent_default();
                        if busy.get_untracked() { return; }
                        let (path, terms) = case.with_untracked(|data| (data.path.clone(), data.terms.clone()));
                        busy.set(true);
                        error.set(String::new());
                        spawn_local(async move {
                            match api(access.get_untracked(), format!("{API}/{id}/suspects"), Some(json!({"path":path,"terms":terms}))).await {
                                Ok(candidates) => case.update(|data| {
                                    data.analyzed_path = path;
                                    data.analyzed_terms = terms;
                                    data.candidates = candidates;
                                }),
                                Err(message) => error.set(message),
                            }
                            busy.set(false);
                        });
                    }>
                        <label>"Ruta del archivo"<input maxlength="400" placeholder="src/lib.rs" prop:value=move || case.with(|data| data.path.clone()) on:input=move |ev| case.update(|data| data.path=event_target_value(&ev)) /></label>
                        <label>"Términos del error"<input maxlength="200" placeholder="parser timeout" prop:value=move || case.with(|data| data.terms.clone()) on:input=move |ev| case.update(|data| data.terms=event_target_value(&ev)) /></label>
                        <button class="primary" disabled=move || busy.get()>"Analizar commits"</button>
                    </form>
                    {move || {
                        let origin = candidate_origin.clone();
                        case.with(|data| {
                            if data.candidates.is_empty() {
                                let ran = !data.analyzed_terms.is_empty() || !data.analyzed_path.is_empty();
                                return ran.then(|| view! { <p>"No hay coincidencias en la ventana importada."</p> }.into_any());
                            }
                            Some(view! {
                                <ol class="candidates">{data.candidates.iter().map(|candidate| {
                                    let sha = &candidate.commit.sha;
                                    view! {
                                        <li><strong>{format!("{}/100", candidate.score)}</strong><a href=format!("{origin}/commit/{sha}")>{sha.chars().take(8).collect::<String>()}</a>
                                            <span>{candidate.commit.message.lines().next().unwrap_or_default().to_owned()}</span>
                                            <ul>{candidate.evidence.iter().map(|item| view! { <li>{item.clone()}</li> }).collect_view()}</ul>
                                        </li>
                                    }
                                }).collect_view()}</ol>
                            }.into_any())
                        })
                    }}
                </div>
            </details>
            <details class="tool">
                <summary>"Bisect asistido"</summary>
                <div class="tool-body">
                    <p>"Selecciona una revisión buena y otra mala. Prueba cada revisión en tu entorno y registra el resultado."</p>
                    <button disabled=move || busy.get() on:click=move |_| {
                        busy.set(true);
                        error.set(String::new());
                        spawn_local(async move {
                            match api(access.get_untracked(), format!("{API}/{id}/snapshot"), None).await {
                                Ok(data) => revisions.set(data),
                                Err(message) => error.set(message),
                            }
                            busy.set(false);
                        });
                    }>"Cargar revisiones"</button>
                    {move || (!revisions.get().is_empty()).then(|| view! {
                        <form on:submit=move |ev| {
                            ev.prevent_default();
                            match Bisect::new(&revisions.get_untracked(), good.get_untracked(), bad.get_untracked()) {
                                Ok(session) => { error.set(String::new()); case.update(|data| data.bisect = Some(session)); }
                                Err(message) => error.set(message.into()),
                            }
                        }>
                            <label>"Commit bueno"<select required on:change=move |ev| good.set(event_target_value(&ev))>
                                <option value="">"Selecciona una revisión"</option><RevisionOptions revisions=revisions />
                            </select></label>
                            <label>"Commit malo"<select required on:change=move |ev| bad.set(event_target_value(&ev))>
                                <option value="">"Selecciona una revisión"</option><RevisionOptions revisions=revisions />
                            </select></label>
                            <button disabled=move || case.with(|data| data.bisect.is_some())>"Iniciar bisect"</button>
                        </form>
                    })}
                    {move || case.with(|data| data.bisect.clone()).map(|session| {
                        let outcome = match session.state() {
                            BisectState::Test { sha, remaining } => view! {
                                <p>{format!("{remaining} revisiones posibles. Prueba ")}<a href=format!("{result_origin}/commit/{sha}")>{sha.clone()}</a></p>
                                <div class="controls">{[Verdict::Good, Verdict::Bad, Verdict::Skip].into_iter().map(|verdict| view! {
                                    <button on:click=move |_| case.update(|data| {
                                        if let Some(session) = &mut data.bisect { session.decide(verdict); }
                                    })>{verdict.label()}</button>
                                }).collect_view()}</div>
                            }.into_any(),
                            BisectState::Found(sha) => view! { <p>"Primer commit defectuoso según las pruebas: "<a href=format!("{result_origin}/commit/{sha}")>{sha.clone()}</a></p> }.into_any(),
                            BisectState::Ambiguous(shas) => view! { <p>{format!("Resultado ambiguo. Revisiones posibles: {}", shas.join(", "))}</p> }.into_any(),
                        };
                        view! {
                            <div aria-live="polite">{outcome}</div>
                            <ol>{session.decisions.into_iter().map(|(sha, verdict)| view! { <li>{format!("{sha} · {}", verdict.label())}</li> }).collect_view()}</ol>
                            <button on:click=move |_| case.update(|data| data.bisect=None)>"Reiniciar bisect"</button>
                        }
                    })}
                </div>
            </details>
            <details class="tool">
                <summary>"Informe de investigación"</summary>
                <div class="tool-body">
                    <p>"El expediente de este repositorio se guarda en este navegador."</p>
                    <p class="error" role="alert">{move || warning.get()}</p>
                    <label>"Título"<input maxlength="150" prop:value=move || case.with(|data| data.title.clone()) on:input=move |ev| case.update(|data| data.title=event_target_value(&ev)) /></label>
                    <label>"Problema observado"<textarea maxlength="4000" prop:value=move || case.with(|data| data.problem.clone()) on:input=move |ev| case.update(|data| data.problem=event_target_value(&ev)) /></label>
                    <label>"Notas y evidencias adicionales"<textarea maxlength="4000" prop:value=move || case.with(|data| data.notes.clone()) on:input=move |ev| case.update(|data| data.notes=event_target_value(&ev)) /></label>
                    <label>"Conclusión"<textarea maxlength="4000" prop:value=move || case.with(|data| data.conclusion.clone()) on:input=move |ev| case.update(|data| data.conclusion=event_target_value(&ev)) /></label>
                    <a download="investigacion.md" href=move || case.with(|data| {
                        let report = data.report(&report_origin);
                        let encoded: String = url::form_urlencoded::byte_serialize(report.as_bytes()).collect();
                        format!("data:text/markdown;charset=utf-8,{}",encoded.replace('+', "%20"))
                    })>"Descargar Markdown"</a>
                    <details><summary>"Vista previa Markdown"</summary><pre class="message">{move || case.with(|data| data.report(&draft_origin))}</pre></details>
                </div>
            </details>
        </section>
    }
}

#[component]
fn RevisionOptions(revisions: RwSignal<Vec<Commit>>) -> impl IntoView {
    move || {
        revisions
            .get()
            .into_iter()
            .map(|commit| {
                let label = format!(
                    "{} · {}",
                    commit.sha.chars().take(8).collect::<String>(),
                    commit.message.lines().next().unwrap_or_default()
                );
                view! { <option value=commit.sha>{label}</option> }
            })
            .collect_view()
    }
}
