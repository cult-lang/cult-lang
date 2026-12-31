"""Exercise the real build script without rebuilding Cult or changing its checkout."""

from contextlib import chdir
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import release


class BuildVersion(unittest.TestCase):
    def test_git_history_and_source_archive(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            script = repo / ("build.exe" if os.name == "nt" else "build")
            env = {k: v for k, v in os.environ.items() if not k.startswith(("GIT_", "GITHUB_"))}
            date = "2025-01-01T00:00:00Z"
            env.update(CARGO_PKG_VERSION="0.1.0", GIT_CONFIG_NOSYSTEM="1",
                       GIT_CONFIG_GLOBAL=os.devnull, GIT_AUTHOR_DATE=date, GIT_COMMITTER_DATE=date)
            subprocess.run(["rustc", "--edition=2024", "build.rs", "-o", script],
                           env=env, check=True)

            def git(*args):
                return subprocess.check_output(
                    ["git", "-c", "user.name=Test", "-c", "user.email=test@example.invalid", *args],
                    cwd=repo, env=env, text=True,
                ).strip()

            def check(expected, cwd=repo):
                output = subprocess.check_output([script], cwd=cwd, env=env, text=True)
                self.assertIn(f"cargo:rustc-env=CULT_VERSION={expected}", output.splitlines())

            git("init", "-q")
            tracked = repo / "Cargo.toml"
            tracked.write_text('[package]\nversion = "0.1.0"\n')
            git("add", "Cargo.toml")
            git("commit", "-qm", "initial")
            check("v0.1.0-dev-g" + git("rev-parse", "--short=7", "HEAD"))
            git("tag", "-a", "v0.1.1", "-m", "release")
            check("v0.1.1")
            with chdir(repo), patch.dict(os.environ, env, clear=True):
                self.assertEqual(release.release_version(), "0.1.1")
                git("tag", "v0.1.2")
                with self.assertRaisesRegex(ValueError, "exactly one"):
                    release.release_version()
                os.environ.update(GITHUB_REF_TYPE="tag", GITHUB_REF_NAME="v0.1.2",
                                  GITHUB_EVENT_NAME="push", GITHUB_REF="refs/tags/v0.1.2")
                self.assertEqual(release.release_version(publishing=True), "0.1.2")
            env.update(GITHUB_REF_TYPE="tag", GITHUB_REF_NAME="v0.1.2")
            check("v0.1.2")
            git("tag", "-d", "v0.1.2")
            for i in range(5):
                git("commit", "-qm", str(i), "--allow-empty")
            env["GITHUB_REF_NAME"] = "v0.1.1"
            result = subprocess.run([script], cwd=repo, env=env, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("expected stable tag v0.1.1 on clean HEAD", result.stderr)
            del env["GITHUB_REF_TYPE"], env["GITHUB_REF_NAME"]
            git("tag", "v2.0.0-rc.1")
            git("tag", "v02.0.0")
            with chdir(repo), patch.dict(os.environ, env, clear=True), self.assertRaises(ValueError):
                release.release_version()
            version = "v0.1.1-5-g" + git("rev-parse", "--short=7", "HEAD")
            check(version)
            tracked.write_text("dirty")
            check(version + "-dirty")

            # An unpacked archive must ignore even a tagged parent repository.
            archive = repo / "archive"
            archive.mkdir()
            check("v0.1.0-dev", archive)
