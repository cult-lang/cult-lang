import unittest
from unittest.mock import ANY, call, patch

import member_card as card


REPO = "/repos/org/cult"
COMMENTS = REPO + "/issues/7/comments"
NEXT = '<https://api.github.com/example?page=2>; rel="next"'
AUTHOR = {"id": 42, "login": "sam", "type": "User"}
BOT = {"id": 41898282, "type": "Bot"}


def pull(identifier, user=AUTHOR, branch="master", merged="2026-01-01"):
    return {"id": identifier, "user": user, "base": {"ref": branch}, "merged_at": merged}


class MemberCard(unittest.TestCase):
    def setUp(self):
        self.event = {"action": "closed", "pull_request": dict(pull(90), number=7, merged=True)}
        mock = patch.object(card, "request")
        self.api = mock.start()
        self.addCleanup(mock.stop)

    def test_skips_ineligible_events(self):
        for change in ({"merged": False}, {"base": {"ref": "dev"}}, {"user": None},
                       {"user": dict(AUTHOR, type="Bot")}, {"user": dict(AUTHOR, login="ghost")}):
            card.post(dict(self.event, pull_request={**self.event["pull_request"], **change}), "org/cult")
        card.post(dict(self.event, action="opened"), "org/cult")
        self.api.assert_not_called()

    def test_public_name_only(self):
        for name in (None, "", "  ", "Sam\n```", "Sam\nLee", "`Sam`", "Sam\x00",
                     "@team", "sam@example.com", "李"):
            with self.subTest(name=name):
                self.api.return_value = ({"id": 42, "name": name, "email": "private@example.com"}, "")
                self.assertIsNone(card.display_name(AUTHOR))
        self.api.return_value = ({"id": 99, "name": "Wrong"}, "")
        self.assertIsNone(card.display_name(AUTHOR))

    def test_count_all_pages_and_include_lagging_event(self):
        self.api.side_effect = [
            ([pull(1), pull(2, merged=None), pull(3, branch="dev")], NEXT),
            ([pull(1), pull(4, dict(AUTHOR, login="old")), pull(5, None),
              pull(6, dict(AUTHOR, id=43))], ""),
            ({"id": 42, "name": " Sam Lee "}, ""),
            ([{"id": 10, "user": AUTHOR, "body": card.MARKER}], ""),
            ({}, ""),
        ]
        card.post(self.event, "org/cult")
        pulls = REPO + "/pulls?state=closed&base=master&per_page=100&page="
        self.assertEqual(self.api.call_args_list, [
            call(pulls + "1"), call(pulls + "2"), call("/users/sam"),
            call(COMMENTS + "?per_page=100&page=1"), call(COMMENTS, "POST", ANY)])
        body = self.api.call_args.args[2]["body"]
        self.assertTrue(body.startswith(card.MARKER))
        ascii_card = body.split("```")[1].strip().splitlines()
        self.assertEqual(len(set(map(len, ascii_card))), 1)
        for field in ("CULT MEMBER", "NAME Sam Lee", "GITHUB @sam", "MERGED PRS 3",
                      "ONE LANGUAGE. ONE CULT."):
            self.assertIn(field, " ".join(body.split()))
        self.assertIn("(https://github.com/sam)", body.split("```")[2])

    def test_rerun_updates_only_marked_actions_comment_without_profile(self):
        self.api.side_effect = [
            ([pull(90)], ""), OSError("profile unavailable"),
            ([{"id": 11, "user": AUTHOR, "body": card.MARKER},
              {"id": 12, "user": BOT, "body": "other workflow"},
              {"id": 13, "user": dict(BOT, id=123), "body": card.MARKER}], NEXT),
            ([{"id": 14, "user": BOT, "body": card.MARKER + "\nold"}], ""),
            ({}, ""),
        ]
        card.post(self.event, "org/cult")
        self.api.assert_called_with(REPO + "/issues/comments/14", "PATCH",
                                    {"body": card.render("sam", None, 1)})
        self.assertNotIn("NAME", self.api.call_args.args[2]["body"])

    def test_required_api_failures_propagate(self):
        for index in (0, 2, 3):
            self.api.side_effect = [([], ""), ({}, ""), ([], "")][:index] + [OSError()]
            with self.assertRaises(OSError):
                card.post(self.event, "org/cult")
