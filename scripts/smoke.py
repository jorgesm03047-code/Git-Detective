"""Verify a public GitHub import against an isolated local Wrangler server."""

import json
import os
import urllib.error
import urllib.request

BASE = "http://localhost:8787"
API = "/api/v1/repositories"
TOKEN = os.environ["DETECTIVE_ACCESS_TOKEN"]


def request(path, expected=200, payload=None, authenticated=True):
    headers = {"Content-Type": "application/json"}
    if authenticated:
        headers["Authorization"] = f"Bearer {TOKEN}"
    data = None if payload is None else json.dumps(payload).encode()
    req = urllib.request.Request(BASE + path, data, headers)
    try:
        response = urllib.request.urlopen(req, timeout=30)
    except urllib.error.HTTPError as error:
        response = error
    with response:
        body = response.read()
        assert response.status == expected, (path, response.status, body[:512])
    return json.loads(body) if body and path != "/__scheduled" else None


assert request("/health")["status"] == "ok"
assert request("/ready")["status"] == "ready"
request(API, expected=401, authenticated=False)
request(API, expected=400, payload={"url": "https://example.com/owner/repo"})
source = {"url": "https://github.com/octocat/Hello-World"}
repo = request(API, expected=202, payload=source)
assert request(API, expected=202, payload=source)["id"] == repo["id"]
request("/__scheduled")
path = f"{API}/{repo['id']}"
record = request(path)
assert record["status"] == "ready" and record["commit_count"] > 0, record
timeline = request(f"{path}/commits")
commits = timeline["commits"]
assert commits
assert request(f"{path}/commits?q={commits[0]['sha']}")["commits"] == commits[:1]
assert request(f"{path}/commits?page=2")["commits"] == []
detail = request(f"{path}/commits/{commits[0]['sha']}")
assert detail["commit"]["sha"] == commits[0]["sha"]
assert detail["files"] and any(file["patch"] for file in detail["files"])
print(f"OK: {record['commit_count']} commits, search, pagination and diff")
snapshot = request(f"{path}/snapshot")
assert [commit["sha"] for commit in snapshot] == [commit["sha"] for commit in commits]
ranked = request(f"{path}/suspects", payload={"path": "README", "terms": "commit"})
assert ranked and all(0 < item["score"] <= 100 and item["evidence"] for item in ranked)
assert any("historial de README" in evidence for item in ranked for evidence in item["evidence"])
request(f"{path}/suspects", expected=400, payload={"path": "../README", "terms": ""})
print(f"OK: {len(ranked)} candidates with evidence and commit parent snapshot")
