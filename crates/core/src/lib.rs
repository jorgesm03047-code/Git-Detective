use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Debug, PartialEq, Eq)]
pub struct RepositoryUrl {
    pub owner: String,
    pub name: String,
}

pub fn identifier(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

impl RepositoryUrl {
    pub fn parse(input: &str) -> Option<Self> {
        let input = input.trim();
        if input.len() > 256 || input.contains(['\\', '%', '?', '#']) {
            return None;
        }
        let raw_path = input.strip_prefix("https://github.com/")?;
        let (owner, name) = raw_path
            .strip_suffix('/')
            .unwrap_or(raw_path)
            .split_once('/')?;
        let name = name.strip_suffix(".git").unwrap_or(name);
        let parsed = Url::parse(input).ok()?;
        if parsed.host_str() != Some("github.com")
            || !identifier(owner, 39)
            || !identifier(name, 100)
        {
            return None;
        }
        Some(Self {
            owner: owner.to_ascii_lowercase(),
            name: name.to_ascii_lowercase(),
        })
    }
}

pub fn valid_sha(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Repository {
    pub id: i32,
    pub owner: String,
    pub name: String,
    pub description: Option<String>,
    pub default_branch: String,
    pub status: String,
    pub error: Option<String>,
    pub partial: bool,
    pub commit_count: i64,
    pub author_count: i64,
    pub synced_at: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Commit {
    pub sha: String,
    pub message: String,
    pub author: Option<String>,
    pub authored_at: Option<String>,
    pub parents: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Timeline {
    pub commits: Vec<Commit>,
    pub has_next: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ChangedFile {
    pub filename: String,
    pub previous_filename: Option<String>,
    pub status: String,
    pub additions: u32,
    pub deletions: u32,
    pub patch: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CommitDetail {
    pub commit: Commit,
    pub files: Vec<ChangedFile>,
    pub partial: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_canonical_urls() {
        assert_eq!(
            RepositoryUrl::parse(" https://github.com/Owner/Some-repo.git/ "),
            Some(RepositoryUrl {
                owner: "owner".into(),
                name: "some-repo".into()
            })
        );
    }

    #[test]
    fn rejects_ambiguous_or_external_targets() {
        for input in [
            "http://github.com/a/b",
            "https://github.com.evil.test/a/b",
            "https://github.com@evil.test/a/b",
            "https://a@github.com/a/b",
            "https://github.com:443/a/b",
            "https://github.com/a/b/tree/main",
            "https://github.com/a/../b/c",
            "https://github.com/a/%62",
            "https://github.com/a/b#readme",
            "https://github.com/a/b?sort=1",
            "https://github.com/a\\b",
        ] {
            assert!(RepositoryUrl::parse(input).is_none(), "{input}");
        }
    }

    #[test]
    fn requires_full_commit_hashes() {
        assert!(valid_sha("abcdef1234".repeat(4).as_str()));
        assert!(!valid_sha("deadbeef"));
        assert!(!valid_sha("z".repeat(40).as_str()));
    }
}

mod investigation;
pub use investigation::*;
