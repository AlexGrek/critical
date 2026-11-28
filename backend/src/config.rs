use std::env;

use dotenvy::dotenv;
use serde::{Deserialize, Serialize};

use crate::error::AppError;

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct RuntimeConfig {
    pub user_login_allowed: bool,
}

#[derive(Clone, Debug)]
pub struct AppConfig {
    pub jwt_secret: String,
    pub project_secrets_key: Option<std::sync::Arc<ring::aead::LessSafeKey>>,
    /// OffloadMQ server root and client API key. Pipelines are disabled without both.
    pub offloadmq_url: Option<String>,
    pub offloadmq_api_key: Option<String>,
    pub pipelines: crate::services::pipelines::PipelineSettings,
    pub database_connection_string: String,
    pub database_name: String,
    pub database_user: String,
    pub database_password: String,
    pub client_api_keys: Vec<String>,
    pub host: String,
    pub port: u16,
    pub root_password: String,
    pub jwt_expiry_days: u64,
    pub cors_allowed_origins: Vec<String>,
    // Object store
    pub object_store_backend: String,
    pub object_store_path: String,
    pub object_store_url: String,
    pub object_store_bucket: String,
    pub object_store_key: String,
    pub object_store_secret: String,
    pub object_store_region: String,
}

impl AppConfig {
    pub fn runtime_from_env() -> Result<RuntimeConfig, AppError> {
        // Load .env file if it exists
        dotenv().ok();

        let allow_user_reg = env::var("API_ALLOW_USER_REGISTRATION")
            .map(|s| s.to_lowercase().contains("true"))
            .unwrap_or(true);

        Ok(RuntimeConfig {
            user_login_allowed: allow_user_reg,
        })
    }

    pub fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        // Load .env file if it exists
        dotenv().ok();

        let jwt_secret = env::var("JWT_SECRET")
            .unwrap_or_else(|_| "default_jwt_secret_change_in_production".to_string());
        let project_secrets_key = match env::var("PROJECT_SECRETS_KEY") {
            Ok(value) if !value.is_empty() => {
                Some(std::sync::Arc::new(
                    crate::controllers::project_secret_controller::parse_key(&value)?,
                ))
            }
            Ok(_) | Err(env::VarError::NotPresent) => None,
            Err(error) => return Err(error.into()),
        };

        let database_connection_string =
            env::var("DB_CONNECTION_STRING").unwrap_or_else(|_| "./data".to_string());
        
        let database_name =
            env::var("DB_NAME").unwrap_or_else(|_| "unnamed".to_string());

        let database_user =
            env::var("DB_USER").unwrap_or_else(|_| "root".to_string());

        let database_password =
            env::var("DB_PASSWORD").unwrap_or_else(|_| String::new());

        let client_api_keys = env::var("CLIENT_API_KEYS")
            .unwrap_or_else(|_| String::new())
            .split(':')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect();

        let root_password = env::var("ROOT_PASSWORD")
            .unwrap_or_else(|_| "changeme".to_string());

        let jwt_expiry_days = env::var("JWT_EXPIRY_DAYS")
            .unwrap_or_else(|_| "90".to_string())
            .parse::<u64>()?;

        let host = env::var("HOST").unwrap_or_else(|_| "0.0.0.0".to_string());

        let port = env::var("PORT")
            .unwrap_or_else(|_| "3069".to_string())
            .parse::<u16>()?;

        let cors_allowed_origins = env::var("CORS_ALLOWED_ORIGINS")
            .unwrap_or_else(|_| String::new())
            .split(',')
            .filter(|s| !s.is_empty())
            .map(|s| s.trim().to_string())
            .collect();

        let object_store_backend =
            env::var("OBJECT_STORE_BACKEND").unwrap_or_else(|_| String::new());
        let object_store_path =
            env::var("OBJECT_STORE_PATH").unwrap_or_else(|_| "./data".to_string());
        let object_store_url =
            env::var("OBJECT_STORE_URL").unwrap_or_else(|_| String::new());
        let object_store_bucket =
            env::var("OBJECT_STORE_BUCKET").unwrap_or_else(|_| String::new());
        let object_store_key =
            env::var("OBJECT_STORE_KEY").unwrap_or_else(|_| String::new());
        let object_store_secret =
            env::var("OBJECT_STORE_SECRET").unwrap_or_else(|_| String::new());
        let non_empty = |name: &str| env::var(name).ok().filter(|v| !v.trim().is_empty());
        let offloadmq_url = non_empty("OFFLOADMQ_URL");
        let offloadmq_api_key = non_empty("OFFLOADMQ_API_KEY");
        let number = |name: &str, default: u64| -> Result<u64, Box<dyn std::error::Error>> {
            match non_empty(name) {
                Some(v) => v.parse().map_err(|_| format!("{name} must be a non-negative integer").into()),
                None => Ok(default),
            }
        };
        let pipeline_defaults = crate::services::pipelines::PipelineSettings::default();
        let pipelines = crate::services::pipelines::PipelineSettings {
            max_concurrent_runs: number("PIPELINE_MAX_CONCURRENT_RUNS", pipeline_defaults.max_concurrent_runs as u64)?.max(1) as usize,
            shell_timeout_secs: number("PIPELINE_SHELL_TIMEOUT_SECS", pipeline_defaults.shell_timeout_secs)?,
            max_wait_secs: number("PIPELINE_MAX_WAIT_SECS", pipeline_defaults.max_wait_secs)?,
            poll_interval: std::time::Duration::from_millis(
                number("PIPELINE_POLL_INTERVAL_MS", pipeline_defaults.poll_interval.as_millis() as u64)?.max(50),
            ),
            step_fuel: pipeline_defaults.step_fuel,
        };

        let object_store_region =
            env::var("OBJECT_STORE_REGION").unwrap_or_else(|_| "us-east-1".to_string());

        Ok(Self {
            jwt_secret,
            project_secrets_key,
            offloadmq_url,
            offloadmq_api_key,
            pipelines,
            database_connection_string,
            database_name,
            database_user,
            database_password,
            client_api_keys,
            cors_allowed_origins,
            host,
            port,
            root_password,
            jwt_expiry_days,
            object_store_backend,
            object_store_path,
            object_store_url,
            object_store_bucket,
            object_store_key,
            object_store_secret,
            object_store_region,
        })
    }
}
