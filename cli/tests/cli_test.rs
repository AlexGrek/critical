//! CLI integration tests.
//!
//! Tests marked `#[ignore]` require a running backend on localhost:3742 with ArangoDB.
//! Run them via: `task test:cli` (which starts DB + backend automatically)
//! or: `cargo test -p crit-cli --test cli_test -- --include-ignored`
//!
//! Non-ignored tests only touch local context files and need no infrastructure.

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::TempDir;

const BACKEND_URL: &str = "http://localhost:3742";

/// Minimal valid 4x4 RGB PNG (73 bytes) for upload integration tests.
const TEST_PNG_4X4: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 4, 0, 0, 0, 4, 8, 2, 0,
    0, 0, 38, 147, 9, 41, 0, 0, 0, 16, 73, 68, 65, 84, 120, 156, 99, 248, 239, 160, 0, 71, 12, 196,
    113, 0, 72, 162, 21, 241, 254, 42, 5, 198, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

// ─── raw HTTP primitives ──────────────────────────────────────────────────────

fn api_get(token: &str, url: &str) -> reqwest::blocking::Response {
    reqwest::blocking::Client::new()
        .get(url)
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .unwrap_or_else(|e| panic!("GET {} failed: {}", url, e))
}

fn api_post(token: &str, url: &str, body: serde_json::Value) -> reqwest::blocking::Response {
    reqwest::blocking::Client::new()
        .post(url)
        .header("Authorization", format!("Bearer {}", token))
        .json(&body)
        .send()
        .unwrap_or_else(|e| panic!("POST {} failed: {}", url, e))
}

fn api_delete(token: &str, url: &str) {
    let _ = reqwest::blocking::Client::new()
        .delete(url)
        .header("Authorization", format!("Bearer {}", token))
        .send();
}

// ─── auth helpers ─────────────────────────────────────────────────────────────

/// Register a test user via the API directly (bypass CLI).
fn register_user(username: &str, password: &str) {
    let resp = reqwest::blocking::Client::new()
        .post(format!("{}/api/v1/register", BACKEND_URL))
        .json(&serde_json::json!({ "user": username, "password": password }))
        .send()
        .expect("failed to send register request");

    // 201 = created, 409 = already exists (both acceptable)
    assert!(
        resp.status().as_u16() == 201 || resp.status().as_u16() == 409,
        "unexpected register status: {}",
        resp.status()
    );
}

/// Login a user via the API and return JWT token.
fn login_user(username: &str, password: &str) -> String {
    let resp = reqwest::blocking::Client::new()
        .post(format!("{}/api/v1/login", BACKEND_URL))
        .json(&serde_json::json!({ "user": username, "password": password }))
        .send()
        .expect("failed to send login request");

    assert!(
        resp.status().is_success(),
        "login failed: {}",
        resp.status()
    );

    let body: serde_json::Value = resp.json().expect("failed to parse login response");
    body["token"]
        .as_str()
        .expect("token not in response")
        .to_string()
}

// ─── resource helpers ─────────────────────────────────────────────────────────

/// Create a test group via the API.
fn create_group(token: &str, group_id: &str, name: &str) {
    let resp = api_post(
        token,
        &format!("{}/api/v1/global/groups", BACKEND_URL),
        serde_json::json!({ "id": group_id, "name": name, "acl": {} }),
    );
    assert!(
        resp.status().as_u16() == 201 || resp.status().as_u16() == 409,
        "unexpected create group status: {}",
        resp.status()
    );
}

fn cr1t_cmd(home: &TempDir) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cr1t"));
    cmd.env("HOME", home.path());
    cmd
}

fn unique_user() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("clitest{}{:03}", ts % 1_000_000_000, seq)
}

// --- Tests requiring running backend (use `task test:cli`) ---

#[test]
#[ignore]
fn test_login_success() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "testpass123";

    register_user(&user, pass);

    let mut cmd = cr1t_cmd(&home);
    cmd.args(["login", "--url", BACKEND_URL, "--user", &user])
        .write_stdin(format!("{}\n", pass));

    cmd.assert()
        .success()
        .stderr(predicate::str::contains("Logged in successfully"));

    // Verify context file was created
    let ctx_path = home.path().join(".cr1tical").join("context.yaml");
    assert!(ctx_path.exists(), "context.yaml should exist after login");

    let contents = std::fs::read_to_string(&ctx_path).unwrap();
    assert!(
        contents.contains("localhost-3742"),
        "context name should be derived from URL"
    );
}

#[test]
#[ignore]
fn test_login_invalid_credentials() {
    let home = TempDir::new().unwrap();

    let mut cmd = cr1t_cmd(&home);
    cmd.args(["login", "--url", BACKEND_URL, "--user", "nonexistent"])
        .write_stdin("wrongpass\n");

    cmd.assert()
        .failure()
        .stderr(predicate::str::contains("Unauthorized"));
}

#[test]
#[ignore]
fn test_context_list_after_login() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "testpass456";

    register_user(&user, pass);

    // Login first
    cr1t_cmd(&home)
        .args(["login", "--url", BACKEND_URL, "--user", &user])
        .write_stdin(format!("{}\n", pass))
        .assert()
        .success();

    // List contexts
    cr1t_cmd(&home)
        .args(["context", "list"])
        .assert()
        .success()
        .stderr(predicate::str::contains("*"))
        .stderr(predicate::str::contains("localhost-3742"));
}

// --- Tests that need no infrastructure ---

#[test]
fn test_context_use_nonexistent() {
    let home = TempDir::new().unwrap();

    cr1t_cmd(&home)
        .args(["context", "use", "doesnotexist"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not found"));
}

#[test]
fn test_context_list_empty() {
    let home = TempDir::new().unwrap();

    cr1t_cmd(&home)
        .args(["context", "list"])
        .assert()
        .success()
        .stderr(predicate::str::contains("No contexts configured"));
}

// --- Groups and Users commands (require backend) ---

#[test]
#[ignore]
fn test_groups_list() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "testpass789";

    register_user(&user, pass);
    let token = login_user(&user, pass);

    // Create context file manually (avoid interactive login with TTY issues)
    let ctx_dir = home.path().join(".cr1tical");
    std::fs::create_dir_all(&ctx_dir).unwrap();
    let ctx_content = format!(
        "current: localhost-3742\ncontexts:\n- name: localhost-3742\n  url: {}\n  token: {}\n",
        BACKEND_URL, token
    );
    std::fs::write(ctx_dir.join("context.yaml"), ctx_content).unwrap();

    // List groups (should succeed even if empty)
    cr1t_cmd(&home).args(["groups", "list"]).assert().success();
}

#[test]
#[ignore]
fn test_groups_list_with_data() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "testpass999";
    let group_id = format!(
        "g_test{}",
        unique_user().chars().rev().take(6).collect::<String>()
    );
    let group_name = "Test Group";

    register_user(&user, pass);
    let token = login_user(&user, pass);
    create_group(&token, &group_id, group_name);

    // Create context file manually
    let ctx_dir = home.path().join(".cr1tical");
    std::fs::create_dir_all(&ctx_dir).unwrap();
    let ctx_content = format!(
        "current: localhost-3742\ncontexts:\n- name: localhost-3742\n  url: {}\n  token: {}\n",
        BACKEND_URL, token
    );
    std::fs::write(ctx_dir.join("context.yaml"), ctx_content).unwrap();

    // List groups — default table output shows NAME column header and group name
    cr1t_cmd(&home)
        .args(["groups", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("NAME").and(predicate::str::contains(group_name)));

    delete_group(&token, &group_id);
}

#[test]
#[ignore]
fn test_groups_describe() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "testpassabc";
    let group_id = format!(
        "g_desc{}",
        unique_user().chars().rev().take(4).collect::<String>()
    );
    let group_name = "Describe Test Group";

    register_user(&user, pass);
    let token = login_user(&user, pass);
    create_group(&token, &group_id, group_name);

    // Create context file manually
    let ctx_dir = home.path().join(".cr1tical");
    std::fs::create_dir_all(&ctx_dir).unwrap();
    let ctx_content = format!(
        "current: localhost-3742\ncontexts:\n- name: localhost-3742\n  url: {}\n  token: {}\n",
        BACKEND_URL, token
    );
    std::fs::write(ctx_dir.join("context.yaml"), ctx_content).unwrap();

    // Describe group
    cr1t_cmd(&home)
        .args(["groups", "describe", &group_id])
        .assert()
        .success()
        .stdout(predicate::str::contains(&group_id).or(predicate::str::contains(group_name)));

    delete_group(&token, &group_id);
}

#[test]
#[ignore]
fn test_groups_describe_not_found() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "testpassdef";

    register_user(&user, pass);
    let token = login_user(&user, pass);

    // Create context file manually
    let ctx_dir = home.path().join(".cr1tical");
    std::fs::create_dir_all(&ctx_dir).unwrap();
    let ctx_content = format!(
        "current: localhost-3742\ncontexts:\n- name: localhost-3742\n  url: {}\n  token: {}\n",
        BACKEND_URL, token
    );
    std::fs::write(ctx_dir.join("context.yaml"), ctx_content).unwrap();

    // Try to describe non-existent group
    cr1t_cmd(&home)
        .args(["groups", "describe", "g_nonexistent"])
        .assert()
        .failure();
}

#[test]
#[ignore]
fn test_users_list() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "testpassghi";

    register_user(&user, pass);
    let token = login_user(&user, pass);

    // Create context file manually
    let ctx_dir = home.path().join(".cr1tical");
    std::fs::create_dir_all(&ctx_dir).unwrap();
    let ctx_content = format!(
        "current: localhost-3742\ncontexts:\n- name: localhost-3742\n  url: {}\n  token: {}\n",
        BACKEND_URL, token
    );
    std::fs::write(ctx_dir.join("context.yaml"), ctx_content).unwrap();

    // List users — default table output shows NAME/ID column headers
    cr1t_cmd(&home)
        .args(["users", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("NAME").and(predicate::str::contains("ID")));
}

#[test]
#[ignore]
fn test_users_describe() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "testpassjkl";

    register_user(&user, pass);
    let token = login_user(&user, pass);

    // Create context file manually
    let ctx_dir = home.path().join(".cr1tical");
    std::fs::create_dir_all(&ctx_dir).unwrap();
    let ctx_content = format!(
        "current: localhost-3742\ncontexts:\n- name: localhost-3742\n  url: {}\n  token: {}\n",
        BACKEND_URL, token
    );
    std::fs::write(ctx_dir.join("context.yaml"), ctx_content).unwrap();

    // Describe the logged-in user
    let user_id = format!("u_{}", user);
    cr1t_cmd(&home)
        .args(["users", "describe", &user_id])
        .assert()
        .success()
        .stdout(predicate::str::contains(&user_id));
}

#[test]
#[ignore]
fn test_users_describe_not_found() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "testpassmno";

    register_user(&user, pass);
    let token = login_user(&user, pass);

    // Create context file manually
    let ctx_dir = home.path().join(".cr1tical");
    std::fs::create_dir_all(&ctx_dir).unwrap();
    let ctx_content = format!(
        "current: localhost-3742\ncontexts:\n- name: localhost-3742\n  url: {}\n  token: {}\n",
        BACKEND_URL, token
    );
    std::fs::write(ctx_dir.join("context.yaml"), ctx_content).unwrap();

    // Try to describe non-existent user
    cr1t_cmd(&home)
        .args(["users", "describe", "u_nonexistent"])
        .assert()
        .failure();
}

// --- Output format tests ---

#[test]
#[ignore]
fn test_groups_list_yaml_output() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "testpassyaml1";
    let group_id = format!("g_yaml{}", &user[8..]);

    register_user(&user, pass);
    let token = login_user(&user, pass);
    create_group(&token, &group_id, "YAML Test Group");
    write_context(&home, &token);

    cr1t_cmd(&home)
        .args(["groups", "list", "-o", "yaml"])
        .assert()
        .success()
        .stdout(predicate::str::contains("id:").and(predicate::str::contains("name:")));

    delete_group(&token, &group_id);
}

#[test]
#[ignore]
fn test_groups_list_json_output() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "testpassjson1";
    let group_id = format!("g_json{}", &user[8..]);

    register_user(&user, pass);
    let token = login_user(&user, pass);
    create_group(&token, &group_id, "JSON Test Group");
    write_context(&home, &token);

    cr1t_cmd(&home)
        .args(["groups", "list", "-o", "json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"items\"").and(predicate::str::contains("\"id\"")));

    delete_group(&token, &group_id);
}

#[test]
#[ignore]
fn test_get_groups_table() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "testpassget1";
    let group_id = format!("g_get{}", &user[8..]);
    let group_name = "Get Table Group";

    register_user(&user, pass);
    let token = login_user(&user, pass);
    create_group(&token, &group_id, group_name);
    write_context(&home, &token);

    // `cr1t get groups` should show a table with NAME/ID headers
    cr1t_cmd(&home)
        .args(["get", "groups"])
        .assert()
        .success()
        .stdout(predicate::str::contains("NAME").and(predicate::str::contains(group_name)));

    delete_group(&token, &group_id);
}

#[test]
#[ignore]
fn test_get_single_resource_table() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "testpassget2";
    let group_id = format!("g_single{}", &user[8..]);
    let group_name = "Single Row Group";

    register_user(&user, pass);
    let token = login_user(&user, pass);
    create_group(&token, &group_id, group_name);
    write_context(&home, &token);

    // `cr1t get groups <id>` should show a single-row table
    cr1t_cmd(&home)
        .args(["get", "groups", &group_id])
        .assert()
        .success()
        .stdout(predicate::str::contains("NAME").and(predicate::str::contains(group_name)));

    delete_group(&token, &group_id);
}

#[test]
#[ignore]
fn test_describe_outputs_yaml_with_kind() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "testpassdesc1";
    let group_id = format!("g_desc2{}", &user[8..]);

    register_user(&user, pass);
    let token = login_user(&user, pass);
    create_group(&token, &group_id, "Describe YAML Group");
    write_context(&home, &token);

    // `cr1t describe groups <id>` outputs full YAML including kind field
    cr1t_cmd(&home)
        .args(["describe", "groups", &group_id])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("kind: group")
                .and(predicate::str::contains(&group_id))
                .and(predicate::str::contains("acl:")),
        );

    delete_group(&token, &group_id);
}

// --- Apply command tests ---

/// Write a context file with the given token so subsequent cr1t commands work.
fn write_context(home: &TempDir, token: &str) {
    let ctx_dir = home.path().join(".cr1tical");
    std::fs::create_dir_all(&ctx_dir).unwrap();
    let content = format!(
        "current: localhost-3742\ncontexts:\n- name: localhost-3742\n  url: {}\n  token: {}\n",
        BACKEND_URL, token
    );
    std::fs::write(ctx_dir.join("context.yaml"), content).unwrap();
}

/// Write a dummy context that points nowhere (for tests that check parse errors before HTTP).
fn write_dummy_context(home: &TempDir) {
    let ctx_dir = home.path().join(".cr1tical");
    std::fs::create_dir_all(&ctx_dir).unwrap();
    std::fs::write(
        ctx_dir.join("context.yaml"),
        "current: test\ncontexts:\n- name: test\n  url: http://localhost:1\n  token: dummy\n",
    )
    .unwrap();
}

/// Create a project via the API (requires ADM_CONFIG_EDITOR or USR_CREATE_PROJECTS).
fn create_project(token: &str, project_id: &str, name: &str) {
    let resp = api_post(
        token,
        &format!("{}/api/v1/global/projects", BACKEND_URL),
        serde_json::json!({ "id": project_id, "name": name }),
    );
    assert!(
        resp.status().as_u16() == 201 || resp.status().as_u16() == 409,
        "unexpected create project status: {}",
        resp.status()
    );
}

/// Delete a project via the API (best-effort cleanup).
fn delete_project(token: &str, project_id: &str) {
    api_delete(
        token,
        &format!("{}/api/v1/global/projects/{}", BACKEND_URL, project_id),
    );
}

/// Create a ticket group via the API.
fn create_ticket_group(token: &str, project_id: &str, tg_id: &str, name: &str) {
    let resp = api_post(
        token,
        &format!(
            "{}/api/v1/projects/{}/ticketgroups",
            BACKEND_URL, project_id
        ),
        serde_json::json!({ "id": tg_id, "name": name, "ticket_types": [] }),
    );
    assert!(
        resp.status().as_u16() == 201 || resp.status().as_u16() == 409,
        "unexpected create ticket group status: {}",
        resp.status()
    );
}

/// Delete a ticket group via the API (best-effort cleanup).
fn delete_ticket_group(token: &str, project_id: &str, tg_id: &str) {
    api_delete(
        token,
        &format!(
            "{}/api/v1/projects/{}/ticketgroups/{}",
            BACKEND_URL, project_id, tg_id
        ),
    );
}

/// Delete a group via the API (best-effort cleanup).
fn delete_group(token: &str, group_id: &str) {
    api_delete(
        token,
        &format!("{}/api/v1/global/groups/{}", BACKEND_URL, group_id),
    );
}

#[test]
#[ignore]
fn test_apply_creates_group_from_file() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "applypass1";
    let group_id = format!("g_apply_{}", &user[8..]);

    register_user(&user, pass);
    let token = login_user(&user, pass);
    write_context(&home, &token);

    let yaml = format!("kind: group\nid: {}\nname: Apply Test\n", group_id);
    let yaml_path = home.path().join("group.yaml");
    std::fs::write(&yaml_path, &yaml).unwrap();

    cr1t_cmd(&home)
        .args(["apply", "-f", yaml_path.to_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "group/{} applied",
            group_id
        )));

    // Verify group exists with the correct name
    let resp = api_get(
        &token,
        &format!("{}/api/v1/global/groups/{}", BACKEND_URL, group_id),
    );
    assert_eq!(
        resp.status().as_u16(),
        200,
        "group should exist after apply"
    );
    let body: serde_json::Value = resp.json().unwrap();
    assert_eq!(body["name"].as_str().unwrap(), "Apply Test");

    delete_group(&token, &group_id);
}

#[test]
#[ignore]
fn test_apply_updates_group_from_file() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "applypass2";
    let group_id = format!("g_applyupd_{}", &user[8..]);

    register_user(&user, pass);
    let token = login_user(&user, pass);
    write_context(&home, &token);

    let yaml_path = home.path().join("group.yaml");

    // First apply — create the group
    std::fs::write(
        &yaml_path,
        format!("kind: group\nid: {}\nname: Original\n", group_id),
    )
    .unwrap();
    cr1t_cmd(&home)
        .args(["apply", "-f", yaml_path.to_str().unwrap()])
        .assert()
        .success();

    // Fetch current ACL so the update preserves permissions
    let existing: serde_json::Value = api_get(
        &token,
        &format!("{}/api/v1/global/groups/{}", BACKEND_URL, group_id),
    )
    .json()
    .unwrap();
    let acl = &existing["acl"];

    // Second apply — update the name
    let update_yaml = format!(
        "kind: group\nid: {}\nname: Updated\nacl: {}\n",
        group_id,
        serde_json::to_string(acl).unwrap()
    );
    std::fs::write(&yaml_path, update_yaml).unwrap();
    cr1t_cmd(&home)
        .args(["apply", "-f", yaml_path.to_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "group/{} applied",
            group_id
        )));

    // Verify name changed
    let updated: serde_json::Value = api_get(
        &token,
        &format!("{}/api/v1/global/groups/{}", BACKEND_URL, group_id),
    )
    .json()
    .unwrap();
    assert_eq!(updated["name"].as_str().unwrap(), "Updated");

    delete_group(&token, &group_id);
}

#[test]
#[ignore]
fn test_apply_creates_group_from_stdin() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "applypass3";
    let group_id = format!("g_stdin_{}", &user[8..]);

    register_user(&user, pass);
    let token = login_user(&user, pass);
    write_context(&home, &token);

    cr1t_cmd(&home)
        .args(["apply"])
        .write_stdin(format!(
            "kind: group\nid: {}\nname: Stdin Group\n",
            group_id
        ))
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "group/{} applied",
            group_id
        )));

    let resp = api_get(
        &token,
        &format!("{}/api/v1/global/groups/{}", BACKEND_URL, group_id),
    );
    assert_eq!(resp.status().as_u16(), 200);

    delete_group(&token, &group_id);
}

#[test]
#[ignore]
fn test_apply_multi_document_file() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "applypass4";
    let id_a = format!("g_multi_a_{}", &user[8..]);
    let id_b = format!("g_multi_b_{}", &user[8..]);

    register_user(&user, pass);
    let token = login_user(&user, pass);
    write_context(&home, &token);

    let yaml = format!(
        "kind: group\nid: {}\nname: Multi A\n---\nkind: group\nid: {}\nname: Multi B\n",
        id_a, id_b
    );
    let yaml_path = home.path().join("multi.yaml");
    std::fs::write(&yaml_path, &yaml).unwrap();

    cr1t_cmd(&home)
        .args(["apply", "-f", yaml_path.to_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!("group/{} applied", id_a)))
        .stdout(predicate::str::contains(format!("group/{} applied", id_b)));

    // Verify both groups exist
    for gid in [&id_a, &id_b] {
        let resp = api_get(
            &token,
            &format!("{}/api/v1/global/groups/{}", BACKEND_URL, gid),
        );
        assert_eq!(resp.status().as_u16(), 200, "group {} should exist", gid);
    }

    delete_group(&token, &id_a);
    delete_group(&token, &id_b);
}

// --- Apply: error cases (no backend needed) ---

#[test]
fn test_apply_no_context_fails() {
    let home = TempDir::new().unwrap();

    cr1t_cmd(&home)
        .args(["apply"])
        .write_stdin("kind: group\nid: g_x\n")
        .assert()
        .failure()
        .stderr(predicate::str::contains("context").or(predicate::str::contains("login")));
}

#[test]
fn test_apply_missing_kind_fails() {
    // Parse errors fire before any HTTP call, so no real backend is needed.
    let home = TempDir::new().unwrap();
    write_dummy_context(&home);

    cr1t_cmd(&home)
        .args(["apply"])
        .write_stdin("id: g_no_kind\nname: missing kind\\n")
        .assert()
        .failure()
        .stderr(predicate::str::contains("kind"));
}

#[test]
fn test_apply_missing_id_fails() {
    let home = TempDir::new().unwrap();
    write_dummy_context(&home);

    cr1t_cmd(&home)
        .args(["apply"])
        .write_stdin("kind: group\nname: missing id\n")
        .assert()
        .failure()
        .stderr(predicate::str::contains("id"));
}

#[test]
fn test_apply_empty_stdin_fails() {
    let home = TempDir::new().unwrap();
    write_dummy_context(&home);

    cr1t_cmd(&home)
        .args(["apply"])
        .write_stdin("")
        .assert()
        .failure()
        .stderr(predicate::str::contains("no valid YAML documents"));
}

#[test]
fn test_apply_nonexistent_file_fails() {
    let home = TempDir::new().unwrap();
    write_dummy_context(&home);

    cr1t_cmd(&home)
        .args(["apply", "-f", "/tmp/cr1t_nonexistent_file_12345.yaml"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("failed to read"));
}

// --- Edit command (requires backend) ---

#[test]
#[ignore]
fn test_edit_group_basic() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "testpass_edit";
    let group_id = format!(
        "g_edit{}",
        unique_user().chars().rev().take(4).collect::<String>()
    );
    let group_name = "Edit Test Group";
    let new_name = "Edited Group Name";

    register_user(&user, pass);
    let token = login_user(&user, pass);
    create_group(&token, &group_id, group_name);
    write_context(&home, &token);

    // Create a shell script that modifies the file in place (portable across GNU & BSD sed)
    let editor_sh = home.path().join("editor.sh");
    let editor_content = format!(
        "#!/bin/bash\nsed -i.bak 's/name: {}/name: {}/' \"$1\"\n",
        group_name, new_name
    );
    std::fs::write(&editor_sh, editor_content).unwrap();

    // Make it executable on Unix
    #[cfg(unix)]
    {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o755);
        fs::set_permissions(&editor_sh, perms).unwrap();
    }

    cr1t_cmd(&home)
        .env("CR1T_EDITOR", editor_sh.to_string_lossy().to_string())
        .args(["edit", "group", &group_id])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "group/{} edited",
            group_id
        )));

    // Verify the change was applied
    cr1t_cmd(&home)
        .args(["groups", "describe", &group_id])
        .assert()
        .success()
        .stdout(predicate::str::contains(new_name));

    delete_group(&token, &group_id);
}

#[test]
#[ignore]
fn test_edit_group_no_changes() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "testpass_noedit";
    let group_id = format!(
        "g_noedit{}",
        unique_user().chars().rev().take(4).collect::<String>()
    );
    let group_name = "No Changes Group";

    register_user(&user, pass);
    let token = login_user(&user, pass);
    create_group(&token, &group_id, group_name);
    write_context(&home, &token);

    // Use 'true' command which exits 0 without modifying the file
    cr1t_cmd(&home)
        .env("CR1T_EDITOR", "true")
        .args(["edit", "group", &group_id])
        .assert()
        .success()
        .stdout(predicate::str::contains("no changes"));

    delete_group(&token, &group_id);
}

#[test]
#[ignore]
fn test_edit_resource_not_found() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "testpass_nofound";

    register_user(&user, pass);
    let token = login_user(&user, pass);
    write_context(&home, &token);

    // Try to edit a non-existent group
    cr1t_cmd(&home)
        .env("CR1T_EDITOR", "true")
        .args(["edit", "group", "g_nonexistent_12345"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("404").or(predicate::str::contains("not found")));
}

// --- Debug commands (godmode required) ---

#[test]
#[ignore]
fn test_debug_events_requires_godmode() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "testpass_nonroot";

    register_user(&user, pass);
    let token = login_user(&user, pass);
    write_context(&home, &token);

    // Non-godmode user should get 403 or 401
    cr1t_cmd(&home)
        .args(["debug", "events"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Forbidden").or(predicate::str::contains("Unauthorized")));
}

// --- TicketGroups commands ---

/// Non-ignored: missing project field on a scoped resource is caught before any HTTP call.
#[test]
fn test_apply_scoped_missing_project_fails() {
    let home = TempDir::new().unwrap();
    write_dummy_context(&home);

    cr1t_cmd(&home)
        .args(["apply"])
        .write_stdin("kind: ticketgroup\nid: BUG\nname: Bugs\n")
        .assert()
        .failure()
        .stderr(predicate::str::contains("project"));
}

#[test]
#[ignore]
fn test_ticketgroups_list_empty() {
    let home = TempDir::new().unwrap();
    // Use admin (godmode) to create a project — regular users need USR_CREATE_PROJECTS.
    let admin_token = login_user("root", "changeme");
    let project_id = format!("tgtest_{}", &unique_user()[8..]);

    create_project(&admin_token, &project_id, "TG Test Project");
    write_context(&home, &admin_token);

    cr1t_cmd(&home)
        .args(["ticket-groups", "list", "--project", &project_id])
        .assert()
        .success()
        .stdout(predicate::str::contains("No ticketgroups found"));

    delete_project(&admin_token, &project_id);
}

#[test]
#[ignore]
fn test_ticketgroups_list_with_data() {
    let home = TempDir::new().unwrap();
    let admin_token = login_user("root", "changeme");
    let project_id = format!("tgdata_{}", &unique_user()[8..]);
    let tg_id = "BUG";
    let tg_name = "Bug Tracking";

    create_project(&admin_token, &project_id, "TG Data Project");
    create_ticket_group(&admin_token, &project_id, tg_id, tg_name);
    write_context(&home, &admin_token);

    cr1t_cmd(&home)
        .args(["ticket-groups", "list", "--project", &project_id])
        .assert()
        .success()
        .stdout(predicate::str::contains(tg_name));

    delete_ticket_group(&admin_token, &project_id, &format!("tg_{}", tg_id));
    delete_project(&admin_token, &project_id);
}

#[test]
#[ignore]
fn test_ticketgroups_list_yaml_output() {
    let home = TempDir::new().unwrap();
    let admin_token = login_user("root", "changeme");
    let project_id = format!("tgyaml_{}", &unique_user()[8..]);
    let tg_id = "TASK";

    create_project(&admin_token, &project_id, "TG Yaml Project");
    create_ticket_group(&admin_token, &project_id, tg_id, "Tasks");
    write_context(&home, &admin_token);

    cr1t_cmd(&home)
        .args([
            "ticket-groups",
            "list",
            "--project",
            &project_id,
            "-o",
            "yaml",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("name: Tasks"));

    delete_ticket_group(&admin_token, &project_id, &format!("tg_{}", tg_id));
    delete_project(&admin_token, &project_id);
}

#[test]
#[ignore]
fn test_ticketgroups_describe() {
    let home = TempDir::new().unwrap();
    let admin_token = login_user("root", "changeme");
    let project_id = format!("tgdesc_{}", &unique_user()[8..]);
    let tg_id = "FEAT";

    create_project(&admin_token, &project_id, "TG Describe Project");
    create_ticket_group(&admin_token, &project_id, tg_id, "Features");
    write_context(&home, &admin_token);

    cr1t_cmd(&home)
        .args([
            "ticket-groups",
            "describe",
            "--project",
            &project_id,
            &format!("tg_{}", tg_id),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("kind: ticketgroup"))
        .stdout(predicate::str::contains("name: Features"));

    delete_ticket_group(&admin_token, &project_id, &format!("tg_{}", tg_id));
    delete_project(&admin_token, &project_id);
}

#[test]
#[ignore]
fn test_ticketgroups_describe_not_found() {
    let home = TempDir::new().unwrap();
    let admin_token = login_user("root", "changeme");
    let project_id = format!("tg404_{}", &unique_user()[8..]);

    create_project(&admin_token, &project_id, "TG 404 Project");
    write_context(&home, &admin_token);

    cr1t_cmd(&home)
        .args([
            "ticket-groups",
            "describe",
            "--project",
            &project_id,
            "tg_NOPE",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("404").or(predicate::str::contains("not found")));

    delete_project(&admin_token, &project_id);
}

#[test]
#[ignore]
fn test_apply_creates_ticketgroup() {
    let home = TempDir::new().unwrap();
    let admin_token = login_user("root", "changeme");
    let project_id = format!("tgapply_{}", &unique_user()[8..]);
    let tg_id = "CR";

    create_project(&admin_token, &project_id, "TG Apply Project");
    write_context(&home, &admin_token);

    let yaml = format!(
        "kind: ticketgroup\nid: {}\nproject: {}\nname: Change Requests\nticket_types: []\n",
        tg_id, project_id
    );

    cr1t_cmd(&home)
        .args(["apply"])
        .write_stdin(yaml)
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "ticketgroup/{} applied",
            tg_id
        )));

    delete_ticket_group(&admin_token, &project_id, &format!("tg_{}", tg_id));
    delete_project(&admin_token, &project_id);
}

#[test]
#[ignore]
fn test_project_secret_cli_lifecycle() {
    let home = TempDir::new().unwrap();
    let token = login_user("root", "changeme");
    let project = format!("secret_cli_{}", &unique_user()[8..]);
    create_project(&token, &project, "Secret CLI Project");
    write_context(&home, &token);

    let yaml = format!(
        "kind: secret\nproject: {project}\nid: deploy-token\ncredential:\n  name: DEPLOY_TOKEN\n  type: value\n  value: dummy-cli-secret\n"
    );
    cr1t_cmd(&home)
        .arg("apply")
        .write_stdin(yaml)
        .assert()
        .success()
        .stdout(predicate::str::contains("secret/deploy-token applied"))
        .stdout(predicate::str::contains("dummy-cli-secret").not());

    cr1t_cmd(&home)
        .args([
            "secrets",
            "-p",
            &project,
            "get",
            "deploy-token",
            "-o",
            "json",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("DEPLOY_TOKEN"))
        .stdout(predicate::str::contains("dummy-cli-secret").not());

    // Reveal: YAML that `apply` accepts, a bare value for scripts, and a variable table.
    let revealed = cr1t_cmd(&home)
        .args(["secrets", "-p", &project, "reveal", "deploy-token"])
        .assert()
        .success()
        .stdout(predicate::str::contains("kind: secret"))
        .stdout(predicate::str::contains("value: dummy-cli-secret"))
        .get_output()
        .stdout
        .clone();
    cr1t_cmd(&home)
        .arg("apply")
        .write_stdin(revealed)
        .assert()
        .success()
        .stdout(predicate::str::contains("secret/deploy-token applied"));
    cr1t_cmd(&home)
        .args(["secrets", "-p", &project, "reveal", "deploy-token", "--raw"])
        .assert()
        .success()
        .stdout(predicate::eq("dummy-cli-secret"));
    cr1t_cmd(&home)
        .args(["secrets", "-p", &project, "reveal", "deploy-token", "-o", "table"])
        .assert()
        .success()
        .stdout(predicate::str::is_match(r"DEPLOY_TOKEN\s+dummy-cli-secret").unwrap());

    let login = format!(
        "kind: secret\nproject: {project}\nid: registry\ncredential:\n  name: REGISTRY\n  type: login_password\n  login: ci-bot\n  password: dummy-cli-password\n"
    );
    cr1t_cmd(&home).arg("apply").write_stdin(login).assert().success();
    cr1t_cmd(&home)
        .args(["secrets", "-p", &project, "reveal", "registry", "--field", "REGISTRY_PASSWORD"])
        .assert()
        .success()
        .stdout(predicate::eq("dummy-cli-password"));
    cr1t_cmd(&home)
        .args(["secrets", "-p", &project, "reveal", "registry", "--raw"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--field (login, password)"));
    cr1t_cmd(&home)
        .args(["secrets", "-p", &project, "reveal", "missing"])
        .assert()
        .failure();
    cr1t_cmd(&home)
        .args(["secrets", "-p", &project, "delete", "registry"])
        .assert()
        .success();

    cr1t_cmd(&home)
        .args(["secrets", "-p", &project, "delete", "deploy-token"])
        .assert()
        .success();

    cr1t_cmd(&home)
        .args(["secrets", "-p", &project, "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("No secrets found"));

    delete_project(&token, &project);
}

#[test]
#[ignore]
fn test_ticket_cli_lifecycle() {
    let home = TempDir::new().unwrap();
    let token = login_user("root", "changeme");
    let project = format!("ticket_cli_{}", &unique_user()[8..]);
    create_project(&token, &project, "Ticket CLI Project");
    write_context(&home, &token);

    let yaml = format!(
        "kind: ticketgroup\nproject: {project}\nid: BUG\nname: Bugs\nticket_types:\n  - name: Bug\n    statuses:\n      - name: Open\n        category: todo\n      - name: Done\n        category: done\n---\nkind: ticket\nproject: {project}\nid: BUG-10\nticket_group: tg_BUG\nticket_type: Bug\ntitle: CLI round trip\n"
    );
    cr1t_cmd(&home)
        .arg("apply")
        .write_stdin(yaml)
        .assert()
        .success()
        .stdout(predicate::str::contains("ticket/BUG-10 applied"));
    cr1t_cmd(&home)
        .args(["tickets", "-p", &project, "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("CLI round trip"));
    cr1t_cmd(&home)
        .args(["tickets", "-p", &project, "transition", "BUG-10", "Done"])
        .assert()
        .success();

    let output = cr1t_cmd(&home)
        .args(["tickets", "-p", &project, "describe", "BUG-10"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("status: Done").and(predicate::str::contains("kind: ticket")),
        )
        .get_output()
        .stdout
        .clone();
    cr1t_cmd(&home)
        .arg("apply")
        .write_stdin(output)
        .assert()
        .success();
    cr1t_cmd(&home)
        .args(["tickets", "-p", &project, "delete", "BUG-10"])
        .assert()
        .success();
    cr1t_cmd(&home)
        .args(["tickets", "-p", &project, "get", "BUG-10"])
        .assert()
        .failure();
    delete_ticket_group(&token, &project, "tg_BUG");
    delete_project(&token, &project);
}

// --- Images & Principal Media commands ---

#[test]
fn test_images_upload_missing_file_fails() {
    let home = TempDir::new().unwrap();
    write_dummy_context(&home);

    cr1t_cmd(&home)
        .args([
            "images",
            "-p",
            "proj1",
            "upload",
            "/tmp/cr1t_nonexistent_image_99999.png",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("does not exist"));
}

#[test]
fn test_media_upload_validation_fails_offline() {
    let home = TempDir::new().unwrap();
    write_dummy_context(&home);

    let png_path = home.path().join("sample.png");
    std::fs::write(&png_path, TEST_PNG_4X4).unwrap();

    // Invalid principal kind
    cr1t_cmd(&home)
        .args([
            "media",
            "upload",
            "projects",
            "p1",
            "avatar",
            png_path.to_str().unwrap(),
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("unsupported principal kind"));

    // Invalid upload type
    cr1t_cmd(&home)
        .args([
            "media",
            "upload",
            "users",
            "u_alice",
            "banner",
            png_path.to_str().unwrap(),
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid upload type"));
}

#[test]
#[ignore]
fn test_project_images_cli_lifecycle() {
    let home = TempDir::new().unwrap();
    let token = login_user("root", "changeme");
    let project = format!("img_cli_{}", &unique_user()[8..]);
    create_project(&token, &project, "Images CLI Project");
    write_context(&home, &token);

    let png_path = home.path().join("diagram.png");
    std::fs::write(&png_path, TEST_PNG_4X4).unwrap();

    // 1. Upload PNG -> returns JSON with ulid + format=webp
    let upload_out = cr1t_cmd(&home)
        .args([
            "images",
            "-p",
            &project,
            "upload",
            png_path.to_str().unwrap(),
            "-o",
            "json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let meta: serde_json::Value = serde_json::from_slice(&upload_out).unwrap();
    let ulid = meta["ulid"].as_str().expect("ulid in upload response");
    assert_eq!(meta["format"].as_str(), Some("webp"));

    // 2. List images in table format
    cr1t_cmd(&home)
        .args(["images", "-p", &project, "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains(ulid))
        .stdout(predicate::str::contains("diagram.png"));

    // 3. Download preview derivative and verify RIFF....WEBP magic bytes
    let out_webp = home.path().join("downloaded_preview.webp");
    cr1t_cmd(&home)
        .args([
            "images",
            "-p",
            &project,
            "download",
            ulid,
            "-s",
            "preview",
            "-O",
            out_webp.to_str().unwrap(),
        ])
        .assert()
        .success();

    let downloaded = std::fs::read(&out_webp).unwrap();
    assert!(downloaded.len() > 12, "downloaded WebP should be non-empty");
    assert_eq!(&downloaded[0..4], b"RIFF");
    assert_eq!(&downloaded[8..12], b"WEBP");

    // 4. Delete image and confirm list is empty
    cr1t_cmd(&home)
        .args(["images", "-p", &project, "delete", ulid])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!("image/{ulid} deleted")));

    cr1t_cmd(&home)
        .args(["images", "-p", &project, "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("No images found"));

    delete_project(&token, &project);
}

#[test]
#[ignore]
fn test_media_upload_cli() {
    let home = TempDir::new().unwrap();
    let user = unique_user();
    let pass = "mediapass123";
    register_user(&user, pass);
    let token = login_user(&user, pass);
    write_context(&home, &token);

    let png_path = home.path().join("avatar.png");
    std::fs::write(&png_path, TEST_PNG_4X4).unwrap();

    let user_id = format!("u_{user}");
    let out = cr1t_cmd(&home)
        .args([
            "media",
            "upload",
            "user",
            &user_id,
            "avatar",
            png_path.to_str().unwrap(),
            "-o",
            "json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let body: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let ulid = body["ulid"]
        .as_str()
        .expect("ulid in media upload response");

    // Verify user document now references avatar_ulid
    cr1t_cmd(&home)
        .args(["users", "describe", &user_id])
        .assert()
        .success()
        .stdout(predicate::str::contains(ulid));
}

/// Requires the fake OffloadMQ that `task test:cli` starts next to the backend.
#[test]
#[ignore]
fn test_pipeline_cli_apply_entries_run_follow() {
    let home = TempDir::new().unwrap();
    let token = login_user("root", "changeme");
    let project = format!("pipe_cli_{}", &unique_user()[8..]);
    create_project(&token, &project, "Pipeline CLI Project");
    write_context(&home, &token);
    let marker = format!("hello-{}", &unique_user()[8..]);

    let yaml = format!(
        "kind: pipeline\nproject: {project}\nid: ci\nsource:\n  type: inline\n  script: |\n    \
         function hello() {{ run(\"echo {marker}\") }}\n    \
         function boom() {{ run(\"exit 2\") }}\n    \
         OK = [hello];\n    \
         BAD = [hello, boom];\n"
    );
    cr1t_cmd(&home)
        .arg("apply")
        .write_stdin(yaml)
        .assert()
        .success()
        .stdout(predicate::str::contains("pipeline/ci applied"));

    cr1t_cmd(&home)
        .args(["pipelines", "-p", &project, "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("ci").and(predicate::str::contains("inline")));

    cr1t_cmd(&home)
        .args(["pipelines", "-p", &project, "entries", "ci"])
        .assert()
        .success()
        .stdout(predicate::str::contains("BAD        hello -> boom"))
        .stdout(predicate::str::contains("OK         hello"));

    cr1t_cmd(&home)
        .args(["pipelines", "-p", &project, "run", "ci", "OK", "--follow"])
        .timeout(std::time::Duration::from_secs(60))
        .assert()
        .success()
        .stdout(predicate::str::contains(marker.as_str()))
        .stderr(predicate::str::contains("==> step hello"))
        .stderr(predicate::str::contains("succeeded"));

    cr1t_cmd(&home)
        .args(["pipelines", "-p", &project, "run", "ci", "BAD", "-f"])
        .timeout(std::time::Duration::from_secs(60))
        .assert()
        .failure()
        .stderr(predicate::str::contains("==> step boom"))
        .stderr(predicate::str::contains("exit code 2"));

    // Without --follow the run ID is printed for scripting.
    let output = cr1t_cmd(&home)
        .args(["pipelines", "-p", &project, "run", "ci", "hello"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let run_id = String::from_utf8(output.stdout).unwrap().trim().to_string();
    assert_eq!(run_id.len(), 26, "expected a ULID run id, got {run_id:?}");
    cr1t_cmd(&home)
        .args(["runs", "-p", &project, "logs", &run_id, "--follow"])
        .timeout(std::time::Duration::from_secs(60))
        .assert()
        .success()
        .stdout(predicate::str::contains(marker.as_str()));

    cr1t_cmd(&home)
        .args(["runs", "-p", &project, "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("succeeded").and(predicate::str::contains("failed")));
    cr1t_cmd(&home)
        .args(["runs", "-p", &project, "cancel", &run_id])
        .assert()
        .failure()
        .stderr(predicate::str::contains("already finished"));

    api_delete(&token, &format!("{BACKEND_URL}/api/v1/projects/{project}/pipelines/ci"));
    delete_project(&token, &project);
}

// --- Offline mock-server tests for `--follow` network retry behavior ---

enum MockReply {
    DropConnection,
    Http { status: &'static str, body: String },
}

fn spawn_scripted_server(
    replies: Vec<MockReply>,
) -> (
    String,
    std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    std::thread::JoinHandle<()>,
) {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = Arc::clone(&seen);

    let handle = std::thread::spawn(move || {
        for reply in replies {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut req_buf = Vec::new();
            let mut chunk = [0u8; 1024];
            let mut header_end = None;
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        req_buf.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = req_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            if let Some(end) = header_end {
                let headers = String::from_utf8_lossy(&req_buf[..end]);
                let content_len: usize = headers
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        if k.eq_ignore_ascii_case("content-length") {
                            v.trim().parse().ok()
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0);
                while req_buf.len() < end + content_len {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => req_buf.extend_from_slice(&chunk[..n]),
                    }
                }
            }
            let first_line = String::from_utf8_lossy(&req_buf)
                .lines()
                .next()
                .unwrap_or("")
                .to_string();
            seen_clone.lock().unwrap().push(first_line);

            match reply {
                MockReply::DropConnection => {
                    drop(stream);
                }
                MockReply::Http { status, body } => {
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                }
            }
        }
    });

    (format!("http://{addr}"), seen, handle)
}

fn write_url_context(home: &TempDir, url: &str) {
    let ctx_dir = home.path().join(".cr1tical");
    std::fs::create_dir_all(&ctx_dir).unwrap();
    let content =
        format!("current: mock\ncontexts:\n- name: mock\n  url: {url}\n  token: mock-token\n");
    std::fs::write(ctx_dir.join("context.yaml"), content).unwrap();
}

fn mock_run_json(run_status: &str, call_status: &str, exit_code: Option<i64>) -> String {
    serde_json::json!({
        "id": "01JTESTRUN0000000000000001",
        "project": "p1",
        "pipeline": "ci",
        "entry": "build",
        "status": run_status,
        "triggered_by": "u_alice",
        "created_at": "2026-01-01T00:00:00Z",
        "steps": [
            {
                "name": "build",
                "status": run_status,
                "calls": [
                    {
                        "index": 0,
                        "function": "run",
                        "capability": "linux",
                        "command": "echo hello",
                        "status": call_status,
                        "exit_code": exit_code
                    }
                ]
            }
        ]
    })
    .to_string()
}

#[test]
fn test_follow_retries_transient_network_and_5xx_errors() {
    let home = TempDir::new().unwrap();
    let run_id = "01JTESTRUN0000000000000001";

    let replies = vec![
        // Poll 1: initial GET drops TCP connection -> retried
        MockReply::DropConnection,
        // Poll 1 retry: returns running state
        MockReply::Http {
            status: "200 OK",
            body: mock_run_json("running", "running", None),
        },
        // Log chunk offset=0: fails with 502 Bad Gateway -> retried
        MockReply::Http {
            status: "502 Bad Gateway",
            body: "<html>bad gateway</html>".to_string(),
        },
        // Log chunk offset=0 retry: delivers first 6 bytes ("part1-")
        MockReply::Http {
            status: "200 OK",
            body: serde_json::json!({ "log": "part1-", "next_offset": 6, "done": false })
                .to_string(),
        },
        // Log chunk offset=6: drops connection -> retried at exact offset=6
        MockReply::DropConnection,
        // Log chunk offset=6 retry: no new bytes yet (next_offset == 6), breaks inner loop
        MockReply::Http {
            status: "200 OK",
            body: serde_json::json!({ "log": "", "next_offset": 6, "done": false }).to_string(),
        },
        // Poll 2: fails with 503 Service Unavailable -> retried
        MockReply::Http {
            status: "503 Service Unavailable",
            body: serde_json::json!({ "error": { "message": "restarting", "status": 503 } })
                .to_string(),
        },
        // Poll 2 retry: run succeeded
        MockReply::Http {
            status: "200 OK",
            body: mock_run_json("succeeded", "succeeded", Some(0)),
        },
        // Log chunk offset=6: delivers remaining bytes and done=true
        MockReply::Http {
            status: "200 OK",
            body: serde_json::json!({ "log": "part2\n", "next_offset": 12, "done": true })
                .to_string(),
        },
    ];

    let (url, seen, handle) = spawn_scripted_server(replies);
    write_url_context(&home, &url);

    let assert = cr1t_cmd(&home)
        .env("CR1T_FOLLOW_POLL_MS", "15")
        .env("CR1T_FOLLOW_RETRY_INITIAL_MS", "15")
        .env("CR1T_FOLLOW_RETRY_MAX_DELAY_MS", "30")
        .args(["runs", "-p", "p1", "logs", run_id, "--follow"])
        .timeout(std::time::Duration::from_secs(10))
        .assert()
        .success();

    let out = assert.get_output();
    // stdout must contain the exact reassembled log stream with no duplicates or retry noise
    assert_eq!(String::from_utf8_lossy(&out.stdout), "part1-part2\n");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("[network error:"),
        "stderr missing retry notice: {stderr}"
    );
    assert!(
        stderr.contains("[connection restored]"),
        "stderr missing restore notice: {stderr}"
    );
    assert!(
        stderr.contains(&format!("Run {run_id} succeeded")),
        "stderr missing completion: {stderr}"
    );

    handle.join().unwrap();
    assert_eq!(seen.lock().unwrap().len(), 9);
}

#[test]
fn test_pipelines_run_follow_retries_transient_errors() {
    let home = TempDir::new().unwrap();
    let run_id = "01JTESTRUN0000000000000001";

    let replies = vec![
        // Start run POST -> 202 queued
        MockReply::Http {
            status: "202 Accepted",
            body: mock_run_json("queued", "queued", None),
        },
        // First stream poll drops connection -> retried
        MockReply::DropConnection,
        // Retry returns succeeded
        MockReply::Http {
            status: "200 OK",
            body: mock_run_json("succeeded", "succeeded", Some(0)),
        },
        // Log chunk at offset=0 -> done
        MockReply::Http {
            status: "200 OK",
            body: serde_json::json!({ "log": "shipped!\n", "next_offset": 9, "done": true })
                .to_string(),
        },
    ];

    let (url, seen, handle) = spawn_scripted_server(replies);
    write_url_context(&home, &url);

    let assert = cr1t_cmd(&home)
        .env("CR1T_FOLLOW_POLL_MS", "15")
        .env("CR1T_FOLLOW_RETRY_INITIAL_MS", "15")
        .env("CR1T_FOLLOW_RETRY_MAX_DELAY_MS", "30")
        .args(["pipelines", "-p", "p1", "run", "ci", "build", "--follow"])
        .timeout(std::time::Duration::from_secs(10))
        .assert()
        .success();

    let out = assert.get_output();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "shipped!\n");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains(&format!("Run {run_id} succeeded")));

    handle.join().unwrap();
    assert_eq!(seen.lock().unwrap().len(), 4);
}

#[test]
fn test_follow_does_not_retry_404() {
    let home = TempDir::new().unwrap();
    let replies = vec![MockReply::Http {
        status: "404 Not Found",
        body: serde_json::json!({ "error": { "message": "run not found", "status": 404 } })
            .to_string(),
    }];

    let (url, seen, handle) = spawn_scripted_server(replies);
    write_url_context(&home, &url);

    cr1t_cmd(&home)
        .env("CR1T_FOLLOW_RETRY_INITIAL_MS", "10")
        .args(["runs", "-p", "p1", "logs", "missing", "--follow"])
        .timeout(std::time::Duration::from_secs(5))
        .assert()
        .failure()
        .stderr(predicate::str::contains("run not found (404 Not Found)"))
        .stderr(predicate::str::contains("retrying").not());

    handle.join().unwrap();
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[test]
fn test_follow_gives_up_after_max_retries() {
    let home = TempDir::new().unwrap();
    // 1 initial attempt + 2 retries = 3 total connections
    let replies = vec![
        MockReply::DropConnection,
        MockReply::DropConnection,
        MockReply::DropConnection,
    ];

    let (url, seen, handle) = spawn_scripted_server(replies);
    write_url_context(&home, &url);

    cr1t_cmd(&home)
        .env("CR1T_FOLLOW_MAX_RETRIES", "2")
        .env("CR1T_FOLLOW_RETRY_INITIAL_MS", "10")
        .env("CR1T_FOLLOW_RETRY_MAX_DELAY_MS", "20")
        .args(["runs", "-p", "p1", "logs", "r1", "--follow"])
        .timeout(std::time::Duration::from_secs(5))
        .assert()
        .failure()
        .stderr(predicate::str::contains("(1/2)"))
        .stderr(predicate::str::contains("(2/2)"))
        .stderr(predicate::str::contains("gave up after 2 retries"));

    handle.join().unwrap();
    assert_eq!(seen.lock().unwrap().len(), 3);
}

#[test]
fn test_logs_without_follow_does_not_retry_transient_error() {
    let home = TempDir::new().unwrap();
    let replies = vec![MockReply::Http {
        status: "503 Service Unavailable",
        body: serde_json::json!({ "error": { "message": "unavailable", "status": 503 } })
            .to_string(),
    }];

    let (url, seen, handle) = spawn_scripted_server(replies);
    write_url_context(&home, &url);

    cr1t_cmd(&home)
        .env("CR1T_FOLLOW_RETRY_INITIAL_MS", "10")
        .args(["runs", "-p", "p1", "logs", "r1"])
        .timeout(std::time::Duration::from_secs(5))
        .assert()
        .failure()
        .stderr(predicate::str::contains("retrying").not());

    handle.join().unwrap();
    assert_eq!(seen.lock().unwrap().len(), 1);
}
