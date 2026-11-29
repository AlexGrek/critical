use std::sync::Arc;

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use crit_shared::project_secrets::{AgentCredential, CredentialDelivery, CredentialSource};
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use serde_json::{Value, json};

use crate::{error::AppError, middleware::auth::Auth};

use super::gitops_controller::{KindController, filter_to_brief, inject_create_defaults};

const METADATA: &[&str] = &[
    "id",
    "project",
    "name",
    "type",
    "as",
    "mask",
    "state",
    "hash_code",
];

pub fn parse_key(encoded: &str) -> anyhow::Result<LessSafeKey> {
    let invalid = || anyhow::anyhow!("PROJECT_SECRETS_KEY must be a base64-encoded 32-byte key");
    let bytes = STANDARD.decode(encoded).map_err(|_| invalid())?;
    let key = UnboundKey::new(&AES_256_GCM, &bytes).map_err(|_| invalid())?;
    Ok(LessSafeKey::new(key))
}

pub struct ProjectSecretController {
    key: Option<Arc<LessSafeKey>>,
}

impl ProjectSecretController {
    pub fn new(key: Option<Arc<LessSafeKey>>) -> Self {
        Self { key }
    }

    /// Decrypt the credential of a stored `secrets` document.
    pub fn reveal(&self, doc: &Value) -> Result<AgentCredential, AppError> {
        let key = self.key.as_deref().ok_or_else(|| {
            AppError::Internal(anyhow::anyhow!(
                "PROJECT_SECRETS_KEY is required to read project secrets"
            ))
        })?;
        let doc_key = doc["_key"].as_str().unwrap_or_default();
        let envelope = doc["credential_v1"].as_str().unwrap_or_default();
        open(key, doc_key, envelope).map_err(AppError::Internal)
    }
}

fn env_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn validate(credential: &AgentCredential) -> Result<(), AppError> {
    let name = credential.name.as_str();
    if name.trim().is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
        return Err(AppError::bad_request(
            "credential name must be 1–128 bytes without control characters",
        ));
    }
    let valid_env_value =
        |value: &str| credential.delivery == CredentialDelivery::File || !value.contains('\0');

    match &credential.source {
        CredentialSource::Map { values } => {
            if values.is_empty() || !values.keys().all(|key| env_name(key)) {
                return Err(AppError::bad_request(
                    "values must have at least one valid environment variable key",
                ));
            }
            if !values.values().all(|value| valid_env_value(value)) {
                return Err(AppError::bad_request(
                    "environment values cannot contain NUL bytes",
                ));
            }
        }
        CredentialSource::LoginPassword {
            login,
            password,
            login_var,
            password_var,
        } => {
            let default_login = format!("{name}_LOGIN");
            let default_password = format!("{name}_PASSWORD");
            let effective_login = login_var
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&default_login);
            let effective_password = password_var
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&default_password);
            if !env_name(effective_login)
                || !env_name(effective_password)
                || effective_login == effective_password
            {
                return Err(AppError::bad_request(
                    "login and password must use distinct, valid environment variables",
                ));
            }
            if !valid_env_value(login) || !valid_env_value(password) {
                return Err(AppError::bad_request(
                    "environment values cannot contain NUL bytes",
                ));
            }
        }
        source => {
            if !env_name(name) {
                return Err(AppError::bad_request(
                    "credential name must be a valid environment variable",
                ));
            }
            match source {
                CredentialSource::Value { value } if !valid_env_value(value) => {
                    return Err(AppError::bad_request(
                        "environment values cannot contain NUL bytes",
                    ));
                }
                CredentialSource::AgentEnv { from: Some(from) } if from.contains('\0') => {
                    return Err(AppError::bad_request(
                        "agent environment source cannot contain a NUL byte",
                    ));
                }
                CredentialSource::AgentFile { path } if path.is_empty() || path.contains('\0') => {
                    return Err(AppError::bad_request(
                        "agent file path must be nonempty and cannot contain a NUL byte",
                    ));
                }
                CredentialSource::AgentCmd { command, .. }
                    if command.trim().is_empty() || command.contains('\0') =>
                {
                    return Err(AppError::bad_request(
                        "agent command must be nonempty and cannot contain a NUL byte",
                    ));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// v1 envelope: base64(random 12-byte nonce || ciphertext || GCM tag).
/// The document key authenticates the project and secret identity.
fn seal(
    key: &LessSafeKey,
    doc_key: &str,
    credential: &AgentCredential,
) -> Result<String, AppError> {
    let crypto_error = || AppError::Internal(anyhow::anyhow!("could not encrypt project secret"));
    let mut nonce = [0; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| crypto_error())?;
    let mut ciphertext = serde_json::to_vec(credential).map_err(|_| crypto_error())?;
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(doc_key.as_bytes()),
        &mut ciphertext,
    )
    .map_err(|_| crypto_error())?;
    let mut envelope = nonce.to_vec();
    envelope.extend_from_slice(&ciphertext);
    Ok(STANDARD.encode(envelope))
}

/// Decrypt a `credential_v1` envelope sealed by `seal` for the document `doc_key`.
pub fn open(key: &LessSafeKey, doc_key: &str, envelope: &str) -> anyhow::Result<AgentCredential> {
    let invalid = || anyhow::anyhow!("project secret {doc_key} could not be decrypted");
    let bytes = STANDARD.decode(envelope).map_err(|_| invalid())?;
    if bytes.len() < NONCE_LEN {
        return Err(invalid());
    }
    let (nonce, ciphertext) = bytes.split_at(NONCE_LEN);
    let mut ciphertext = ciphertext.to_vec();
    let plaintext = key
        .open_in_place(
            Nonce::try_assume_unique_for_key(nonce).map_err(|_| invalid())?,
            Aad::from(doc_key.as_bytes()),
            &mut ciphertext,
        )
        .map_err(|_| invalid())?;
    serde_json::from_slice(plaintext).map_err(|_| invalid())
}

#[async_trait]
impl KindController for ProjectSecretController {
    async fn can_read(&self, _: &str, _: Option<&Value>) -> Result<bool, AppError> {
        Ok(false)
    }

    async fn can_write(&self, _: &str, _: Option<&Value>) -> Result<bool, AppError> {
        Ok(false)
    }

    fn is_scoped(&self) -> bool {
        true
    }

    fn project_acl_scope(&self) -> Option<&'static str> {
        Some("secrets")
    }

    fn scoped_db_key(&self, project: &str, id: &str) -> String {
        format!("{project}:{id}")
    }

    fn prepare_create(&self, body: &mut Value, user: &str) {
        if let Some(obj) = body.as_object_mut() {
            obj.remove("state");
        }
        inject_create_defaults(body, user);
    }

    fn to_internal(&self, mut body: Value, _: &Auth) -> Result<Value, AppError> {
        let id = body.get("id").and_then(Value::as_str).unwrap_or_default();
        if id.is_empty()
            || id.len() > 96
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(AppError::bad_request(
                "secret ID must be 1–96 letters, digits, underscores or hyphens",
            ));
        }
        let project = body
            .get("project")
            .and_then(Value::as_str)
            .ok_or_else(|| AppError::bad_request("project is required"))?;
        let doc_key = self.scoped_db_key(project, id);
        if doc_key.len() > 254 {
            return Err(AppError::bad_request(
                "combined project and secret ID is too long",
            ));
        }
        let mut doc = json!({ "_key": doc_key, "project": project, "id": id });
        let credential = body
            .as_object_mut()
            .and_then(|obj| obj.remove("credential"))
            .ok_or_else(|| AppError::bad_request("credential is required"))?;
        // Serde errors can include values from malformed input.
        let credential: AgentCredential = serde_json::from_value(credential).map_err(|_| {
            AppError::bad_request("invalid credential fields for the selected type")
        })?;
        validate(&credential)?;
        let key = self.key.as_deref().ok_or_else(|| {
            AppError::Internal(anyhow::anyhow!(
                "PROJECT_SECRETS_KEY is required to store project secrets"
            ))
        })?;
        doc["credential_v1"] = json!(seal(key, &doc_key, &credential)?);
        doc["name"] = json!(credential.name);
        doc["type"] = json!(credential.source.kind());
        doc["as"] = json!(credential.delivery);
        doc["mask"] = json!(credential.mask);
        if let Some(state) = body.get("state") {
            doc["state"] = state.clone();
        }
        Ok(doc)
    }

    fn to_external(&self, doc: Value) -> Value {
        filter_to_brief(doc, METADATA)
    }

    fn list_projection_fields(&self) -> Option<&'static [&'static str]> {
        Some(&[
            "_key",
            "id",
            "project",
            "name",
            "type",
            "as",
            "mask",
            "state",
            "hash_code",
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_round_trips_and_is_bound_to_the_secret_identity() {
        let key = parse_key(&STANDARD.encode([9; 32])).unwrap();
        let credential: AgentCredential = serde_json::from_value(json!({
            "type": "map", "name": "Deploy bundle", "values": { "TOKEN": "dummy-token" },
            "as": "file", "mask": false
        }))
        .unwrap();
        validate(&credential).unwrap();
        let envelope = seal(&key, "project_a:deploy", &credential).unwrap();
        assert_ne!(
            envelope,
            seal(&key, "project_a:deploy", &credential).unwrap()
        );

        let open = |identity: &str| {
            let bytes = STANDARD.decode(&envelope).unwrap();
            let (nonce, ciphertext) = bytes.split_at(NONCE_LEN);
            let mut ciphertext = ciphertext.to_vec();
            let plaintext = key.open_in_place(
                Nonce::try_assume_unique_for_key(nonce).unwrap(),
                Aad::from(identity.as_bytes()),
                &mut ciphertext,
            )?;
            Ok::<Value, ring::error::Unspecified>(serde_json::from_slice(plaintext).unwrap())
        };
        assert!(open("project_b:deploy").is_err());
        assert_eq!(
            serde_json::to_value(super::open(&key, "project_a:deploy", &envelope).unwrap()).unwrap(),
            serde_json::to_value(&credential).unwrap()
        );
        assert!(super::open(&key, "project_b:deploy", &envelope).is_err());
        assert_eq!(
            open("project_a:deploy").unwrap(),
            serde_json::to_value(&credential).unwrap()
        );
    }
}
