//! Queries used by the pipeline engine.

use std::collections::HashMap;

use anyhow::Result;
use serde_json::{Value, json};

use super::ArangoDb;

impl ArangoDb {
    /// Store the full (already masked) log of one shell call, replacing the previous text.
    #[allow(clippy::too_many_arguments)]
    pub async fn pipeline_log_put(
        &self,
        key: &str,
        project: &str,
        run: &str,
        step: usize,
        call: usize,
        log: &str,
        done: bool,
    ) -> Result<()> {
        let query = r#"
            UPSERT { _key: @key }
            INSERT @doc
            REPLACE @doc
            IN pipeline_logs
        "#;
        let vars = HashMap::from([
            ("key", json!(key)),
            (
                "doc",
                json!({
                    "_key": key, "project": project, "run": run,
                    "step": step, "call": call, "log": log, "done": done,
                }),
            ),
        ]);
        super::upsert_with_retry(|| {
            let vars = vars.clone();
            async move { self.aql::<Value>(query, vars).await.map(|_| ()) }
        })
        .await
    }

    /// Runs that never reached a terminal status.
    pub async fn unfinished_pipeline_runs(&self) -> Result<Vec<Value>> {
        let query = r#"
            FOR doc IN pipeline_runs
                FILTER doc.deletion == null AND doc.status IN ["queued", "running"]
                RETURN UNSET(doc, "script")
        "#;
        self.aql(query, HashMap::new()).await
    }

    /// Raw `secrets` documents of a project, including their encrypted envelopes.
    pub async fn project_secret_docs(&self, project: &str) -> Result<Vec<Value>> {
        let query = r#"
            FOR doc IN secrets
                FILTER doc.project == @project AND doc.deletion == null
                SORT doc._key ASC
                RETURN doc
        "#;
        self.aql(query, HashMap::from([("project", json!(project))])).await
    }
}
