#!/usr/bin/env python3
"""Fake OffloadMQ server for pipeline integration tests (stdlib only).

Implements the client task endpoints the backend uses: submit, poll and cancel.
`shell.*` commands are "executed" by a tiny interpreter, one line at a time:

    git ...      ignored (checkout prelude lines succeed)
    echo TEXT    appends "TEXT\n" to stdout
    exit N       stops with exit code N
    sleep N      keeps the task running for N seconds
    anything     ignored (succeeds)

Tasks pass through queued -> running -> completed/failed within ~0.3 s unless they
sleep. Masking mimics the agent: credential values are replaced by [MASKED] in logs.

Introspection for tests:
    GET  /_fake/tasks     every submitted task with its payload and state
    GET  /health

Usage: fake_offloadmq.py [--port 3799] [--api-key itest-omq-key]
"""

import argparse
import json
import threading
import time
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import unquote

QUEUE_SECS = 0.1
RUN_SECS = 0.2

TASKS: dict[str, dict] = {}
LOCK = threading.Lock()
API_KEY = "itest-omq-key"


def interpret(command: str) -> dict:
    stdout, exit_code, sleep = [], 0, 0.0
    for line in command.splitlines():
        line = line.strip()
        if line.startswith("echo "):
            stdout.append(line[5:] + "\n")
        elif line.startswith("sleep "):
            sleep = float(line[6:])
        elif line.startswith("exit "):
            exit_code = int(line[5:])
            break
    return {"stdout": "".join(stdout), "exit_code": exit_code, "sleep": sleep}


def secrets_of(payload: dict) -> list[str]:
    values = []
    for cred in payload.get("credentials", []):
        if not cred.get("mask", True):
            continue
        for value in [cred.get("value"), cred.get("password"), *cred.get("values", {}).values()]:
            if isinstance(value, str) and len(value) >= 4:
                values.extend([value, *value.splitlines()])
    return [v for v in values if len(v) >= 4]


def mask(text: str, secrets: list[str]) -> str:
    for secret in sorted(set(secrets), key=len, reverse=True):
        text = text.replace(secret, "[MASKED]")
    return text


def view(task: dict) -> dict:
    """Current status of a task as OffloadMQ's poll endpoint reports it."""
    elapsed = time.time() - task["submitted"]
    result = task["result"]
    secrets = secrets_of(task["payload"])
    log = mask(f"$ {task['payload'].get('command', '')}\n", secrets)
    body = {"id": {"cap": task["cap"], "id": task["id"]}, "createdAt": task["created_at"]}

    if task.get("canceled_at") is not None:
        status = "canceled" if task.get("cancel_before_run") else "cancelRequested"
        body.update(status=status, log=log, output={
            "exit_code": -15, "stdout": "", "stderr": "", "timed_out": False, "duration_ms": 1,
        })
        return body
    if elapsed < QUEUE_SECS:
        body.update(status="queued", log=None)
        return body
    if elapsed < QUEUE_SECS + RUN_SECS + result["sleep"]:
        body.update(status="running", stage="running", log=log)
        return body
    log += mask(result["stdout"], secrets)
    output = {
        "exit_code": result["exit_code"],
        "stdout": mask(result["stdout"], secrets),
        "stderr": "" if result["exit_code"] == 0 else "command failed\n",
        "stdout_truncated": False,
        "stderr_truncated": False,
        "shell": "bash",
        "workspace": "/tmp/fake-workspace",
        "duration_ms": int((RUN_SECS + result["sleep"]) * 1000),
        "artifacts": [],
        "artifacts_missing": [],
    }
    body.update(status="completed" if result["exit_code"] == 0 else "failed", log=log, output=output)
    return body


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):  # keep test output quiet
        pass

    def reply(self, status: int, body) -> None:
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def read_json(self) -> dict:
        length = int(self.headers.get("Content-Length") or 0)
        return json.loads(self.rfile.read(length) or b"{}")

    def do_GET(self):
        if self.path == "/health":
            return self.reply(200, {"status": "ok"})
        if self.path.startswith("/_fake/tasks"):
            with LOCK:
                tasks = [
                    {**{k: v for k, v in t.items() if k != "result"}, "status": view(t)["status"]}
                    for t in TASKS.values()
                ]
            return self.reply(200, {"tasks": tasks})
        self.reply(404, {"error": "not found"})

    def do_POST(self):
        body = self.read_json()
        if body.get("apiKey") != API_KEY:
            return self.reply(401, {"error": {"message": "invalid API key"}})
        parts = [unquote(p) for p in self.path.split("/") if p]
        if parts[:3] == ["api", "task", "submit"]:
            task_id = uuid.uuid4().hex
            payload = body.get("payload") or {}
            task = {
                "id": task_id,
                "cap": body["capability"],
                "payload": payload,
                "request": {k: v for k, v in body.items() if k not in ("payload", "apiKey")},
                "submitted": time.time(),
                "created_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
                "result": interpret(payload.get("command", "")),
                "canceled_at": None,
            }
            with LOCK:
                TASKS[task_id] = task
            return self.reply(201, {"id": {"cap": task["cap"], "id": task_id}, "status": "pending"})
        if len(parts) == 5 and parts[:3] in (["api", "task", "poll"], ["api", "task", "cancel"]):
            with LOCK:
                task = TASKS.get(parts[4])
                if task is None or task["cap"] != parts[3]:
                    return self.reply(404, {"error": {"message": "task not found"}})
                if parts[2] == "cancel" and task["canceled_at"] is None:
                    task["cancel_before_run"] = view(task)["status"] == "queued"
                    task["canceled_at"] = time.time()
                return self.reply(200, view(task))
        self.reply(404, {"error": {"message": "not found"}})


def main() -> None:
    global API_KEY
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, default=3799)
    parser.add_argument("--api-key", default=API_KEY)
    args = parser.parse_args()
    API_KEY = args.api_key
    server = ThreadingHTTPServer(("127.0.0.1", args.port), Handler)
    print(f"fake OffloadMQ listening on 127.0.0.1:{args.port}", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
