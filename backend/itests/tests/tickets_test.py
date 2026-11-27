"""Scoped ticket lifecycle and ticket-group ACL isolation."""

from concurrent.futures import ThreadPoolExecutor
from uuid import uuid4

import pytest
import requests

from _utils import BASE, URL_GLOBAL, URL_LOGIN, URL_REGISTER, auth_headers, url_project, url_scoped

WORKFLOW = {
    "name": "Bug",
    "statuses": [
        {"name": "Open", "category": "todo"},
        {"name": "Investigating", "category": "in_progress"},
        {"name": "Resolved", "category": "done"},
    ],
    "fields": [
        {
            "name": "severity",
            "field_type": "single_select",
            "required": True,
            "options": ["minor", "major"],
        },
        {"name": "tested", "field_type": "boolean", "required": False},
    ],
}


def check(response, status):
    assert response.status_code == status, response.text
    return response.json() if response.content else None


def acl(*entries):
    return {"list": [
        {"principals": [principal], "permissions": permissions, **scope}
        for principal, permissions, scope in entries
    ]}


@pytest.fixture(scope="module")
def root_headers():
    login = requests.post(URL_LOGIN, json={"user": "root", "password": "changeme"})
    return auth_headers(check(login, 200)["token"])


@pytest.fixture(scope="module")
def writer(root_headers):
    username = f"ticket_{uuid4().hex[:10]}"
    registration = requests.post(URL_REGISTER, json={"user": username, "password": username})
    assert registration.status_code in (200, 201), registration.text
    login = requests.post(URL_LOGIN, json={"user": username, "password": username})
    user_id = f"u_{username}"
    yield user_id, auth_headers(check(login, 200)["token"])
    requests.delete(f"{URL_GLOBAL}/users/{user_id}", headers=root_headers)


@pytest.fixture
def project(root_headers, writer):
    project_id = f"tickets__{uuid4().hex[:10]}"
    user_id, _ = writer
    check(requests.post(f"{URL_GLOBAL}/projects", headers=root_headers, json={
        "id": project_id,
        "name": "Ticket tests",
        "enabled_services": ["tasks"],
        "acl": acl(
            ("u_root", 127, {}),
            (user_id, 31, {"scope": "secrets"}),
            (user_id, 7, {}),
        ),
    }), 201)
    yield project_id
    requests.delete(url_project(project_id), headers=root_headers)


def add_group(project, headers, code, group_acl=None):
    body = {"id": code, "name": code, "ticket_types": [WORKFLOW]}
    if group_acl is not None:
        body["acl"] = group_acl
    return check(requests.post(url_scoped(project, "ticketgroups"), json=body, headers=headers), 201)


def ticket_body(group, **extra):
    return {
        "ticket_group": group,
        "ticket_type": "Bug",
        "title": "Fix focus handling",
        "fields": {"severity": "major", "tested": False},
        **extra,
    }


def test_ticket_lifecycle(project, root_headers):
    add_group(project, root_headers, "BUG")
    tickets = url_scoped(project, "tickets")
    for invalid in [
        {"ticket_type": "Unknown"},
        {"status": "Unknown"},
        {"priority": "urgent"},
        {"fields": {}},
        {"fields": {"severity": "critical"}},
        {"fields": {"severity": "major", "tested": "false"}},
        {"id": "WRONG-1"},
    ]:
        check(requests.post(tickets, json=ticket_body("BUG", **invalid), headers=root_headers), 400)

    first = check(requests.post(tickets, json=ticket_body("BUG"), headers=root_headers), 201)
    assert first["id"] == "BUG-1"
    assert first["status"] == "Open"
    assert first["priority"] == "medium"
    assert "ticket_group_key" not in first
    assert first["state"]["created_by"] == "u_root"

    ticket = f"{tickets}/{first['id']}"
    listed = check(requests.get(tickets, headers=root_headers), 200)["items"]
    assert [(item["id"], item["status_category"]) for item in listed] == [("BUG-1", "todo")]
    assert "fields" not in listed[0] and "workflow" not in listed[0]
    check(requests.put(ticket, json={"ticket_group": "OTHER"}, headers=root_headers), 400)
    check(requests.put(ticket, json={"ticket_type": "Other"}, headers=root_headers), 400)

    updated = check(requests.put(ticket, json={
        "status": "Resolved", "fields": {"severity": "minor"}, "hash_code": first["hash_code"],
    }, headers=root_headers), 200)
    assert updated["status_category"] == "done"
    assert updated["fields"] == {"severity": "minor"}
    assert updated["state"]["updated_by"] == "u_root"
    assert check(requests.get(ticket, headers=root_headers), 200) == updated
    check(requests.put(ticket, json={"title": "Stale edit", "hash_code": first["hash_code"]},
                       headers=root_headers), 409)

    # Editing a group definition leaves existing tickets on their original workflow.
    group = url_scoped(project, "ticketgroups", "tg_BUG")
    check(requests.put(group, json={"ticket_types": []}, headers=root_headers), 200)
    check(requests.put(ticket, json={"status": "Investigating"}, headers=root_headers), 200)
    check(requests.delete(ticket, headers=root_headers), 204)
    check(requests.get(ticket, headers=root_headers), 404)


def test_ticket_group_acl_is_shared_by_tickets(project, root_headers, writer):
    user_id, headers = writer
    add_group(project, root_headers, "PUBLIC")
    add_group(project, root_headers, "SECRET", acl(("u_root", 127, {})))
    add_group(project, root_headers, "TEAM", acl((user_id, 31, {})))
    group_list = url_scoped(project, "ticketgroups")
    tickets = url_scoped(project, "tickets")

    for code in ("PUBLIC", "SECRET"):
        check(requests.post(tickets, json=ticket_body(code), headers=root_headers), 201)
    created = check(requests.post(f"{tickets}/TEAM-30", json=ticket_body("TEAM"), headers=headers), 201)
    assert created["id"] == "TEAM-30"
    auto = check(requests.post(tickets, json=ticket_body("TEAM"), headers=headers), 201)
    assert auto["id"] == "TEAM-31"

    groups = check(requests.get(group_list, headers=headers), 200)["items"]
    assert {group["id"] for group in groups} == {"tg_PUBLIC", "tg_TEAM"}
    cursor = None
    visible = set()
    while True:
        params = {"limit": 1}
        if cursor:
            params["cursor"] = cursor
        page = check(requests.get(tickets, params=params, headers=headers), 200)
        visible.update(item["id"] for item in page["items"])
        if not page["has_more"]:
            break
        cursor = page["next_cursor"]
    assert visible == {"PUBLIC-1", "TEAM-30", "TEAM-31"}

    hidden = f"{tickets}/SECRET-1"
    access = f"{BASE}/v1/accesscheck/projects/{project}"
    check(requests.get(f"{group_list}/tg_SECRET", headers=headers), 404)
    check(requests.get(f"{access}/ticketgroups/tg_SECRET", headers=headers), 404)
    check(requests.get(f"{access}/tickets/SECRET-1", headers=headers), 404)
    check(requests.get(hidden, headers=headers), 404)
    check(requests.put(hidden, json=ticket_body("TEAM"), headers=headers), 404)
    check(requests.post(hidden, json=ticket_body("TEAM"), headers=headers), 404)
    check(requests.delete(hidden, headers=headers), 404)
    check(requests.post(tickets, json=ticket_body("SECRET", ticket_group_key=f"{project}__TEAM"),
                        headers=headers), 404)
    check(requests.post(tickets, json=ticket_body("PUBLIC"), headers=headers), 404)
    check(requests.put(f"{group_list}/tg_TEAM", json={"acl": {"list": []}}, headers=headers), 404)
    ticket_access = check(requests.get(f"{access}/tickets/TEAM-30", headers=headers), 200)
    assert ticket_access["can_modify"]
    assert not check(requests.get(f"{access}/ticketgroups/tg_TEAM", headers=headers), 200)["can_modify"]
    check(requests.put(f"{tickets}/TEAM-30", json={"status": "Resolved"}, headers=headers), 200)
    check(requests.delete(f"{tickets}/TEAM-31", headers=headers), 204)

    # Project-wide endpoints also enforce the group boundary.
    check(requests.get(f"{URL_GLOBAL}/tickets/{project}__SECRET-1", headers=headers), 404)
    check(requests.get(f"{URL_GLOBAL}/ticketgroups/{project}__SECRET", headers=headers), 404)
    check(requests.put(f"{URL_GLOBAL}/ticketgroups/{project}__SECRET", headers=headers, json={}), 404)

    # Revocation applies to previously created tickets.
    check(requests.put(f"{group_list}/tg_TEAM", headers=root_headers, json={
        "acl": acl(("u_root", 127, {})),
    }), 200)
    check(requests.get(f"{tickets}/TEAM-30", headers=headers), 404)
    assert [item["id"] for item in check(requests.get(tickets, headers=headers), 200)["items"]] == ["PUBLIC-1"]


def test_ticket_numbers_are_atomic_per_project_and_group(project, root_headers):
    add_group(project, root_headers, "BUG")
    add_group(project, root_headers, "TASK")
    tickets = url_scoped(project, "tickets")

    def create_bug(_):
        response = requests.post(tickets, json=ticket_body("BUG"), headers=root_headers)
        return check(response, 201)["id"]

    with ThreadPoolExecutor(max_workers=4) as pool:
        ids = set(pool.map(create_bug, range(8)))
    assert ids == {f"BUG-{number}" for number in range(1, 9)}
    assert check(requests.post(tickets, json=ticket_body("TASK"), headers=root_headers), 201)["id"] == "TASK-1"

    other = f"{project}_other"
    check(requests.post(f"{URL_GLOBAL}/projects", json={"id": other, "name": "Other project"},
                        headers=root_headers), 201)
    try:
        add_group(other, root_headers, "BUG")
        other_tickets = url_scoped(other, "tickets")
        assert check(requests.post(other_tickets, json=ticket_body("BUG"), headers=root_headers), 201)["id"] == "BUG-1"
        check(requests.get(f"{other_tickets}/BUG-2", headers=root_headers), 404)
    finally:
        requests.delete(url_project(other), headers=root_headers)
