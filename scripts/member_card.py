"""Post a Cult Member card for a closed pull_request_target event."""

from http.client import HTTPException
import json
import os
import re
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


def display_name(author):
    try:
        profile, _ = request("/users/" + author["login"])
    except (OSError, HTTPException, ValueError):
        return None
    if not isinstance(profile, dict) or profile.get("id") != author["id"]:
        return None
    name = profile.get("name")
    if isinstance(name, str) and re.fullmatch(r"[A-Za-z0-9 .'-]+", name):
        return name.strip() or None
    return None


def render(login, name, count):
    emblem = [
        "_________",
        ".'         '.",
        "<     (@)     >",
        "'._________.'",
        "",
        "CULT MEMBER",
        "",
    ]
    fields = [f"NAME        {name}"] if name else []
    fields.extend([f"GITHUB      @{login}", f"MERGED PRS  {count}"])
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
    pr = event["pull_request"]
    if (event["action"] != "closed" or pr["merged"] is not True
            or pr["base"]["ref"] != "master"):
        return
    author = pr.get("user") or {}
    login = author.get("login") or ""
    if (author.get("type") != "User" or not author.get("id")
            or login.lower() == "ghost" or not re.fullmatch(r"[A-Za-z0-9_-]+", login)):
        return

    repo = f"/repos/{repository}"
    # The closed list can lag behind the webhook.
    merged = {pr["id"]}
    for item in pages(repo + "/pulls?state=closed&base=master"):
        if (item["merged_at"] and item["base"]["ref"] == "master"
                and (item["user"] or {}).get("id") == author["id"]):
            merged.add(item["id"])

    body = {"body": render(login, display_name(author), len(merged))}
    comments = f"{repo}/issues/{pr['number']}/comments"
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
