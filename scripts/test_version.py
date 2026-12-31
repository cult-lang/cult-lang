"""Exercise the real build script without rebuilding Cult or changing its checkout."""

import os
from pathlib import Path
import subprocess
import tempfile
import unittest


class BuildVersion(unittest.TestCase):
    def test_git_history_and_source_archive(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            script = repo / ("build.exe" if os.name == "nt" else "build")
            env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
            date = "2025-01-01T00:00:00Z"
            env.update(CARGO_PKG_VERSION="2.0.0", GIT_CONFIG_NOSYSTEM="1",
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
            tracked = repo / "file"
            tracked.write_text("clean")
            git("add", "file")
            git("commit", "-qm", "initial")
            check("v2.0.0-dev-g" + git("rev-parse", "--short=7", "HEAD"))
            git("tag", "-a", "v1.2.3", "-m", "release")
            check("v1.2.3")
            for i in range(5):
                git("commit", "-qm", str(i), "--allow-empty")
            git("tag", "v2.0.0-rc.1")
            git("tag", "v02.0.0")
            version = "v1.2.3-5-g" + git("rev-parse", "--short=7", "HEAD")
            check(version)
            tracked.write_text("dirty")
            check(version + "-dirty")

            # An unpacked archive must ignore even a tagged parent repository.
            archive = repo / "archive"
            archive.mkdir()
            check("v2.0.0-dev", archive)
