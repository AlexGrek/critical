//! `cr1t secrets reveal`: decrypt one project secret.
//!
//! Plain CRUD (list/get/describe/delete, `apply`) goes through the generic scoped helpers.

use std::io::{IsTerminal, Write};

use anyhow::{Context, Result, bail};
use crit_shared::project_secrets::{AgentCredential, CredentialSource};
use serde_json::json;

use crate::{OutputFormat, api, context};

use super::gitops::print_table;

/// One readable part of a credential: the field that selects it, the variable it ends up
/// in (or what it points at on the agent), and its value.
#[derive(Debug, PartialEq)]
struct Part {
    field: String,
    label: String,
    value: String,
}

fn part(field: &str, label: impl Into<String>, value: &str) -> Part {
    Part { field: field.to_string(), label: label.into(), value: value.to_string() }
}

fn parts(credential: &AgentCredential) -> Vec<Part> {
    let name = &credential.name;
    match &credential.source {
        CredentialSource::Value { value } => vec![part("value", name, value)],
        CredentialSource::Map { values } => values.iter().map(|(key, value)| part(key, key, value)).collect(),
        CredentialSource::LoginPassword { login, password, login_var, password_var } => {
            let var = |custom: &Option<String>, suffix: &str| {
                custom.clone().filter(|v| !v.is_empty()).unwrap_or_else(|| format!("{name}_{suffix}"))
            };
            vec![
                part("login", var(login_var, "LOGIN"), login),
                part("password", var(password_var, "PASSWORD"), password),
            ]
        }
        CredentialSource::AgentEnv { from } => {
            vec![part("from", "agent environment variable", from.as_deref().unwrap_or(name))]
        }
        CredentialSource::AgentFile { path } => vec![part("path", "file on the agent", path)],
        CredentialSource::AgentCmd { command, .. } => vec![part("command", "command on the agent", command)],
    }
}

/// Pick the part named by `field` (a source field or a variable name), or the only part.
fn select<'a>(parts: &'a [Part], field: Option<&str>) -> Result<&'a Part> {
    let choices = || parts.iter().map(|p| p.field.as_str()).collect::<Vec<_>>().join(", ");
    match field {
        Some(field) => parts
            .iter()
            .find(|p| p.field == field)
            .or_else(|| parts.iter().find(|p| p.label == field))
            .with_context(|| format!("no field `{field}` in this secret; choose one of: {}", choices())),
        None if parts.len() == 1 => Ok(&parts[0]),
        None => bail!("this secret has several values; pick one with --field ({})", choices()),
    }
}

/// `cr1t secrets -p P reveal ID [-o yaml|json|table] [--raw] [--field F]`
pub async fn reveal(project: &str, id: &str, output: OutputFormat, raw: bool, field: Option<&str>) -> Result<()> {
    let ctx = context::require_current()?;
    let response = api::reveal_secret(&ctx.url, &ctx.token, project, id).await?;
    let credential_json = response.get("credential").cloned().context("response has no credential")?;
    let credential: AgentCredential =
        serde_json::from_value(credential_json.clone()).context("unreadable credential in response")?;
    let parts = parts(&credential);

    if raw || field.is_some() {
        let value = &select(&parts, field)?.value;
        let mut stdout = std::io::stdout();
        stdout.write_all(value.as_bytes())?;
        // Keep the value byte-exact when piped; end the line on a terminal.
        if stdout.is_terminal() && !value.ends_with('\n') {
            stdout.write_all(b"\n")?;
        }
        return Ok(());
    }

    match output {
        OutputFormat::Table => {
            let rows: Vec<Vec<String>> = parts
                .iter()
                .map(|p| vec![p.label.clone(), p.value.replace('\n', "\\n")])
                .collect();
            print_table(&["VARIABLE", "VALUE"], &rows);
        }
        // Ready for `cr1t apply` after editing.
        OutputFormat::Yaml => print!(
            "{}",
            serde_yaml::to_string(&json!({
                "kind": "secret",
                "project": project,
                "id": id,
                "credential": credential_json,
            }))?
        ),
        OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&response)?),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn credential(value: Value) -> AgentCredential {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn login_password_parts_use_default_or_custom_variables() {
        let login = parts(&credential(json!({
            "name": "REGISTRY", "type": "login_password", "login": "bot", "password": "pw", "password_var": "REG_PW"
        })));
        assert_eq!(login, vec![part("login", "REGISTRY_LOGIN", "bot"), part("password", "REG_PW", "pw")]);
        assert_eq!(select(&login, Some("password")).unwrap().value, "pw");
        assert_eq!(select(&login, Some("REGISTRY_LOGIN")).unwrap().value, "bot");
        assert!(select(&login, None).unwrap_err().to_string().contains("login, password"));
        assert!(select(&login, Some("nope")).is_err());
    }

    #[test]
    fn single_value_needs_no_field() {
        let single = parts(&credential(json!({ "name": "TOKEN", "type": "value", "value": "a\nb" })));
        assert_eq!(select(&single, None).unwrap().value, "a\nb");
        let map = parts(&credential(json!({ "name": "AWS", "type": "map", "values": { "B": "2", "A": "1" } })));
        assert_eq!(map.iter().map(|p| p.field.as_str()).collect::<Vec<_>>(), ["A", "B"]);
        assert_eq!(select(&map, Some("B")).unwrap().value, "2");
    }
}
