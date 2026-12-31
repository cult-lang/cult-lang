import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import notices
import publish
import release


class Notices(unittest.TestCase):
    @patch("notices.subprocess.check_output")
    def test_locked_crate_inputs(self, output):
        with tempfile.TemporaryDirectory() as tmp:
            packages = [
                dict(name=name, version="1.0.0", license="MIT",
                     source="registry+https://github.com/rust-lang/crates.io-index",
                     manifest_path=str(Path(tmp) / name / "Cargo.toml"))
                for name in ("spin", "libm", "bitflags", "inactive")
            ]
            tree = "cult v0.1.0\nspin v1.0.0 | MIT\nbitflags v1.0.0 | MIT\nlibm v1.0.0 | MIT\n"
            output.side_effect = [tree, json.dumps({"packages": packages})] * 3
            for crate, filename in notices.CRATE_FILES:
                path = Path(tmp) / crate / filename
                path.parent.mkdir(exist_ok=True)
                path.write_bytes(b"License text\r\n")
            text = notices.crate_notices()
            self.assertIn("Robin Freyler", text)
            self.assertIn("Mozilla Foundation", text)
            self.assertIn("David Schultz", text)
            self.assertNotIn("inactive", text)
            self.assertNotIn("\r", text)
            self.assertEqual(notices.crate_notices(), text)
            path.unlink()
            with self.assertRaises(FileNotFoundError):
                notices.crate_notices()


class Distribution(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.dist = Path(temp.name).resolve()
        self.version = "1.10.0"
        self.hashes = {}
        # Small fixtures keep the archive and publisher tests independent of Rust.
        doc = self.dist / "share/doc/rust"
        (doc / "licenses").mkdir(parents=True)
        for name in notices.RUST_LICENSES:
            (doc / "licenses" / f"{name}.txt").write_bytes(b"License text")
        (doc / "COPYRIGHT-library.html").write_bytes(
            b"<html><body>Copyright notices for The Rust Standard Library\n"
            b"Out-of-tree dependencies</body></html>"
        )
        crate = "Example crate | MIT\nCopyright A & B"
        self.enterContext(patch("notices.CRATES_SHA256", hashlib.sha256(crate.encode()).hexdigest()))
        with (
            patch("notices.crate_notices", return_value=crate),
            patch("notices.subprocess.check_output", return_value=str(self.dist)),
        ):
            self.notice = notices.collect()
        (self.dist / notices.NAME).write_bytes(self.notice)
        for target in release.TARGETS:
            for binary in release.binaries(target):
                (self.dist / binary).write_bytes(f"{target} {binary}".encode())
            name = release.filename(self.version, target)
            path = self.dist / name
            release.archive(path, target, self.dist)
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            self.hashes[name] = digest
            (self.dist / f"{name}.sha256").write_bytes(f"{digest}  {name}\n".encode())
        _, sums, ruby = release.verify(self.dist, self.version)
        (self.dist / "SHA256SUMS").write_bytes(sums)
        (self.dist / "cult.rb").write_bytes(ruby)

    @patch("publish.publish")
    @patch("release.subprocess.check_output")
    def test_publish_requires_stable_tag_push_at_head(self, tags, publish_dist):
        push = dict(GITHUB_EVENT_NAME="push", GITHUB_REF_TYPE="tag", GITHUB_REF_NAME="v0.1.1",
                    GITHUB_REF="refs/tags/v0.1.1", CULT_TAP_TOKEN="test")
        tags.return_value = "v0.1.1\n"
        for env in [dict(CULT_TAP_TOKEN="test"), dict(push, GITHUB_EVENT_NAME="pull_request"),
                    dict(push, GITHUB_REF_TYPE="branch"), dict(push, GITHUB_REF="refs/tags/v0.1.0")]:
            with patch.dict(os.environ, env, clear=True), self.assertRaises(ValueError):
                publish.main()
        for tag in ["", "0.1.1", "v01.0.0", "v1.0", "v1.2.3+git", "v1.0.0-rc.1", "v1.2.3\n"]:
            tags.return_value = tag + "\n"
            env = dict(push, GITHUB_REF_NAME=tag, GITHUB_REF=f"refs/tags/{tag}")
            with patch.dict(os.environ, env, clear=True), self.assertRaises(ValueError):
                publish.main()
        tags.return_value = "v0.1.0\n"
        with patch.dict(os.environ, push, clear=True), self.assertRaises(ValueError):
            publish.main()
        publish_dist.assert_not_called()

    @patch("release.subprocess.run")
    def test_archive_requires_exact_version_and_legacy_output(self, run):
        for version, legacy in [("v1.10.0-dirty", "cult 1.10.0-dirty"),
                                ("v1.10.0-5-gabc1234", "cult 1.10.0"),
                                ("v1.10.0", "cult 1.9.0")]:
            run.side_effect = [subprocess.CompletedProcess([], 0, stdout=line + "\n")
                               for line in (version, legacy)]
            with self.assertRaises(ValueError):
                release.smoke(self.dist, release.LINUX_INTEL, self.version)

    @patch("release.subprocess.run")
    def test_archive_smoke_uses_only_extracted_binaries(self, run):
        bundle = self.dist / "hello.bundle"
        bundle.mkdir()
        (self.dist / "hello.wasm").write_bytes(b"module")
        source = Path("examples/hello.cult").resolve()
        for target in release.TARGETS:
            cult, host = [self.dist / name for name in release.binaries(target)]
            expected = [
                ((cult, "version"), "v1.10.0\n"),
                ((cult, "--version"), "cult 1.10.0\n"),
                ((cult, "check", source), ""),
                ((cult, "build", source, "-o", "hello.wasm"), ""),
                ((host, "hello.wasm"), "12\n"),
                ((cult, "run", source), "12\n"),
                ((cult, "run", source, "--host", "wasmi"), "12\n"),
                ((cult, "bundle", source, "-o", "hello.bundle"), ""),
                ((bundle / host.name,), "12\n"),
            ]
            run.reset_mock()
            run.side_effect = [subprocess.CompletedProcess(cmd, 0, stdout=out)
                               for cmd, out in expected]
            (bundle / "app.wasm").write_bytes(b"module")
            release.smoke(self.dist, target, self.version)
            self.assertEqual([call.args[0] for call in run.call_args_list],
                             [cmd for cmd, _ in expected])
            for call in run.call_args_list:
                self.assertEqual(call.kwargs["env"]["PATH"], "")
                self.assertTrue(call.kwargs["check"])

        (bundle / "app.wasm").write_bytes(b"changed")
        run.side_effect = [subprocess.CompletedProcess(cmd, 0, stdout=out)
                           for cmd, out in expected]
        with self.assertRaisesRegex(ValueError, "bundled Wasm"):
            release.smoke(self.dist, target, self.version)

    def test_manifest_and_homebrew_routes(self):
        self.assertEqual(
            (self.dist / "SHA256SUMS").read_text().splitlines(),
            [f"{self.hashes[name]}  {name}" for name in sorted(self.hashes)],
        )
        ruby = (self.dist / "cult.rb").read_text()
        self.assertIn('version "1.10.0"', ruby)
        self.assertIn('assert_equal "v#{version}", shell_output("#{bin}/cult version").strip', ruby)
        self.assertIn('assert_equal "cult #{version}", shell_output("#{bin}/cult --version").strip', ruby)
        self.assertNotIn("depends_on", ruby)
        self.assertNotIn("caveats", ruby)
        self.assertIn('bin.install "cult", "cult-host-wasmi"', ruby)
        self.assertIn(f'pkgshare.install "{notices.NAME}"', ruby)
        self.assertIn(f'assert_path_exists pkgshare/"{notices.NAME}"', ruby)
        self.assertNotIn("windows", ruby)
        self.assertEqual(ruby.count('url "'), 4)
        for os, platform in [("macos", "apple-darwin"), ("linux", "unknown-linux-gnu")]:
            block = ruby.split(f"on_{os} do\n")[1].split("\n  end")[0]
            for cpu, arch in [("arm", "aarch64"), ("intel", "x86_64")]:
                name = f"cult-1.10.0-{arch}-{platform}.tar.gz"
                url = f"https://github.com/cult-lang/homebrew-cult/releases/download/v1.10.0/{name}"
                route = block.split(f"on_{cpu} do\n")[1].split("\n    end")[0]
                self.assertIn(f'url "{url}"\n      sha256 "{self.hashes[name]}"', route)

    def test_homebrew_tests_both_binaries_without_path_on_every_platform(self):
        ruby = (self.dist / "cult.rb").read_text()
        tests = ruby.split("  test do\n")[1].split('ENV["PATH"] = ""')[1]
        self.assertNotIn("OS.", tests)
        self.assertNotIn("Hardware::CPU", tests)
        self.assertIn("cult-host-wasmi hello.wasm", tests)
        self.assertIn("cult run hello.cult --host wasmi", tests)
        self.assertIn('cult run hello.cult"', tests)
        self.assertIn('system bin/"cult", "bundle", "hello.cult"', tests)
        self.assertIn("hello.bundle/app.wasm", tests)
        self.assertIn("./hello.bundle/cult-host-wasmi", tests)

    def test_archives_contain_only_the_executable_pair_and_notices(self):
        for target in release.TARGETS:
            path = self.dist / release.filename(self.version, target)
            dest = self.dist / target
            release.verify_archive(path, target, dest)
            suffix = ".exe" if target == release.WINDOWS else ""
            self.assertEqual({p.name for p in dest.iterdir()},
                             {"cult" + suffix, "cult-host-wasmi" + suffix, notices.NAME})
            self.assertEqual((dest / notices.NAME).read_bytes(), self.notice)
            for binary in release.binaries(target):
                self.assertEqual((dest / binary).read_text(), f"{target} {binary}")
        path = self.dist / release.filename(self.version, release.WINDOWS)
        with zipfile.ZipFile(path, "a") as package:
            package.writestr("src/private.rs", "unexpected")
        with self.assertRaises(ValueError):
            release.verify_archive(path, release.WINDOWS)

    def test_invalid_notices_rejected_even_with_matching_archive_checksums(self):
        self.assertIn(b"Copyright A &amp; B", self.notice)
        for target in (release.LINUX_INTEL, release.WINDOWS):
            path = self.dist / release.filename(self.version, target)
            checksum = self.dist / f"{path.name}.sha256"
            original = path.read_bytes()
            for bad in (b"", self.notice.replace(b"MIT", b"other", 1),
                        self.notice.replace(b"License text", b""), self.notice[:-10]):
                (self.dist / notices.NAME).write_bytes(bad)
                release.archive(path, target, self.dist)
                digest = release.sha256(path)
                checksum.write_bytes(f"{digest}  {path.name}\n".encode())
                with self.assertRaisesRegex(ValueError, "notices"):
                    release.verify(self.dist, self.version)
            path.write_bytes(original)
            checksum.write_bytes(f"{self.hashes[path.name]}  {path.name}\n".encode())

    def test_incomplete_or_corrupt_set(self):
        path = next(self.dist.glob("*.tar.gz"))
        path.write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "checksum"):
            release.verify(self.dist, self.version)
        path.unlink()
        with self.assertRaises(FileNotFoundError):
            release.verify(self.dist, self.version)

    @patch("publish.api")
    def test_metadata_checked_before_network_access(self, api):
        for name in ["cult.rb", "SHA256SUMS"]:
            path = self.dist / name
            original = path.read_bytes()
            path.write_bytes(b"modified")
            with self.assertRaises(ValueError):
                publish.publish(self.dist, self.version)
            path.write_bytes(original)
        api.assert_not_called()

    @patch("publish.api")
    def test_publish_resumes_draft_then_retries_only_the_formula(self, api):
        draft = dict(id=7, tag_name="v1.10.0", prerelease=False, draft=True, assets=[])
        releases = []
        current = dict(content=base64.b64encode(b'  version "1.9.0"\n'), sha="old")
        fail = ["upload", "formula"]

        def request(method, path, **kwargs):
            if method == "GET":
                return {
                    "": dict(visibility="public", default_branch="main"),
                    "/releases?per_page=100&page=1": releases,
                    publish.FORMULA: current,
                    "/releases/7": draft,
                }[path]
            if method == "POST" and path == "/releases":
                self.assertTrue(kwargs["draft"])
                self.assertEqual(kwargs["tag_name"], "v1.10.0")
                releases.append(draft)
                return draft
            if method == "POST":
                self.assertTrue(draft["draft"])
                file = kwargs["upload"]
                self.assertEqual(path, f"/releases/7/assets?name={file.name}")
                if len(draft["assets"]) == 1 and fail[0] == "upload":
                    raise RuntimeError(fail.pop(0))
                draft["assets"].append(dict(name=file.name, state="uploaded",
                                            digest=f"sha256:{release.sha256(file)}"))
            elif method == "PATCH":
                self.assertEqual(path, "/releases/7")
                self.assertEqual({a["name"] for a in draft["assets"]},
                                 set(self.hashes) | {"SHA256SUMS"})
                draft.update(kwargs)
                return draft
            else:
                self.assertEqual((method, path), ("PUT", publish.FORMULA))
                self.assertFalse(draft["draft"])
                self.assertEqual(kwargs["sha"], "old")
                self.assertEqual(base64.b64decode(kwargs["content"]), (self.dist / "cult.rb").read_bytes())
                if fail:
                    raise RuntimeError(fail.pop(0))
                current.update(kwargs)

        api.side_effect = request
        for failure in ["upload", "formula"]:
            with self.assertRaisesRegex(RuntimeError, failure):
                publish.publish(self.dist, self.version)
        publish.publish(self.dist, self.version)
        api.reset_mock()
        publish.publish(self.dist, self.version)
        self.assertTrue(all(call.args[0] == "GET" for call in api.call_args_list))

    @patch("publish.api")
    def test_first_formula_can_follow_a_completed_release(self, api):
        hashes = {**self.hashes, "SHA256SUMS": release.sha256(self.dist / "SHA256SUMS")}
        assets = [
            dict(name=name, state="uploaded", digest=f"sha256:{digest}")
            for name, digest in hashes.items()
        ]
        api.side_effect = [
            dict(visibility="public", default_branch="main"),
            [dict(id=1, draft=False, tag_name="v1.10.0", prerelease=False, assets=assets)],
            None,  # no formula yet
            {},
        ]
        publish.publish(self.dist, self.version)
        api.assert_called_with(
            "PUT", "/contents/Formula/cult.rb", branch="main", message="cult 1.10.0",
            content=base64.b64encode((self.dist / "cult.rb").read_bytes()).decode(),
        )

    @patch("publish.api")
    def test_no_rollback_or_replacement(self, api):
        repo = dict(visibility="public", default_branch="main")
        newer = dict(content=base64.b64encode(b'  version "1.11.0"\n'))
        for responses in [
            [repo, [dict(tag_name="v2.0.0")]],
            [repo, [], newer],
            [repo, [dict(tag_name="v1.10.0", draft=False, prerelease=False, id=1, assets=[])], None],
        ]:
            api.side_effect = responses
            with self.assertRaises(ValueError):
                publish.publish(self.dist, self.version)
        self.assertTrue(all(call.args[0] == "GET" for call in api.call_args_list))
        bad = dict(name=next(iter(self.hashes)), state="uploaded", digest="sha256:wrong")
        for draft in [True, False]:
            info = dict(tag_name="v1.10.0", prerelease=False, assets=[bad], draft=draft)
            with self.assertRaises(ValueError):
                publish.check_assets(info, "v1.10.0", self.hashes)
