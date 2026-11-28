//! Find steps and pipelines in a pipeline script without running it.
//!
//! Steps are top-level function declarations. A pipeline is a top-level array of step
//! names, either assigned (`SHIP = [test, ship]`) or declared (`const SHIP = [test, ship]`).
//! Arrays that name no steps are ordinary data and are ignored.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::pipeline_js::{JavaScriptError, JavaScriptSandbox};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovered {
    /// Step function names in source order.
    pub steps: Vec<String>,
    pub pipelines: BTreeMap<String, Vec<String>>,
}

impl Discovered {
    /// The steps an entry runs: a pipeline's list, or a single step run on its own.
    pub fn entry_steps(&self, entry: &str) -> Option<Vec<String>> {
        if let Some(steps) = self.pipelines.get(entry) {
            return Some(steps.clone());
        }
        self.steps.iter().any(|s| s == entry).then(|| vec![entry.to_string()])
    }
}

pub fn discover(sandbox: &JavaScriptSandbox, source: &str) -> Result<Discovered, String> {
    let ast = sandbox.parse_module(source).map_err(|e| match e {
        JavaScriptError::Parse(message) => format!("syntax error: {message}"),
        other => other.to_string(),
    })?;
    let ast: Value = serde_json::from_str(&ast).map_err(|_| "parser returned invalid JSON".to_string())?;
    let body = ast["body"].as_array().cloned().unwrap_or_default();

    let mut steps = Vec::new();
    for node in &body {
        if node["type"] == "FunctionDeclaration" {
            if node["async"] == true || node["generator"] == true {
                return Err(format!(
                    "step {} must be a plain synchronous function",
                    node["id"]["name"].as_str().unwrap_or("?")
                ));
            }
            if let Some(name) = node["id"]["name"].as_str() {
                if steps.iter().any(|s| s == name) {
                    return Err(format!("step {name} is declared more than once"));
                }
                steps.push(name.to_string());
            }
        }
    }

    let mut pipelines = BTreeMap::new();
    for node in &body {
        for (name, array) in array_bindings(node) {
            let Some(names) = identifier_list(array) else {
                continue;
            };
            if !names.iter().any(|n| steps.contains(n)) {
                continue;
            }
            if let Some(unknown) = names.iter().find(|n| !steps.contains(n)) {
                return Err(format!(
                    "pipeline {name} lists {unknown}, which is not a top-level function"
                ));
            }
            if pipelines.insert(name.clone(), names).is_some() {
                return Err(format!("pipeline {name} is defined more than once"));
            }
        }
    }

    Ok(Discovered { steps, pipelines })
}

/// `NAME = [...]` and `const/let/var NAME = [...]` at the top level.
fn array_bindings(node: &Value) -> Vec<(String, &Value)> {
    let mut out = Vec::new();
    match node["type"].as_str() {
        Some("ExpressionStatement") => {
            let expr = &node["expression"];
            if expr["type"] == "AssignmentExpression"
                && expr["operator"] == "="
                && expr["left"]["type"] == "Identifier"
                && expr["right"]["type"] == "ArrayExpression"
            {
                if let Some(name) = expr["left"]["name"].as_str() {
                    out.push((name.to_string(), &expr["right"]));
                }
            }
        }
        Some("VariableDeclaration") => {
            for decl in node["declarations"].as_array().into_iter().flatten() {
                if decl["id"]["type"] == "Identifier" && decl["init"]["type"] == "ArrayExpression" {
                    if let Some(name) = decl["id"]["name"].as_str() {
                        out.push((name.to_string(), &decl["init"]));
                    }
                }
            }
        }
        _ => {}
    }
    out
}

/// Element names when every element is a plain identifier.
fn identifier_list(array: &Value) -> Option<Vec<String>> {
    let elements = array["elements"].as_array()?;
    if elements.is_empty() {
        return None;
    }
    elements
        .iter()
        .map(|el| {
            (el["type"] == "Identifier")
                .then(|| el["name"].as_str().map(str::to_string))
                .flatten()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline_js::shared_sandbox;

    fn run(source: &str) -> Result<Discovered, String> {
        discover(shared_sandbox(), source)
    }

    #[test]
    fn finds_steps_and_both_pipeline_forms() {
        let found = run(r#"
            function test() { checkout(); run("task test") }
            function ship() { checkout(); run("task ship") }
            function helper() {}
            SHIP = [test, ship];
            const QUICK = [test], DATA = [1, 2];
            let names = ["a"];
            var EMPTY = [];
        "#)
        .unwrap();
        assert_eq!(found.steps, vec!["test", "ship", "helper"]);
        assert_eq!(found.pipelines.len(), 2);
        assert_eq!(found.pipelines["SHIP"], vec!["test", "ship"]);
        assert_eq!(found.pipelines["QUICK"], vec!["test"]);
        assert_eq!(found.entry_steps("SHIP").unwrap(), vec!["test", "ship"]);
        assert_eq!(found.entry_steps("helper").unwrap(), vec!["helper"]);
        assert!(found.entry_steps("nope").is_none());
    }

    #[test]
    fn nested_functions_and_inner_arrays_are_not_steps_or_pipelines() {
        let found = run("function outer() { function inner() {} const X = [inner]; }").unwrap();
        assert_eq!(found.steps, vec!["outer"]);
        assert!(found.pipelines.is_empty());
    }

    #[test]
    fn reports_invalid_definitions() {
        assert!(run("function a() {}\nP = [a, missing];").unwrap_err().contains("missing"));
        assert!(run("function a() {}\nP = [a];\nP = [a];").unwrap_err().contains("more than once"));
        assert!(run("function a() {}\nfunction a() {}").unwrap_err().contains("more than once"));
        assert!(run("async function a() {}").unwrap_err().contains("synchronous"));
        assert!(run("function a( {").unwrap_err().starts_with("syntax error"));
    }
}
