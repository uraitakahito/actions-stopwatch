//! 測る repo の操作。
use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_sdk::error::{ListReposError, PutRepoError, RemoveRepoError};
use actions_stopwatch_sdk::input::{ListReposInput, PutRepoInput, RemoveRepoInput};
use actions_stopwatch_sdk::model;
use actions_stopwatch_sdk::output::{ListReposOutput, PutRepoOutput, RemoveRepoOutput};
use actions_stopwatch_store::{Repo, Store};
use time::OffsetDateTime;

use crate::datetime;
use crate::errors::Failure;

pub async fn put_repo(store: Store, input: PutRepoInput) -> Result<PutRepoOutput, PutRepoError> {
    let name = name(&format!("{}/{}", input.owner, input.name))?;
    let repo = store
        .add_repo(&name, OffsetDateTime::now_utc())
        .await
        .map_err(Failure::from)?;
    Ok(PutRepoOutput { repo: shown(&repo) })
}

pub async fn list_repos(
    store: Store,
    _: ListReposInput,
) -> Result<ListReposOutput, ListReposError> {
    let repos = store.repos().await.map_err(Failure::from)?;
    Ok(ListReposOutput {
        repos: repos.iter().map(shown).collect(),
    })
}

pub async fn remove_repo(
    store: Store,
    input: RemoveRepoInput,
) -> Result<RemoveRepoOutput, RemoveRepoError> {
    let name = name(&format!("{}/{}", input.owner, input.name))?;
    if store.remove_repo(&name).await.map_err(Failure::from)? {
        Ok(RemoveRepoOutput {})
    } else {
        Err(missing(&name).into())
    }
}

/// 名指した repo が在るのを確かめて、その名を返す。
pub async fn named(store: &Store, repo: Option<&str>) -> Result<Option<RepoName>, Failure> {
    let Some(repo) = repo else { return Ok(None) };
    let repo = name(repo)?;
    if store.has_repo(&repo).await? {
        Ok(Some(repo))
    } else {
        Err(missing(&repo))
    }
}

/// 定義の形は通るが、名に使えない物（`.` と `..`）もここで断る。
fn name(repo: &str) -> Result<RepoName, Failure> {
    repo.parse().map_err(|e| Failure::Invalid(format!("{e}")))
}

fn missing(repo: &RepoName) -> Failure {
    Failure::NotFound(format!("記録の無い repo: {repo}"))
}

fn shown(repo: &Repo) -> model::Repo {
    model::Repo {
        name: repo.name.to_string(),
        recorded_since: repo.recorded_since.map(datetime),
    }
}
