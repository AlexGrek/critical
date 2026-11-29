"""OffloadMQ credential compatibility, write-only storage and project ACLs."""

from uuid import uuid4

import pytest
import requests

from _utils import BASE, DebugClient, URL_GLOBAL, URL_LOGIN, URL_REGISTER, auth_headers, url_project, url_scoped


@pytest.fixture(scope="module")
def secret_projects():
    login = requests.post(URL_LOGIN, json={"user": "root", "password": "changeme"})
    assert login.status_code == 200
    token = login.json()["token"]
    root = auth_headers(token)
    username = f"secrets_{uuid4().hex[:10]}"
    credentials = {"user": username, "password": f"{username}_test"}
    assert requests.post(URL_REGISTER, json=credentials).ok
    login = requests.post(URL_LOGIN, json=credentials)
    assert login.status_code == 200
    member = auth_headers(login.json()["token"])

    projects = []
    try:
        for scope, bits in [("secrets", 7), ("tickets", 31), ("secrets", 8)]:
            project = f"secrets_{uuid4().hex[:10]}"
            response = requests.post(f"{URL_GLOBAL}/projects", headers=root, json={
                "id": project,
                "name": "Project secrets test",
                "acl": {"list": [
                    {"scope": scope, "permissions": bits, "principals": [f"u_{username}"]},
                ]},
            })
            assert response.status_code == 201, response.text
            projects.append(project)
        yield root, member, DebugClient(token), projects
    finally:
        for project in projects:
            for secret in requests.get(url_scoped(project, "secrets"), headers=root).json().get("items", []):
                requests.delete(url_scoped(project, "secrets", secret["id"]), headers=root)
            requests.delete(url_project(project), headers=root)
        requests.delete(f"{URL_GLOBAL}/users/u_{username}", headers=root)


@pytest.mark.parametrize(("kind", "fields"), [
    ("value", {"value": "dummy-secret\nsecond line"}),
    ("map", {"values": {"TOKEN": "dummy-secret"}}),
    ("login_password", {"login": "dummy-login", "password": "dummy-secret",
                        "login_var": "USER_NAME", "password_var": "PASSWORD"}),
    ("agent_env", {"from": "AGENT_DUMMY_SECRET"}),
    ("agent_file", {"path": "~/dummy-secret.txt"}),
    ("agent_cmd", {"command": "printf dummy-secret", "timeout_secs": 20}),
])
def test_agent_credential_types_are_write_only(secret_projects, kind, fields):
    root, reader, debug, (project, _, _) = secret_projects
    base = url_scoped(project, "secrets")
    credential = {"name": "DEPLOY_SECRET", "type": kind, "as": "file", "mask": False, **fields}
    created = requests.post(base, headers=root, json={"id": kind, "credential": credential})
    assert created.status_code == 201, created.text
    assert created.json()["type"] == kind
    assert created.json()["as"] == "file"
    assert created.json()["mask"] is False

    fetched = requests.get(f"{base}/{kind}", headers=reader)
    assert fetched.status_code == 200, fetched.text
    assert fetched.json() == created.json()
    page = requests.get(base, params={"limit": 20}, headers=reader)
    assert page.status_code == 200, page.text
    assert created.json() in page.json()["items"]
    for result in (created.json(), fetched.json(), *page.json()["items"]):
        assert not {"credential", "credential_v1", *fields} & result.keys()

    raw = debug.assert_exists("secrets", _key=f"{project}:{kind}")
    assert isinstance(raw["credential_v1"], str)
    assert not {"credential", *fields} & raw.keys()
    assert "dummy-secret" not in str(raw)


def test_project_acl_and_namespace(secret_projects):
    root, member, _, (project, other_scope, create_only) = secret_projects
    credential = {"name": "TOKEN", "type": "value", "value": "fake-token"}
    read_base = url_scoped(project, "secrets")
    other_base = url_scoped(other_scope, "secrets")
    for base in (read_base, other_base):
        assert requests.post(base, headers=root, json={"id": "same-name", "credential": credential}).status_code == 201
    assert requests.get(f"{read_base}/same-name", headers=member).status_code == 200
    assert requests.get(f"{other_base}/same-name", headers=member).status_code == 404
    assert requests.get(other_base, headers=member).json()["items"] == []
    assert requests.post(other_base, headers=member, json={"id": "denied", "credential": credential}).status_code == 404
    assert requests.delete(f"{read_base}/same-name", headers=member).status_code == 404

    access = f"{BASE}/v1/accesscheck/projects/{project}/secrets/same-name"
    assert requests.get(access, headers=member).json()["can_modify"] is False
    assert requests.get(access.replace(project, other_scope), headers=member).status_code == 404
    for suffix in ("", "/search", f"/{project}:same-name"):
        assert requests.get(f"{URL_GLOBAL}/secrets{suffix}", headers=root).status_code == 404

    upsert = url_scoped(create_only, "secrets", "same-name")
    assert requests.post(upsert, headers=member, json={"credential": credential}).status_code == 201
    assert requests.post(upsert, headers=member, json={"credential": credential}).status_code == 404


def test_replace_conflict_delete_and_validation(secret_projects):
    root, _, _, (project, _, _) = secret_projects
    base = url_scoped(project, "secrets")
    target = f"{base}/rotate"
    credential = {"type": "value", "name": "TOKEN", "value": "dummy-secret"}
    created = requests.post(target, headers=root, json={"credential": credential})
    assert created.status_code == 201, created.text
    assert created.json()["as"] == "env"
    assert created.json()["mask"] is True

    invalid = requests.put(target, headers=root, json={"credential": {"name": "TOKEN", "type": "map", "values": {}}})
    assert invalid.status_code == 400
    assert requests.put(target, headers=root, json={}).status_code == 400
    assert requests.get(target, headers=root).json() == created.json()

    new = {"credential": {"name": "TOKEN", "type": "agent_env"}, "hash_code": created.json()["hash_code"]}
    replaced = requests.put(target, headers=root, json=new)
    assert replaced.status_code == 200, replaced.text
    assert replaced.json()["type"] == "agent_env"
    assert replaced.json()["hash_code"] != new["hash_code"]
    assert replaced.json()["state"]["updated_by"] == "u_root"
    assert requests.put(target, headers=root, json=new).status_code == 409

    assert requests.delete(target, headers=root).status_code == 204
    assert requests.get(target, headers=root).status_code == 404
    assert requests.put(target, headers=root, json=new).status_code == 404
    assert all(secret["id"] != "rotate" for secret in requests.get(base, headers=root).json()["items"])


def test_reveal_requires_pipeline_runner_access(secret_projects):
    root, member, _, (read_only, _, _) = secret_projects
    member_id = next(
        entry["principals"][0]
        for entry in requests.get(url_project(read_only), headers=root).json()["acl"]["list"]
    )
    runner = f"secrets_{uuid4().hex[:10]}"
    response = requests.post(f"{URL_GLOBAL}/projects", headers=root, json={
        "id": runner,
        "name": "Project secrets reveal test",
        "acl": {"list": [
            {"scope": "secrets", "permissions": 7, "principals": [member_id]},
            {"scope": "pipelines", "permissions": 15, "principals": [member_id]},
        ]},
    })
    assert response.status_code == 201, response.text
    try:
        credential = {"name": "DEPLOY", "type": "login_password", "as": "env", "mask": True,
                      "login": "dummy-login", "password": "dummy-secret\nline"}
        for project in (runner, read_only):
            created = requests.post(url_scoped(project, "secrets"), headers=root,
                                    json={"id": "deploy", "credential": credential})
            assert created.status_code == 201, created.text

        revealed = requests.post(f"{url_scoped(runner, 'secrets', 'deploy')}/reveal", headers=member)
        assert revealed.status_code == 200, revealed.text
        stored = requests.get(url_scoped(runner, "secrets", "deploy"), headers=member).json()
        assert revealed.json() == {"id": "deploy", "hash_code": stored["hash_code"], "credential": credential}

        # Readers who cannot start pipeline runs cannot reveal values.
        assert requests.get(url_scoped(read_only, "secrets", "deploy"), headers=member).status_code == 200
        assert requests.post(f"{url_scoped(read_only, 'secrets', 'deploy')}/reveal", headers=member).status_code == 404
        assert requests.post(f"{url_scoped(read_only, 'secrets', 'deploy')}/reveal", headers=root).status_code == 200
        assert requests.post(f"{url_scoped(runner, 'secrets', 'missing')}/reveal", headers=root).status_code == 404
        assert requests.post(f"{url_scoped(runner, 'secrets', 'deploy')}/reveal").status_code == 401
    finally:
        for project in (runner, read_only):
            requests.delete(url_scoped(project, "secrets", "deploy"), headers=root)
        requests.delete(url_project(runner), headers=root)
