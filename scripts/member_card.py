"""Post Cult Member cards for PRs merged by a master push."""

from collections import Counter
import json
import os
import re
import subprocess
import time
from urllib.request import Request, urlopen


MARKER = "<!-- cult-member-card:v1 -->"
ACTIONS_ID = 41898282  # github-actions[bot] on github.com


def request(path, method="GET", body=None):
    headers = {"Accept": "application/vnd.github+json"}
    if path.startswith("/repos/"):
        headers["Authorization"] = "Bearer " + os.environ["GITHUB_TOKEN"]
    data = None
    if body is not None:
        headers["Content-Type"] = "application/json"
        data = json.dumps(body).encode()
    req = Request("https://api.github.com" + path, data, headers, method=method)
    with urlopen(req, timeout=30) as response:
        return json.load(response), response.headers.get("Link", "")


def pages(path):
    separator = "&" if "?" in path else "?"
    page = 1
    while True:
        items, links = request(f"{path}{separator}per_page=100&page={page}")
        if not isinstance(items, list):
            raise ValueError("Expected a GitHub list response")
        yield from items
        if 'rel="next"' not in links:
            return
        page += 1


def introduced(event):
    if event.get("ref") != "refs/heads/master" or any(
            event.get(flag) for flag in ("created", "deleted", "forced")):
        return set()
    before, after = event.get("before"), event.get("after")
    for sha in (before, after):
        if not isinstance(sha, str) or not re.fullmatch(r"[0-9a-fA-F]{40}", sha):
            raise ValueError("Invalid push SHA")
        if sha == "0" * 40:
            return set()
    check = subprocess.run(["git", "merge-base", "--is-ancestor", before, after])
    if check.returncode == 1:
        return set()
    check.check_returncode()
    commits = subprocess.check_output(["git", "rev-list", f"{before}..{after}"], text=True)
    return set(commits.splitlines())


def render(login, count):
    emblem = [
        "_________",
        ".'         '.",
        "<     (@)     >",
        "'._________.'",
        "",
        "CULT MEMBER",
        "",
    ]
    fields = [f"GITHUB      @{login}", f"MERGED PRS  {count}"]
    field_width = max(map(len, fields))
    lines = emblem + [field.ljust(field_width) for field in fields]
    lines.extend(["", "ONE LANGUAGE. ONE CULT."])
    width = max(32, field_width + 4)
    border = "+" + "-" * (width + 2) + "+"
    rows = [border]
    rows.extend(f"| {line.center(width)} |" for line in lines)
    rows.append(border)
    card = "\n".join(rows)
    return f"{MARKER}\n```\n{card}\n```\n\n[GitHub profile](https://github.com/{login})"


def post(event, repository):
    commits = introduced(event)
    if not commits:
        return
    repo = f"/repos/{repository}"
    # GitHub can expose different merges from one push at different times.
    merged = {}
    for attempt in range(3):
        if attempt:
            time.sleep(5)
        for pr in pages(repo + "/pulls?state=closed&base=master"):
            if not pr["merged_at"] or pr["base"]["ref"] != "master":
                continue
            author = pr.get("user") or {}
            login = author.get("login")
            if (author.get("type") != "User" or not author.get("id")
                    or not isinstance(login, str) or login.lower() == "ghost"
                    or not re.fullmatch(r"[A-Za-z0-9_-]+", login)):
                continue
            merged[pr["number"]] = (author["id"], login, pr["merge_commit_sha"])

    counts = Counter(uid for uid, _, _ in merged.values())
    for number, (uid, login, sha) in merged.items():
        if sha in commits:
            upsert(repo, number, render(login, counts[uid]))


def upsert(repo, number, text):
    body = {"body": text}
    comments = f"{repo}/issues/{number}/comments"
    for comment in pages(comments):
        owner = comment.get("user") or {}
        if (owner.get("id") == ACTIONS_ID and owner.get("type") == "Bot"
                and (comment.get("body") or "").startswith(MARKER)):
            request(f"{repo}/issues/comments/{comment['id']}", "PATCH", body)
            return
    request(comments, "POST", body)


if __name__ == "__main__":
    with open(os.environ["GITHUB_EVENT_PATH"], encoding="utf-8") as source:
        post(json.load(source), os.environ["GITHUB_REPOSITORY"])
