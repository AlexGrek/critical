//! Build what `checkout()` adds to a step: git commands for `_PRE_SCRIPT`, plus the
//! credentials and environment every later shell call needs to fetch from the repository.
//!
//! Commands contain only validated literals (URL, branch, commit, path), so they need no
//! quoting and read the same in sh, bash, zsh and PowerShell. Secrets never appear in the
//! commands: they travel as OffloadMQ credentials, which the agent masks in logs.

use std::collections::BTreeMap;

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

/// Repository authentication collected from every `checkout()` in a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitAuth {
    /// HTTPS token, sent as an `Authorization` header scoped to the repository URL.
    Token { url: String, token: String },
    /// SSH private key, written to a per-task file by the agent.
    SshKey { key: String },
}

/// The git commands that check out `sha` into `path` (relative to the workspace).
pub fn script(url: &str, branch: &str, sha: &str, path: &str) -> Result<String, String> {
    validate_url(url)?;
    validate_sha(sha)?;
    validate_path(path)?;
    if !branch.is_empty() {
        validate_branch(branch)?;
    }
    let switch = if branch.is_empty() {
        "--detach FETCH_HEAD".to_string()
    } else {
        format!("-B {branch} FETCH_HEAD")
    };
    Ok(format!(
        "git init -q {path}\n\
         git -C {path} remote add origin {url}\n\
         git -C {path} fetch -q --depth 1 origin {sha}\n\
         git -C {path} checkout -q {switch}\n"
    ))
}

/// OffloadMQ credentials and plain env vars for the collected auth entries.
pub fn auth_payload(auths: &[GitAuth]) -> (Vec<Value>, BTreeMap<String, String>) {
    let mut credentials = Vec::new();
    let mut env = BTreeMap::new();

    let tokens: Vec<_> = auths
        .iter()
        .filter_map(|a| match a {
            GitAuth::Token { url, token } => Some((url, token)),
            GitAuth::SshKey { .. } => None,
        })
        .collect();
    if !tokens.is_empty() {
        // git reads GIT_CONFIG_COUNT/KEY_n/VALUE_n as extra config (git >= 2.31).
        let mut values = BTreeMap::new();
        values.insert("GIT_CONFIG_COUNT".to_string(), tokens.len().to_string());
        for (i, (url, token)) in tokens.iter().enumerate() {
            let basic = STANDARD.encode(format!("x-access-token:{token}"));
            values.insert(format!("GIT_CONFIG_KEY_{i}"), format!("http.{url}.extraheader"));
            values.insert(format!("GIT_CONFIG_VALUE_{i}"), format!("AUTHORIZATION: basic {basic}"));
        }
        credentials.push(json!({ "name": "CRIT_GIT_HTTP_AUTH", "type": "map", "values": values }));
    }

    let mut identities = Vec::new();
    for (i, key) in auths
        .iter()
        .filter_map(|a| match a {
            GitAuth::SshKey { key } => Some(key),
            GitAuth::Token { .. } => None,
        })
        .enumerate()
    {
        let name = format!("CRIT_GIT_SSH_KEY_{i}");
        let mut key = key.clone();
        if !key.ends_with('\n') {
            key.push('\n');
        }
        credentials.push(json!({ "name": name, "type": "value", "value": key, "as": "file" }));
        identities.push(format!("-i \"${name}\""));
    }
    if !identities.is_empty() {
        // git runs GIT_SSH_COMMAND through sh, so the key-file variables expand there.
        env.insert(
            "GIT_SSH_COMMAND".to_string(),
            format!(
                "ssh -o IdentitiesOnly=yes -o StrictHostKeyChecking=accept-new -o UserKnownHostsFile=/dev/null {}",
                identities.join(" ")
            ),
        );
    }
    (credentials, env)
}

fn validate_url(url: &str) -> Result<(), String> {
    let ok = !url.is_empty()
        && !url.starts_with('-')
        && url
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._~:/@+=-".contains(&b));
    ok.then_some(())
        .ok_or_else(|| format!("repository URL {url:?} contains characters checkout() cannot pass to git safely"))
}

fn validate_branch(branch: &str) -> Result<(), String> {
    let ok = !branch.starts_with('-')
        && !branch.contains("..")
        && branch
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._/+-".contains(&b));
    ok.then_some(()).ok_or_else(|| format!("invalid branch name {branch:?}"))
}

pub fn validate_sha(sha: &str) -> Result<(), String> {
    let ok = matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit());
    ok.then_some(())
        .ok_or_else(|| format!("commit {sha:?} must be a full 40- or 64-character hex SHA"))
}

fn validate_path(path: &str) -> Result<(), String> {
    if path == "." {
        return Ok(());
    }
    let ok = !path.is_empty()
        && !path.starts_with(['/', '-'])
        && path.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b));
    ok.then_some(())
        .ok_or_else(|| format!("checkout path {path:?} must be a relative path inside the workspace"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn builds_a_literal_fetch_of_one_commit() {
        let s = script("https://github.com/acme/app.git", "main", SHA, ".").unwrap();
        assert_eq!(
            s,
            format!(
                "git init -q .\ngit -C . remote add origin https://github.com/acme/app.git\n\
                 git -C . fetch -q --depth 1 origin {SHA}\ngit -C . checkout -q -B main FETCH_HEAD\n"
            )
        );
        let detached = script("git@github.com:acme/app.git", "", SHA, "src/app").unwrap();
        assert!(detached.contains("git -C src/app checkout -q --detach FETCH_HEAD"));
    }

    #[test]
    fn rejects_values_that_would_need_shell_quoting() {
        assert!(script("https://x.com/a b", "main", SHA, ".").is_err());
        assert!(script("https://x.com/$(id)", "main", SHA, ".").is_err());
        assert!(script("https://x.com/%PATH%", "main", SHA, ".").is_err());
        assert!(script("-uhttps://x", "main", SHA, ".").is_err());
        assert!(script("https://x.com/a", "main;rm", SHA, ".").is_err());
        assert!(script("https://x.com/a", "--force", SHA, ".").is_err());
        assert!(script("https://x.com/a", "main", "abc", ".").is_err());
        assert!(script("https://x.com/a", "main", SHA, "../up").is_err());
        assert!(script("https://x.com/a", "main", SHA, "/abs").is_err());
        assert!(script("https://x.com/a", "feature/x-1.2", SHA, "lib").is_ok());
    }

    #[test]
    fn auth_is_delivered_as_masked_credentials() {
        let (creds, env) = auth_payload(&[
            GitAuth::Token { url: "https://github.com/a/b.git".into(), token: "tok".into() },
            GitAuth::SshKey { key: "KEY".into() },
        ]);
        assert_eq!(creds.len(), 2);
        assert_eq!(creds[0]["values"]["GIT_CONFIG_COUNT"], "1");
        assert_eq!(creds[0]["values"]["GIT_CONFIG_KEY_0"], "http.https://github.com/a/b.git.extraheader");
        assert_eq!(
            creds[0]["values"]["GIT_CONFIG_VALUE_0"],
            format!("AUTHORIZATION: basic {}", STANDARD.encode("x-access-token:tok"))
        );
        assert_eq!(creds[1]["as"], "file");
        assert_eq!(creds[1]["value"], "KEY\n");
        assert!(env["GIT_SSH_COMMAND"].contains("-i \"$CRIT_GIT_SSH_KEY_0\""));
        assert_eq!(auth_payload(&[]), (vec![], BTreeMap::new()));
    }
}
