//! 測る repo の名（`owner/name`）。

use std::fmt;
use std::str::FromStr;

/// GitHub の repo の名。GitHub の API の path にそのまま入れるので、作れるのは GitHub が名に許す字だけでできた物に限る。
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RepoName {
    owner: String,
    name: String,
}

impl RepoName {
    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

impl fmt::Display for RepoName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

/// `owner/name` の形でない名。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidRepoName(String);

impl fmt::Display for InvalidRepoName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "repo は owner/name の形で書く: {:?}", self.0)
    }
}

impl std::error::Error for InvalidRepoName {}

impl FromStr for RepoName {
    type Err = InvalidRepoName;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let invalid = || InvalidRepoName(s.to_owned());
        let (owner, name) = s.split_once('/').ok_or_else(invalid)?;
        let owner_ok = (1..=39).contains(&owner.len())
            && owner
                .bytes()
                // `_` は、企業が管理する利用者（Enterprise Managed Users）の名に入る。
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        let name_ok = (1..=100).contains(&name.len())
            && name != "."
            && name != ".."
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        if !owner_ok || !name_ok {
            return Err(invalid());
        }
        Ok(Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_owner_and_name() {
        let repo: RepoName = "octo-org/hello.world_1".parse().unwrap();
        assert_eq!(repo.owner(), "octo-org");
        assert_eq!(repo.name(), "hello.world_1");
        assert_eq!(repo.to_string(), "octo-org/hello.world_1");
    }

    #[test]
    fn accepts_the_longest_names() {
        let longest = format!("{}_x/{}", "a".repeat(37), "x".repeat(100));
        assert_eq!(longest.parse::<RepoName>().unwrap().to_string(), longest);
    }

    #[test]
    fn rejects_names_that_would_change_the_api_path() {
        let long_owner = format!("{}/x", "a".repeat(40));
        let long_name = format!("a/{}", "x".repeat(101));
        for bad in [
            "",
            "octo",
            "/hello",
            "octo/",
            "octo/a/b",
            "octo/..",
            "octo/.",
            "octo/a?b",
            "octo/a b",
            "octo/a%2Fb",
            "oc.to/a",
            "octo/日本",
            &long_owner,
            &long_name,
        ] {
            assert!(bad.parse::<RepoName>().is_err(), "{bad:?} を受けた");
        }
    }
}
