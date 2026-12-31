"""Publish only verified binary assets and Formula/cult.rb to the public tap."""

import base64
import http.client
import json
import os
import re

from release import DIST, TAP, cargo_version, sha256, verify, version_key

FORMULA = "/contents/Formula/cult.rb"


def api(method, path, *, upload=None, **fields):
    # Fixed hosts and repository; never follow redirects with the token.
    host = "uploads.github.com" if upload else "api.github.com"
    connection = http.client.HTTPSConnection(host, timeout=90)
    headers = {
        "Authorization": f"Bearer {os.environ['CULT_TAP_TOKEN']}",
        "User-Agent": "cult-tap-release",
        "Content-Type": "application/octet-stream" if upload else "application/json",
    }
    body = json.dumps(fields).encode() if fields else None
    if upload:
        body = upload.read_bytes()
    try:
        connection.request(method, f"/repos/{TAP}{path}", body, headers)
        response = connection.getresponse()
        if response.status == 404 and method == "GET" and path == FORMULA:
            return None  # first release
        if not 200 <= response.status < 300:
            raise RuntimeError(f"GitHub {method} {path}: {response.status} {response.reason}")
        return json.load(response)
    finally:
        connection.close()


def find_release(version):
    page = 1
    match = None
    while True:
        releases = api("GET", f"/releases?per_page=100&page={page}")
        for release in releases:
            tag = release["tag_name"]
            if not tag.startswith("v"):
                continue
            if version_key(tag[1:]) > version_key(version):
                raise ValueError(f"tap already has newer release {tag}")
            if tag == f"v{version}":
                if match:
                    raise ValueError(f"ambiguous tag {tag}")
                match = release
        if len(releases) < 100:
            return match
        page += 1


def check_assets(release, tag, hashes):
    if release["tag_name"] != tag or release["prerelease"]:
        raise ValueError(f"expected stable release {tag}")
    missing = set(hashes)
    for asset in release["assets"]:
        name = asset["name"]
        if (
            name not in missing
            or asset["state"] != "uploaded"
            or asset.get("digest") != f"sha256:{hashes[name]}"
        ):
            raise ValueError(f"unexpected or mismatched release asset: {name}")
        missing.remove(name)
    if missing and not release["draft"]:
        raise ValueError(f"incomplete published release: {sorted(missing)}")
    return missing


def publish(dist, version):
    hashes, sums, ruby = verify(dist, version)
    if sums != (dist / "SHA256SUMS").read_bytes() or ruby != (dist / "cult.rb").read_bytes():
        raise ValueError("release metadata differs from the Homebrew test")
    hashes["SHA256SUMS"] = sha256(dist / "SHA256SUMS")
    tag = f"v{version}"
    repo = api("GET", "")
    if repo["visibility"] != "public" or repo["default_branch"] != "main":
        raise ValueError(f"expected public {TAP} with default branch main")

    release = find_release(version)
    current = api("GET", FORMULA)
    old = None
    if current:
        old = base64.b64decode(current["content"])
        versions = re.findall(r'^  version "([^"]+)"$', old.decode(), re.MULTILINE)
        if len(versions) != 1 or version_key(versions[0]) > version_key(version):
            raise ValueError("unrecognized or newer tap formula")
        if versions[0] == version and (old != ruby or not release or release["draft"]):
            raise ValueError(f"conflicting formula for {tag}")

    if not release:
        release = api(
            "POST", "/releases", tag_name=tag, target_commitish="main",
            name=f"Cult {version}", draft=True,
        )
    path = f"/releases/{release['id']}"
    for name in sorted(check_assets(release, tag, hashes)):
        api("POST", f"{path}/assets?name={name}", upload=dist / name)
    if release["draft"]:
        draft = api("GET", path)
        if not draft["draft"] or check_assets(draft, tag, hashes):
            raise ValueError(f"changed or incomplete draft for {tag}")
        release = api("PATCH", path, draft=False)
    if release["draft"] or check_assets(release, tag, hashes):
        raise ValueError("could not verify published release")

    if old != ruby:
        # The old blob SHA prevents overwriting a concurrent formula change.
        api(
            "PUT", FORMULA, branch="main", message=f"cult {version}",
            content=base64.b64encode(ruby).decode(),
            **({"sha": current["sha"]} if current else {}),
        )


if __name__ == "__main__":
    version = cargo_version(os.environ["GITHUB_REF_NAME"])
    if os.environ["GITHUB_REF"] != f"refs/tags/v{version}":
        raise ValueError("publishing requires a version tag")
    if not os.getenv("CULT_TAP_TOKEN"):
        raise ValueError("CULT_TAP_TOKEN is required in the tap-release environment")
    publish(DIST, version)
    print(f"Verified {TAP} release v{version} and Formula/cult.rb")
