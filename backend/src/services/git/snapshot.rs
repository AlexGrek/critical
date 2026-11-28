//! Resolve a repository branch to a commit and read files at that commit.
//!
//! Used by the pipeline engine: a run pins every `(repository, branch)` it touches to one
//! commit, and repo-sourced pipelines read their script from that commit.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crit_shared::data_models::{RepoAuthMethod, RepoLink, RepoProvider};

use crate::error::AppError;
use crate::services::github::GithubClient;

use super::probe::{PROBE_TIMEOUT, resolve_commit, shallow_clone};
use super::url::{owner_repo, parse_repo_url};

/// Largest pipeline script read from a repository.
const MAX_FILE_BYTES: usize = 128 * 1024;

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub sha: String,
    pub message: String,
    pub branch: String,
    /// Contents of the requested file, when one was requested.
    pub file: Option<String>,
}

/// Resolve `branch` (default: the link's `default_branch`, then the remote HEAD) to a
/// commit, optionally reading `file` from it. Every failure, including connectivity, is a
/// `400` with a message safe to show the user.
pub async fn snapshot(
    link: &RepoLink,
    secret: Option<&str>,
    branch: Option<&str>,
    file: Option<&str>,
) -> Result<Snapshot, AppError> {
    parse_repo_url(&link.url)?;
    if let Some(path) = file {
        validate_path(path)?;
    }
    let branch = branch
        .map(str::to_string)
        .or_else(|| link.default_branch.clone().filter(|b| !b.is_empty()));
    let file = file.map(str::to_string);

    let fut = async {
        if link.provider == RepoProvider::Github {
            snapshot_github(link, secret, branch, file).await
        } else {
            snapshot_git(link.clone(), secret.map(str::to_string), branch, file).await
        }
    };
    match tokio::time::timeout(PROBE_TIMEOUT, fut).await {
        Ok(result) => result,
        Err(_) => Err(AppError::bad_request(format!(
            "timed out after {}s reading repository {}",
            PROBE_TIMEOUT.as_secs(),
            link.url
        ))),
    }
}

fn validate_path(path: &str) -> Result<(), AppError> {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.split('/').any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(AppError::bad_request(format!("invalid file path {path:?}")));
    }
    Ok(())
}

fn check_size(path: &str, content: String) -> Result<String, AppError> {
    if content.len() > MAX_FILE_BYTES {
        return Err(AppError::bad_request(format!(
            "{path} is larger than {MAX_FILE_BYTES} bytes"
        )));
    }
    Ok(content)
}

async fn snapshot_github(
    link: &RepoLink,
    secret: Option<&str>,
    branch: Option<String>,
    file: Option<String>,
) -> Result<Snapshot, AppError> {
    let url = parse_repo_url(&link.url)?;
    let (owner, repo) = owner_repo(&url)
        .ok_or_else(|| AppError::bad_request("could not determine owner/repo from repository URL"))?;
    let token = match link.auth_method {
        RepoAuthMethod::GithubToken => Some(
            secret
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::validation("github_token auth requires a credential with a token set"))?
                .to_string(),
        ),
        _ => None,
    };
    let client = GithubClient::new(token)
        .map_err(|e| AppError::bad_request(format!("failed to build GitHub client: {e}")))?;
    let api_error = |e: anyhow::Error| AppError::bad_request(format!("GitHub API error: {e}"));

    let branch = match branch {
        Some(branch) => branch,
        None => client
            .default_branch(&owner, &repo)
            .await
            .map_err(api_error)?
            .ok_or_else(|| AppError::bad_request(format!("repository {} not found", link.url)))?,
    };
    let (sha, message) = client
        .commit_info(&owner, &repo, &branch)
        .await
        .map_err(api_error)?
        .ok_or_else(|| AppError::bad_request(format!("branch {branch:?} not found in {}", link.url)))?;
    let file = match file {
        Some(path) => {
            let content = client
                .file_content(&owner, &repo, &path, &sha)
                .await
                .map_err(api_error)?
                .ok_or_else(|| AppError::bad_request(format!("{path} not found on branch {branch}")))?;
            Some(check_size(&path, content)?)
        }
        None => None,
    };
    Ok(Snapshot { sha, message, branch, file })
}

async fn snapshot_git(
    link: RepoLink,
    secret: Option<String>,
    branch: Option<String>,
    file: Option<String>,
) -> Result<Snapshot, AppError> {
    if link.auth_method == RepoAuthMethod::Ssh && secret.as_deref().is_none_or(str::is_empty) {
        return Err(AppError::validation("ssh auth requires a credential with a private key set"));
    }
    let interrupt = Arc::new(AtomicBool::new(false));
    let interrupt_for_task = interrupt.clone();
    let handle = tokio::task::spawn_blocking(move || {
        read_git(&link, secret.as_deref(), branch.as_deref(), file.as_deref(), &interrupt_for_task)
    });
    let guard = InterruptOnDrop(interrupt);
    let result = handle
        .await
        .map_err(|e| AppError::Internal(anyhow::anyhow!("repository read task failed: {e}")))?;
    drop(guard);
    result.map_err(AppError::bad_request)
}

/// Stops a blocking clone when the async caller times out and drops the future.
struct InterruptOnDrop(Arc<AtomicBool>);

impl Drop for InterruptOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn read_git(
    link: &RepoLink,
    secret: Option<&str>,
    branch: Option<&str>,
    file: Option<&str>,
    interrupt: &AtomicBool,
) -> Result<Snapshot, String> {
    let (_tmp, repo) = shallow_clone(link, branch, secret, interrupt)?;
    let label = branch.map(str::to_string).unwrap_or_else(|| {
        repo.head_name()
            .ok()
            .flatten()
            .map(|name| name.shorten().to_string())
            .unwrap_or_else(|| "HEAD".to_string())
    });
    let commit = resolve_commit(&repo, branch)
        .map_err(|e| format!("failed to resolve branch {label:?}: {e}"))?;
    let sha = commit.id().to_string();
    let message = commit
        .message_raw_sloppy()
        .to_string();
    let file = match file {
        Some(path) => {
            let tree = commit.tree().map_err(|e| format!("failed to read commit tree: {e}"))?;
            let entry = tree
                .lookup_entry_by_path(path)
                .map_err(|e| format!("failed to read repository tree: {e}"))?
                .ok_or_else(|| format!("{path} not found on branch {label}"))?;
            let object = entry.object().map_err(|e| format!("failed to read {path}: {e}"))?;
            if object.data.len() > MAX_FILE_BYTES {
                return Err(format!("{path} is larger than {MAX_FILE_BYTES} bytes"));
            }
            Some(String::from_utf8(object.data.clone()).map_err(|_| format!("{path} is not UTF-8"))?)
        }
        None => None,
    };
    Ok(Snapshot { sha, message, branch: label, file })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_paths_outside_the_repository() {
        for bad in ["", "/etc/passwd", "../x.js", "a/../b.js", "a//b.js", "./a.js", "a\\b.js"] {
            assert!(validate_path(bad).is_err(), "{bad}");
        }
        for good in ["pipelines.js", "ci/build.js", ".ci/pipelines.js"] {
            assert!(validate_path(good).is_ok(), "{good}");
        }
    }
}
