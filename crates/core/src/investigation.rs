use crate::Commit;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Candidate {
    pub commit: Commit,
    pub score: u8,
    pub evidence: Vec<String>,
}

pub fn suspects(
    commits: Vec<Commit>,
    touched: &BTreeSet<String>,
    path: &str,
    query: &str,
) -> Vec<Candidate> {
    let terms = query
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    let total = commits.len().max(1);
    let mut result = commits
        .into_iter()
        .enumerate()
        .filter_map(|(position, commit)| {
            let mut evidence = Vec::new();
            let mut score = 0;
            if touched.contains(&commit.sha) {
                score += 65;
                evidence.push(format!(
                    "GitHub incluye el commit en el historial de {path} (+65)."
                ));
            }
            let message = commit.message.to_lowercase();
            if !terms.is_empty() && terms.iter().all(|term| message.contains(term)) {
                score += 20;
                evidence.push("El mensaje contiene todos los términos indicados (+20).".into());
            }
            if score == 0 {
                return None;
            }
            let recency = (15 * (total - position) / total) as u8;
            evidence.push(format!(
                "Posición {} de {} en el historial importado (+{recency}).",
                position + 1,
                total
            ));
            Some(Candidate {
                commit,
                score: score + recency,
                evidence,
            })
        })
        .collect::<Vec<_>>();
    result.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.commit.sha.cmp(&b.commit.sha))
    });
    result
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub enum Verdict {
    Good,
    Bad,
    Skip,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Self::Good => "Bueno",
            Self::Bad => "Malo",
            Self::Skip => "Indeterminado",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Bisect {
    pub good: String,
    pub bad: String,
    graph: BTreeMap<String, Vec<String>>,
    pub decisions: Vec<(String, Verdict)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BisectState {
    Test { sha: String, remaining: usize },
    Found(String),
    Ambiguous(Vec<String>),
}

fn ancestors(graph: &BTreeMap<String, Vec<String>>, start: &str) -> BTreeSet<String> {
    let mut result = BTreeSet::new();
    let mut stack = vec![start];
    while let Some(sha) = stack.pop() {
        if result.insert(sha.to_owned())
            && let Some(parents) = graph.get(sha)
        {
            stack.extend(parents.iter().map(String::as_str));
        }
    }
    result
}

impl Bisect {
    pub fn new(commits: &[Commit], good: String, bad: String) -> Result<Self, &'static str> {
        let graph = commits
            .iter()
            .map(|c| (c.sha.clone(), c.parents.clone()))
            .collect::<BTreeMap<_, _>>();
        if good == bad || !graph.contains_key(&good) || !graph.contains_key(&bad) {
            return Err("Selecciona dos commits distintos del historial importado.");
        }
        let bad_history = ancestors(&graph, &bad);
        if !bad_history.contains(&good) {
            return Err("El commit bueno debe ser ancestro del malo en el historial importado.");
        }
        let good_history = ancestors(&graph, &good);
        if bad_history
            .difference(&good_history)
            .any(|sha| !graph.contains_key(sha))
        {
            return Err(
                "Faltan commits en el rango. Elige revisiones con ascendencia completa en la ventana importada.",
            );
        }
        Ok(Self {
            good,
            bad,
            graph,
            decisions: Vec::new(),
        })
    }

    pub fn state(&self) -> BisectState {
        let mut remaining = ancestors(&self.graph, &self.bad);
        let mut bad = self.bad.as_str();
        let mut skipped = BTreeSet::new();
        let known_good = ancestors(&self.graph, &self.good);
        remaining.retain(|sha| !known_good.contains(sha));
        for (sha, verdict) in &self.decisions {
            match verdict {
                Verdict::Good => {
                    let excluded = ancestors(&self.graph, sha);
                    remaining.retain(|candidate| !excluded.contains(candidate));
                }
                Verdict::Bad => {
                    bad = sha;
                    let included = ancestors(&self.graph, sha);
                    remaining.retain(|candidate| included.contains(candidate));
                }
                Verdict::Skip => {
                    skipped.insert(sha);
                }
            }
        }
        if remaining.len() == 1 {
            return BisectState::Found(bad.into());
        }
        let best = remaining
            .iter()
            .filter(|sha| sha.as_str() != bad && !skipped.contains(sha))
            .max_by_key(|sha| {
                let history = ancestors(&self.graph, sha);
                let count = remaining.intersection(&history).count();
                count.min(remaining.len() - count)
            });
        match best {
            Some(sha) => BisectState::Test {
                sha: sha.clone(),
                remaining: remaining.len(),
            },
            None => BisectState::Ambiguous(remaining.into_iter().collect()),
        }
    }

    pub fn decide(&mut self, verdict: Verdict) {
        if let BisectState::Test { sha, .. } = self.state() {
            self.decisions.push((sha, verdict));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(sha: &str, parents: &[&str]) -> Commit {
        Commit {
            sha: sha.into(),
            message: "fix parser".into(),
            author: None,
            authored_at: None,
            parents: parents.iter().map(|p| p.to_string()).collect(),
        }
    }

    #[test]
    fn bisects_a_merge_and_reports_skips() {
        let commits = [
            commit("d", &["b", "c"]),
            commit("c", &["a"]),
            commit("b", &["a"]),
            commit("a", &[]),
        ];
        let mut session = Bisect::new(&commits, "a".into(), "d".into()).unwrap();
        session.decide(Verdict::Good);
        session.decide(Verdict::Good);
        assert_eq!(session.state(), BisectState::Found("d".into()));
        let mut session = Bisect::new(&commits, "a".into(), "d".into()).unwrap();
        session.decide(Verdict::Skip);
        session.decide(Verdict::Skip);
        assert_eq!(
            session.state(),
            BisectState::Ambiguous(vec!["b".into(), "c".into(), "d".into()])
        );
        assert!(Bisect::new(&commits[0..2], "c".into(), "d".into()).is_err());
    }

    #[test]
    fn scores_only_matching_commits() {
        let commits = vec![commit("a", &[]), commit("b", &[])];
        let ranked = suspects(
            commits,
            &BTreeSet::from(["a".into()]),
            "src/lib.rs",
            "missing",
        );
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].score, 80);
    }
}
