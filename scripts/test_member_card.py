import os
import subprocess
import tempfile
import unittest
from unittest.mock import call, patch

import member_card as card


REPO = "/repos/org/cult"
PULLS = REPO + "/pulls?state=closed&base=master&per_page=100&page="
COMMENTS = REPO + "/issues/7/comments"
NEXT = '<https://api.github.com/example?page=2>; rel="next"'
AUTHOR = {"id": 42, "login": "sam", "type": "User"}
BOT = {"id": 41898282, "type": "Bot"}
OLD, FIRST, LAST = ("a" * 40, "b" * 40, "c" * 40)
EVENT = {"ref": "refs/heads/master", "before": OLD, "after": LAST,
         "created": False, "deleted": False, "forced": False}


def pull(number, sha=FIRST, user=AUTHOR, branch="master", merged="2026-01-01"):
    return {"number": number, "user": user, "base": {"ref": branch},
            "merged_at": merged, "merge_commit_sha": sha}


class PushRange(unittest.TestCase):
    def test_real_history(self):
        with tempfile.TemporaryDirectory() as directory:
            with patch.dict(os.environ, {"GIT_DIR": directory + "/.git",
                                         "GIT_WORK_TREE": directory}):
                def git(*args):
                    return subprocess.check_output(
                        ["git", "-c", "user.name=Test", "-c", "user.email=test@example.org",
                         *args], text=True).strip()

                def commit(label):
                    git("commit", "--allow-empty", "-m", label)
                    return git("rev-parse", "HEAD")

                git("init", "-q", "-b", "master")
                before = commit("base")
                git("checkout", "-qb", "topic")
                topic = commit("topic")
                git("checkout", "-q", "master")
                direct = commit("direct")
                git("merge", "--no-edit", "topic")
                merge = git("rev-parse", "HEAD")
                after = commit("squash")
                self.assertEqual(card.introduced(dict(EVENT, before=before, after=after)),
                                 {topic, direct, merge, after})
                self.assertFalse(card.introduced(dict(EVENT, before=topic, after=direct)))
                self.assertFalse(card.introduced(dict(EVENT, before=after, after=after)))

    @patch.object(card.subprocess, "run")
    def test_skip_and_validate_before_git(self, run):
        for change in ({"ref": "refs/heads/dev"}, {"created": True}, {"deleted": True},
                       {"forced": True}, {"before": "0" * 40}, {"after": "0" * 40}):
            self.assertFalse(card.introduced(dict(EVENT, **change)))
        for key in ("before", "after"):
            for value in (None, 10, "a" * 39, "z" * 40, LAST + "\n", "--all; echo"):
                with self.assertRaises(ValueError):
                    card.introduced({**EVENT, key: value})
        run.assert_not_called()

    @patch.object(card.subprocess, "run", return_value=subprocess.CompletedProcess("git", 128))
    def test_git_error(self, run):
        with self.assertRaises(subprocess.CalledProcessError):
            card.introduced(EVENT)


class MemberCard(unittest.TestCase):
    def setUp(self):
        self.api = self.enterContext(patch.object(card, "request"))
        self.sleep = self.enterContext(patch.object(card.time, "sleep"))
        self.enterContext(patch.object(card, "introduced", return_value={FIRST, LAST}))

    def test_multiple_merges_and_delayed_listing(self):
        first_page = ([pull(1, OLD, dict(AUTHOR, login="old")), pull(7),
                       pull(2, merged=None), pull(3, branch="dev")], NEXT)
        second_page = ([pull(7), pull(8, LAST), pull(9, LAST, dict(AUTHOR, id=43, login="jo"))], "")
        self.api.side_effect = [first_page, ([], ""), first_page, ([], ""),
                                first_page, second_page] + [([], ""), ({}, "")] * 3
        card.post(EVENT, "org/cult")
        self.assertEqual(self.sleep.call_args_list, [call(5), call(5)])
        expected = [call(PULLS + "1"), call(PULLS + "2")] * 3
        for number, login, count in ((7, "sam", 3), (8, "sam", 3), (9, "jo", 1)):
            path = f"{REPO}/issues/{number}/comments"
            expected.extend([call(path + "?per_page=100&page=1"),
                             call(path, "POST", {"body": card.render(login, count)})])
        self.assertEqual(self.api.call_args_list, expected)
        body = self.api.call_args_list[7].args[2]["body"]
        self.assertNotIn("NAME", body.upper())
        self.assertIn("(https://github.com/sam)", body)
        self.assertTrue(body.startswith(card.MARKER))
        for field in ("CULT MEMBER", "GITHUB @sam", "MERGED PRS 3", "ONE LANGUAGE. ONE CULT."):
            self.assertIn(field, " ".join(body.split()))
        self.assertEqual(len(set(map(len, body.split("```")[1].strip().splitlines()))), 1)

    def test_no_eligible_matches(self):
        missing = pull(1)
        del missing["user"]
        self.api.return_value = ([missing, pull(2, OLD), pull(3, user=None),
                                  pull(4, user=BOT), pull(5, user=dict(AUTHOR, login="ghost")),
                                  pull(6, user=dict(AUTHOR, login="bad\n```")),
                                  pull(7, merged=None), pull(8, branch="dev")], "")
        card.post(EVENT, "org/cult")
        self.assertEqual(self.api.call_args_list, [call(PULLS + "1")] * 3)

    def test_rerun_updates_only_marked_actions_comment(self):
        self.api.side_effect = [([pull(7)], "")] * 3 + [
            ([{"id": 11, "user": AUTHOR, "body": card.MARKER},
              {"id": 12, "user": BOT, "body": "other workflow"},
              {"id": 13, "user": dict(BOT, id=123), "body": card.MARKER}], NEXT),
            ([{"id": 14, "user": BOT, "body": card.MARKER + "\nold"}], ""),
            ({}, ""),
        ]
        card.post(EVENT, "org/cult")
        self.api.assert_called_with(REPO + "/issues/comments/14", "PATCH",
                                    {"body": card.render("sam", 1)})

    def test_required_api_failures_propagate(self):
        for index in range(5):
            self.api.side_effect = ([([pull(7)], "")] * 3 + [([], "")])[:index] + [OSError()]
            with self.assertRaises(OSError):
                card.post(EVENT, "org/cult")
        self.api.side_effect = [({}, "")]
        with self.assertRaises(ValueError):
            card.post(EVENT, "org/cult")
