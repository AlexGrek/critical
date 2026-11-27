use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// An entry in the OffloadMQ Agent V2 shell job's `credentials` list.
#[derive(Serialize, Deserialize)]
pub struct AgentCredential {
    pub name: String,
    #[serde(rename = "as", default)]
    pub delivery: CredentialDelivery,
    #[serde(default = "default_mask")]
    pub mask: bool,
    #[serde(flatten)]
    pub source: CredentialSource,
}

fn default_mask() -> bool {
    true
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CredentialDelivery {
    #[default]
    Env,
    File,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", deny_unknown_fields)]
pub enum CredentialSource {
    Value {
        value: String,
    },
    Map {
        values: BTreeMap<String, String>,
    },
    LoginPassword {
        login: String,
        password: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        login_var: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        password_var: Option<String>,
    },
    AgentEnv {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
    },
    AgentFile {
        path: String,
    },
    AgentCmd {
        command: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_secs: Option<i64>,
    },
}

impl CredentialSource {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Value { .. } => "value",
            Self::Map { .. } => "map",
            Self::LoginPassword { .. } => "login_password",
            Self::AgentEnv { .. } => "agent_env",
            Self::AgentFile { .. } => "agent_file",
            Self::AgentCmd { .. } => "agent_cmd",
        }
    }
}
