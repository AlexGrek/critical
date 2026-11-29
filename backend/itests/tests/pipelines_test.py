"""Pipelines: definitions, entries, runs against a fake OffloadMQ, cancel, logs and ACLs.

The Taskfile starts `backend/itests/fake_offloadmq.py` next to the test backend and points
OFFLOADMQ_URL at it. The fake "runs" commands with a tiny interpreter (`echo X`,
`exit N`, `sleep N`) and lists every task it received at /_fake/tasks. Tests put a unique
marker in their commands so parallel workers can find their own tasks.
"""

import base64
import time
from uuid import uuid4

import pytest
import requests

from _utils import DebugClient, URL_GLOBAL, URL_LOGIN, URL_REGISTER, auth_headers, url_project, url_scoped

FAKE_OMQ = "http://127.0.0.1:3799"
SHA = "0123456789abcdef0123456789abcdef01234567"
REPO_URL = "https://github.com/acme/pipelines-itest.git"
TOKEN = "ghp_itest_token_value"

def fake_reachable() -> bool:
    try:
        return requests.get(f"{FAKE_OMQ}/health", timeout=2).ok
    except requests.RequestException:
        return False


def fake_tasks(marker: str) -> list[dict]:
    tasks = requests.get(f"{FAKE_OMQ}/_fake/tasks", timeout=5).json()["tasks"]
    found = [t for t in tasks if marker in t["payload"].get("command", "")]
    return sorted(found, key=lambda t: t["submitted"])


def marker() -> str:
    return f"m{uuid4().hex[:12]}"


# ------------------- Fixtures --------------------


@pytest.fixture(scope="module")
def env():
    if not fake_reachable():
        pytest.skip("fake OffloadMQ is not running; use `task test:api`")
    login = requests.post(URL_LOGIN, json={"user": "root", "password": "changeme"})
    assert login.status_code == 200, login.text
    root_token = login.json()["token"]
    print(f"root token: {root_token}")
    root = auth_headers(root_token)

    users = {}
    for role in ("runner", "reader", "outsider"):
        name = f"pipe_{role}_{uuid4().hex[:8]}"
        creds = {"user": name, "password": f"{name}_pw"}
        assert requests.post(URL_REGISTER, json=creds).ok
        token = requests.post(URL_LOGIN, json=creds).json()["token"]
        users[role] = {"id": f"u_{name}", "headers": auth_headers(token)}

    cred = requests.post(f"{URL_GLOBAL}/repo_credentials", headers=root, json={
        "id": f"rc_pipe_{uuid4().hex[:8]}", "name": "pipelines itest", "method": "github_token", "secret": TOKEN,
    })
    assert cred.status_code == 201, cred.text
    cred_id = cred.json()["id"]

    project = f"pipe_{uuid4().hex[:10]}"
    created = requests.post(f"{URL_GLOBAL}/projects", headers=root, json={
        "id": project,
        "name": "Pipelines itest",
        "repositories": [{
            "url": REPO_URL, "provider": "git", "name": "app",
            "auth_method": "github_token", "credential": cred_id,
        }],
        "acl": {"list": [
            {"scope": "pipelines", "permissions": 31, "principals": [users["runner"]["id"]]},
            {"scope": "pipelines", "permissions": 7, "principals": [users["reader"]["id"]]},
        ]},
    })
    assert created.status_code == 201, created.text

    secret = requests.post(url_scoped(project, "secrets"), headers=root, json={
        "id": "deploy", "credential": {"name": "DEPLOY_TOKEN", "type": "value", "value": "s3cr3t-deploy"},
    })
    assert secret.status_code == 201, secret.text

    try:
        yield {
            "root": root,
            "debug": DebugClient(root_token),
            "project": project,
            "cred": cred_id,
            **users,
        }
    finally:
        for kind in ("pipelines", "secrets"):
            for item in requests.get(url_scoped(project, kind), headers=root).json().get("items", []):
                requests.delete(url_scoped(project, kind, item["id"]), headers=root)
        requests.delete(url_project(project), headers=root)
        requests.delete(f"{URL_GLOBAL}/repo_credentials/{cred_id}", headers=root)
        for role in ("runner", "reader", "outsider"):
            requests.delete(f"{URL_GLOBAL}/users/{users[role]['id']}", headers=root)


def create_pipeline(env, script: str, headers=None) -> str:
    pid = f"p{uuid4().hex[:10]}"
    resp = requests.post(url_scoped(env["project"], "pipelines"), headers=headers or env["runner"]["headers"], json={
        "id": pid, "name": "Test pipeline", "source": {"type": "inline", "script": script},
    })
    assert resp.status_code == 201, resp.text
    return pid


def start(env, pid: str, entry: str, headers=None, **extra) -> requests.Response:
    return requests.post(
        f"{url_scoped(env['project'], 'pipelines', pid)}/runs",
        headers=headers or env["runner"]["headers"],
        json={"entry": entry, **extra},
    )


def wait_run(env, run_id: str, timeout: float = 30, until=None) -> dict:
    url = url_scoped(env["project"], "pipeline_runs", run_id)
    deadline = time.time() + timeout
    run = None
    while time.time() < deadline:
        run = requests.get(url, headers=env["root"]).json()
        if (until or (lambda r: r["status"] in ("succeeded", "failed", "canceled")))(run):
            return run
        time.sleep(0.1)
    raise AssertionError(f"run {run_id} did not reach the expected state in {timeout}s: {run}")


# ------------------- Definitions --------------------


def test_pipeline_crud_brief_and_validation(env):
    base = url_scoped(env["project"], "pipelines")
    script = "function a() { run('echo hi') }\nCI = [a];"
    pid = create_pipeline(env, script)

    full = requests.get(f"{base}/{pid}", headers=env["reader"]["headers"])
    assert full.status_code == 200, full.text
    assert full.json()["id"] == pid
    assert full.json()["source"] == {"type": "inline", "script": script}
    assert "_key" not in full.json()

    listed = requests.get(base, headers=env["reader"]["headers"]).json()["items"]
    item = next(i for i in listed if i["id"] == pid)
    assert item["source"] == {"type": "inline"}, "lists must not carry inline scripts"

    bad = requests.post(base, headers=env["runner"]["headers"], json={
        "id": "broken", "source": {"type": "inline", "script": "function ( {"},
    })
    assert bad.status_code == 400, bad.text
    assert "syntax error" in bad.text
    unknown = requests.post(base, headers=env["runner"]["headers"], json={
        "id": "unknown", "source": {"type": "inline", "script": "function a() {}\nP = [a, b];"},
    })
    assert unknown.status_code == 400 and "not a top-level function" in unknown.text

    repo = requests.post(base, headers=env["runner"]["headers"], json={
        "id": f"r{uuid4().hex[:8]}", "source": {"type": "repo", "repository": "app"},
    })
    assert repo.status_code == 201, repo.text
    assert repo.json()["source"] == {"type": "repo", "repository": "app", "path": "pipelines.js"}

    updated = requests.put(f"{base}/{pid}", headers=env["runner"]["headers"], json={
        "name": "Renamed", "source": {"type": "inline", "script": script},
    })
    assert updated.status_code == 200, updated.text
    assert updated.json()["name"] == "Renamed"


def test_pipeline_acl(env):
    base = url_scoped(env["project"], "pipelines")
    pid = create_pipeline(env, "function a() {}")
    outsider, reader = env["outsider"]["headers"], env["reader"]["headers"]
    assert requests.get(f"{base}/{pid}", headers=outsider).status_code == 404
    assert requests.get(f"{base}/{pid}/entries", headers=outsider).status_code == 404
    assert start(env, pid, "a", headers=outsider).status_code == 404
    # READ may look but not run or edit.
    assert requests.get(f"{base}/{pid}/entries", headers=reader).status_code == 200
    assert start(env, pid, "a", headers=reader).status_code == 404
    assert requests.post(base, headers=reader, json={
        "id": "nope", "source": {"type": "inline", "script": "function a() {}"},
    }).status_code == 404
    # Root bypasses the ACL.
    assert requests.get(f"{base}/{pid}", headers=env["root"]).status_code == 200


def test_entries_lists_steps_and_pipelines(env):
    pid = create_pipeline(env, """
        function test() { checkout(); run("task test") }
        function ship() { checkout(); run("task ship") }
        SHIP = [test, ship];
        const QUICK = [test];
    """)
    resp = requests.get(f"{url_scoped(env['project'], 'pipelines', pid)}/entries", headers=env["reader"]["headers"])
    assert resp.status_code == 200, resp.text
    assert resp.json() == {"steps": ["test", "ship"], "pipelines": {"QUICK": ["test"], "SHIP": ["test", "ship"]}}


def test_runs_cannot_be_written_directly(env):
    resp = requests.post(url_scoped(env["project"], "pipeline_runs"), headers=env["root"], json={"id": "x"})
    assert resp.status_code == 400, resp.text
    resp = requests.post(url_scoped(env["project"], "pipeline_logs"), headers=env["root"], json={"id": "x"})
    assert resp.status_code == 400, resp.text


# ------------------- Runs --------------------


def test_sequential_pipeline_succeeds_in_order(env):
    m = marker()
    pid = create_pipeline(env, f"""
        function first() {{ run("echo {m}-first") }}
        function second() {{ bash("echo {m}-second") }}
        CI = [first, second];
    """)
    resp = start(env, pid, "CI")
    assert resp.status_code == 202, resp.text
    queued = resp.json()
    assert queued["status"] == "queued"
    assert [s["name"] for s in queued["steps"]] == ["first", "second"]
    assert queued["triggered_by"] == env["runner"]["id"]

    run = wait_run(env, queued["id"])
    assert run["status"] == "succeeded", run
    assert [s["status"] for s in run["steps"]] == ["succeeded", "succeeded"]
    calls = [s["calls"][0] for s in run["steps"]]
    assert [c["capability"] for c in calls] == ["shell.any", "shell.bash"]
    assert [c["command"] for c in calls] == [f"echo {m}-first", f"echo {m}-second"]
    assert all(c["exit_code"] == 0 and c["omq_id"] for c in calls)
    assert run["source"]["kind"] == "inline" and len(run["source"]["script_sha256"]) == 64

    tasks = fake_tasks(m)
    assert [t["payload"]["command"] for t in tasks] == [f"echo {m}-first", f"echo {m}-second"]
    assert [t["cap"] for t in tasks] == ["shell.any", "shell.bash"]
    for task in tasks:
        assert task["payload"]["strict"] is True
        assert task["payload"]["workspace"] == "critical/${rand}"
        assert task["request"]["runtimeSecs"] == 1800
        assert task["request"]["maxWaitSecs"] == 30
        assert task["request"]["fetchFiles"] == [] and task["request"]["artifacts"] == []

    listed = requests.get(url_scoped(env["project"], "pipeline_runs"), headers=env["reader"]["headers"]).json()["items"]
    brief = next(r for r in listed if r["id"] == run["id"])
    assert brief["status"] == "succeeded"
    assert "steps" not in brief and "script" not in brief


def test_single_step_entry_and_unknown_entry(env):
    m = marker()
    pid = create_pipeline(env, f"function only() {{ run('echo {m}') }}\nfunction other() {{}}")
    run = wait_run(env, start(env, pid, "only").json()["id"])
    assert run["status"] == "succeeded"
    assert [s["name"] for s in run["steps"]] == ["only"]
    bad = start(env, pid, "MISSING")
    assert bad.status_code == 400 and "MISSING" in bad.text


def test_stdout_feeds_later_commands(env):
    m = marker()
    pid = create_pipeline(env, f"""
        function s() {{
            const version = run("echo {m}-1.2.3").stdout.trim();
            run("echo got " + version);
        }}
    """)
    run = wait_run(env, start(env, pid, "s").json()["id"])
    assert run["status"] == "succeeded", run
    assert run["steps"][0]["calls"][1]["command"] == f"echo got {m}-1.2.3"


def test_failing_step_stops_the_pipeline(env):
    m = marker()
    pid = create_pipeline(env, f"""
        function bad() {{ run("echo {m}-bad\\nexit 3") }}
        function never() {{ run("echo {m}-never") }}
        P = [bad, never];
    """)
    run = wait_run(env, start(env, pid, "P").json()["id"])
    assert run["status"] == "failed", run
    assert [s["status"] for s in run["steps"]] == ["failed", "skipped"]
    assert "exit code 3" in run["steps"][0]["error"]
    assert run["error"].startswith("step bad:")
    assert run["steps"][0]["calls"][0]["exit_code"] == 3
    assert not fake_tasks(f"{m}-never")


def test_allow_failure_and_or_fail(env):
    m = marker()
    pid = create_pipeline(env, f"""
        function s() {{
            const r = run("exit 4", {{ allowFailure: true }});
            if (r.isOk || r.exitCode !== 4) throw new Error("unexpected " + JSON.stringify(r));
            run("echo {m}-continued");
            run("exit 5", {{ allowFailure: true }}).orFail();
        }}
    """)
    run = wait_run(env, start(env, pid, "s").json()["id"])
    assert run["status"] == "failed", run
    assert fake_tasks(f"{m}-continued")
    assert "exit code 5" in run["steps"][0]["error"]


def test_payload_carries_checkout_env_and_secrets(env):
    m = marker()
    pid = create_pipeline(env, f"""
        env("STAGE", "prod ${{literal}}");
        function deploy() {{
            require_cred("DEPLOY_TOKEN");
            const git = checkout({{ repository: "app", branch: "main", commit: "{SHA}" }});
            if (GIT_COMMIT !== "{SHA}" || git.REPOSITORY_URL !== "{REPO_URL}") throw new Error("git vars");
            run("echo {m}", {{ env: {{ EXTRA: 1 }}, timeout: 77 }});
        }}
    """)
    run = wait_run(env, start(env, pid, "deploy").json()["id"])
    assert run["status"] == "succeeded", run
    (task,) = fake_tasks(m)
    payload = task["payload"]
    assert payload["command"] == (
        f"git init -q .\ngit -C . remote add origin {REPO_URL}\n"
        f"git -C . fetch -q --depth 1 origin {SHA}\ngit -C . checkout -q -B main FETCH_HEAD\necho {m}"
    )
    assert payload["env"]["STAGE"] == "prod $${literal}", "env values are sent literally"
    assert payload["env"]["EXTRA"] == "1"
    assert payload["env"]["GIT_COMMIT"] == SHA
    assert payload["env"]["GIT_BRANCH"] == "main"
    assert payload["env"]["REPOSITORY_URL"] == REPO_URL
    assert task["request"]["runtimeSecs"] == 77

    creds = {c["name"]: c for c in payload["credentials"]}
    assert creds["DEPLOY_TOKEN"]["type"] == "value"
    assert creds["DEPLOY_TOKEN"]["value"] == "s3cr3t-deploy"
    auth = creds["CRIT_GIT_HTTP_AUTH"]["values"]
    assert auth["GIT_CONFIG_KEY_0"] == f"http.{REPO_URL}.extraheader"
    basic = base64.b64encode(f"x-access-token:{TOKEN}".encode()).decode()
    assert auth["GIT_CONFIG_VALUE_0"] == f"AUTHORIZATION: basic {basic}"
    # Nothing secret is stored in the run record.
    assert TOKEN not in str(run) and "s3cr3t-deploy" not in str(run)


def test_missing_credential_fails_the_step(env):
    m = marker()
    pid = create_pipeline(env, f"function s() {{ require_cred('NOT_THERE'); run('echo {m}') }}")
    run = wait_run(env, start(env, pid, "s").json()["id"])
    assert run["status"] == "failed", run
    assert "NOT_THERE" in run["steps"][0]["error"]
    assert not fake_tasks(m)


def activity(env, headers=None, **params) -> requests.Response:
    return requests.get(
        url_scoped(env["project"], "pipeline_activity"), headers=headers or env["reader"]["headers"], params=params,
    )


def test_activity_lists_active_and_recent_runs_with_estimates(env):
    m = marker()
    pid = create_pipeline(env, f"""
        function slow() {{ run("echo {m}\\nsleep 2") }}
        function quick() {{ run("echo {m}-quick") }}
        function broken() {{ run("exit 1") }}
        P = [slow, quick];
    """)
    first = start(env, pid, "P").json()["id"]
    wait_run(env, first, until=lambda r: r["status"] == "running")
    body = activity(env, pipeline=pid).json()
    (active,) = body["active"]
    assert active["id"] == first and active["status"] == "running"
    assert [s["name"] for s in active["steps"]] == ["slow", "quick"]
    assert all("calls" not in s for s in active["steps"])
    assert "script" not in active and "source" not in active

    assert wait_run(env, first)["status"] == "succeeded"
    second = start(env, pid, "P").json()["id"]
    assert wait_run(env, second)["status"] == "succeeded"
    failed = start(env, pid, "broken").json()["id"]
    assert wait_run(env, failed)["status"] == "failed"

    body = activity(env, pipeline=pid).json()
    assert body["active"] == []
    assert [r["id"] for r in body["recent"]] == [failed, second, first]
    assert [r["id"] for r in activity(env, pipeline=pid, limit=1).json()["recent"]] == [failed]

    stats = body["pipelines"][pid]
    assert [r["id"] for r in stats["last"]] == [failed, second, first]
    assert stats["entries"]["P"]["samples"] == 2 and stats["entries"]["P"]["ms"] >= 2000
    assert "broken" not in stats["entries"], "failed runs are not estimates"
    assert stats["steps"]["slow"]["samples"] == 2 and stats["steps"]["slow"]["ms"] >= 2000
    assert stats["steps"]["quick"]["samples"] == 2
    assert abs(stats["success_rate"] - 2 / 3) < 1e-9

    # Without a filter the project's other pipelines are included too.
    assert pid in activity(env).json()["pipelines"]


def test_activity_acl(env):
    assert activity(env, headers=env["outsider"]["headers"]).status_code == 404
    assert activity(env, headers=env["reader"]["headers"]).status_code == 200
    assert activity(env, headers=env["root"]).status_code == 200


def test_cancel_stops_the_running_call(env):
    m = marker()
    pid = create_pipeline(env, f"""
        function slow() {{ run("echo {m}\\nsleep 30") }}
        function after() {{ run("echo {m}-after") }}
        P = [slow, after];
    """)
    run_id = start(env, pid, "P").json()["id"]
    wait_run(env, run_id, until=lambda r: r["steps"][0]["calls"] and r["steps"][0]["calls"][0]["status"] == "running")

    url = f"{url_scoped(env['project'], 'pipeline_runs', run_id)}/cancel"
    assert requests.post(url, headers=env["reader"]["headers"]).status_code == 404, "READ cannot cancel"
    resp = requests.post(url, headers=env["runner"]["headers"])
    assert resp.status_code == 202, resp.text

    run = wait_run(env, run_id)
    assert run["status"] == "canceled", run
    assert [s["status"] for s in run["steps"]] == ["canceled", "skipped"]
    assert run["steps"][0]["calls"][0]["status"] == "canceled"
    (task,) = fake_tasks(m)
    assert task["canceled_at"] is not None, "the OffloadMQ task must be canceled"
    assert not fake_tasks(f"{m}-after")
    assert requests.post(url, headers=env["runner"]["headers"]).status_code == 409


def test_logs_endpoint_pages_through_the_call_log(env):
    m = marker()
    pid = create_pipeline(env, f"function s() {{ run('echo {m}-log') }}")
    run = wait_run(env, start(env, pid, "s").json()["id"])
    assert run["status"] == "succeeded", run
    base = f"{url_scoped(env['project'], 'pipeline_runs', run['id'])}/logs/0/0"

    chunk = requests.get(base, headers=env["reader"]["headers"])
    assert chunk.status_code == 200, chunk.text
    body = chunk.json()
    assert f"{m}-log" in body["log"]
    assert body["done"] is True
    assert body["next_offset"] == len(body["log"].encode())

    rest = requests.get(base, params={"offset": 5}, headers=env["reader"]["headers"]).json()
    assert body["log"].encode()[5:].decode() == rest["log"]
    assert requests.get(base, headers=env["outsider"]["headers"]).status_code == 404
    assert requests.get(base.replace("/0/0", "/0/9"), headers=env["root"]).status_code == 404
