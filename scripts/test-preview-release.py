"""Offline checks for the completion gate and pre-publication asset inventory."""

from pathlib import Path
import os
import runpy
import subprocess
import tempfile
import unittest
from unittest.mock import patch


preview = runpy.run_path(str(Path(__file__).with_name("preview-release.py")))


class PreviewTests(unittest.TestCase):
    def test_published_commit_and_complete_uploads_are_required(self):
        expected = preview["asset_names"]()
        assets = [
            dict(name=name, state="uploaded", size=4) for name in sorted(expected)
        ]
        release = dict(
            body="- Commit: `abc`", prerelease=True, draft=False, assets=assets
        )
        complete = preview["complete"]
        self.assertTrue(complete(release, "abc", expected))
        for change in [
            dict(draft=True),
            dict(prerelease=False),
            dict(body="- Commit: `previous`"),
            dict(assets=assets[:-1]),
            dict(assets=[*assets[:-1], dict(assets[-1], state="starter")]),
            dict(assets=[*assets[:-1], dict(assets[-1], size=0)]),
        ]:
            self.assertFalse(complete(release | change, "abc", expected))

    def test_interrupted_upload_leaves_next_scheduled_run_eligible(self):
        sha = "abc"
        calls = []

        def fail_upload(command, *, check):
            calls.append(command)
            if command[:3] == ["gh", "release", "create"]:
                raise subprocess.CalledProcessError(1, command)

        main = preview["main"]
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / "output"
            draft = dict(
                id=123,
                body=f"- Commit: `{sha}`",
                draft=True,
                prerelease=True,
                assets=[],
            )
            with (
                patch.dict(os.environ, GITHUB_SHA=sha, GITHUB_OUTPUT=str(output)),
                patch.object(
                    subprocess,
                    "check_output",
                    return_value=f"{sha}\trefs/heads/release\n",
                ),
                patch.dict(
                    main.__globals__,
                    previews=lambda: [draft],
                    local_assets=lambda *_: [],
                ),
            ):
                with patch.object(subprocess, "run", side_effect=fail_upload):
                    with self.assertRaises(subprocess.CalledProcessError):
                        main("publish")
                self.assertIn("--draft", calls[-1])
                self.assertFalse(
                    any(command[:3] == ["gh", "release", "edit"] for command in calls)
                )
                with patch.object(
                    subprocess,
                    "run",
                    return_value=subprocess.CompletedProcess(
                        ["git", "rev-parse"], 0, stdout=sha
                    ),
                ):
                    main("check")
            self.assertEqual(output.read_text(), "needs_publish=true\n")

    def test_old_run_cannot_replace_a_newer_preview(self):
        main = preview["main"]
        with (
            patch.dict(os.environ, GITHUB_SHA="old"),
            patch.dict(
                main.__globals__,
                previews=lambda: [dict(id=123)],
                local_assets=lambda *_: [],
            ),
            patch.object(
                subprocess, "check_output", return_value="new\trefs/heads/release\n"
            ) as lookup,
            patch.object(subprocess, "run") as mutate,
        ):
            main("publish")
            lookup.assert_called_once_with(
                ["git", "ls-remote", "--exit-code", "origin", "refs/heads/release"],
                text=True,
            )
            mutate.assert_not_called()

    def test_all_platforms_and_both_installers_are_required_before_replacing_preview(
        self,
    ):
        expected = preview["asset_names"]()
        local_assets = preview["local_assets"]
        with tempfile.TemporaryDirectory() as tmp:
            dist = Path(tmp)
            for name in expected:
                directory = dist / (
                    "installers" if name.startswith("install.") else name[:-7]
                )
                directory.mkdir(exist_ok=True)
                (directory / name).write_bytes(b"artifact")
            self.assertEqual({p.name for p in local_assets(dist, expected)}, expected)
            duplicate = dist / "other" / "install.sh"
            duplicate.parent.mkdir()
            duplicate.write_bytes(b"duplicate")
            with self.assertRaisesRegex(ValueError, "Duplicate"):
                local_assets(dist, expected)
            duplicate.unlink()
            (dist / "installers" / "install.ps1").unlink()
            with self.assertRaisesRegex(ValueError, "Missing"):
                local_assets(dist, expected)


if __name__ == "__main__":
    unittest.main()
