"""Offline regressions for the release version output gate."""

import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("check-release-version.py")
spec = importlib.util.spec_from_file_location("check_release_version", SCRIPT)
checker = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checker)
SHA = "123456789" + "a" * 31
DATE = "2026-11-14"
PREVIEW = "shine 2.10.0-preview"
PREVIEW_OUTPUT = f"{PREVIEW} ({SHA[:9]} {DATE})"


class ReleaseVersion(unittest.TestCase):
    def plan(self, version, channel="rehearsal", **overrides):
        metadata = {
            "packages": [
                {"name": "shine-core", "version": version},
                {
                    "name": "shine-cli",
                    "version": version,
                    "dependencies": [{"name": "shine-core", "req": "^" + version}],
                },
            ]
        }
        env = dict(
            PACKAGE_CHANNEL=channel,
            GITHUB_EVENT_NAME="push" if channel == "release" else "workflow_dispatch",
            GITHUB_REF="refs/heads/next",
            GITHUB_SHA=SHA,
            SHINE_GIT_SHA=SHA,
            CANDIDATE_SHA=SHA,
            RC_VERSION=version,
        )
        return metadata, env | overrides

    def test_channels_bind_archive_and_version(self):
        for version, suffix in (("3.0.0", "-preview"), ("3.0.0-rc.1", ".preview")):
            for channel, ref, archive, expected in (
                ("release", "refs/tags/v" + version, "v" + version, version),
                ("preview", "refs/heads/release", "preview", version + suffix),
            ):
                with self.subTest(channel=channel, version=version):
                    args = self.plan(version, channel, GITHUB_REF=ref)
                    self.assertEqual(checker.package_plan(*args), (archive, expected))
                    if channel == "preview":
                        args[1]["GITHUB_EVENT_NAME"] = "schedule"
                        self.assertEqual(
                            checker.package_plan(*args), (archive, expected)
                        )

        data, env = self.plan("3.0.0-rc.1")
        result = subprocess.run(
            [sys.executable, str(SCRIPT), "--plan"],
            env=os.environ | env,
            input=json.dumps(data),
            capture_output=True,
            text=True,
            check=True,
        )
        self.assertEqual(
            result.stdout,
            "ARCHIVE_VERSION=v3.0.0-rc.1\nEXPECTED_VERSION=3.0.0-rc.1\n",
        )

    def test_wrong_candidate_or_channel_cannot_select_an_archive(self):
        rc = "3.0.0-rc.1"
        for args in [
            self.plan("3.0.0"),
            self.plan(rc + ".preview"),
            self.plan(rc, RC_VERSION="3.0.0-rc.2"),
            self.plan(rc, CANDIDATE_SHA=SHA[:9]),
            self.plan(rc, SHINE_GIT_SHA="b" * 40),
            self.plan(rc, GITHUB_REF="refs/tags/v" + rc),
            self.plan(rc, GITHUB_EVENT_NAME="push"),
            self.plan(rc, "release", GITHUB_REF="refs/tags/v3.0.0"),
            self.plan(
                rc,
                "release",
                GITHUB_REF="refs/tags/v" + rc,
                GITHUB_EVENT_NAME="workflow_dispatch",
            ),
            self.plan(
                rc, "preview", GITHUB_REF="refs/heads/release", GITHUB_EVENT_NAME="push"
            ),
            self.plan(rc, "preview"),
            self.plan(rc, "other"),
        ]:
            with self.subTest(env=args[1]), self.assertRaises(ValueError):
                checker.package_plan(*args)
        data, env = self.plan(rc)
        data["packages"][0]["version"] = "3.0.0"
        with self.assertRaises(ValueError):
            checker.package_plan(data, env)
        data, env = self.plan(rc)
        data["packages"][1]["dependencies"][0]["req"] = "^2.14.2"
        with self.assertRaises(ValueError):
            checker.package_plan(data, env)

    def test_rc_rejects_other_valid_versions_at_the_same_commit(self):
        for version in ("3.0.0", "3.0.0-rc.2", "3.0.0-rc.1.preview", "3.0.0-rc.1+dev"):
            with self.subTest(version=version), self.assertRaises(ValueError):
                checker.check_version(
                    f"shine {version} ({SHA[:9]} {DATE})", SHA, DATE, "3.0.0-rc.1"
                )

    def test_complete_stable_preview_and_prerelease_versions(self):
        for version in (
            "2.10.0",
            "2.10.0-preview",
            "3.0.0-rc.1",
            "2.11.0-rc.1.preview",
            "2.10.0+dev.1",
        ):
            with self.subTest(version=version):
                checker.check_version(
                    f"shine {version} ({SHA[:9]} {DATE})\r\n", SHA, DATE, version
                )

    def test_rejects_invalid_version_output(self):
        for output in (
            PREVIEW,
            f"{PREVIEW} ({SHA[:9]})",
            f"{PREVIEW} ({DATE})",
            f"{PREVIEW} (987654321 {DATE})",
            f"{PREVIEW} ({SHA[:9]} 2026-11-13)",
            f"{PREVIEW} ({SHA} {DATE})",
            "",
            "warning\n" + PREVIEW_OUTPUT,
            PREVIEW_OUTPUT + "\nextra",
            PREVIEW_OUTPUT.replace("2.10.0-preview", "unknown"),
        ):
            with self.subTest(output=output), self.assertRaises(ValueError):
                checker.check_version(output, SHA, DATE, "2.10.0-preview")

    def test_rejects_invalid_expected_metadata(self):
        for sha, date in (("", DATE), (SHA[:8], DATE), (SHA, ""), (SHA, "2026-02-30")):
            with self.subTest(sha=sha, date=date), self.assertRaises(ValueError):
                checker.check_version(
                    f"{PREVIEW} ({sha[:9]} {date})", sha, date, "2.10.0-preview"
                )

    def test_cli_exit_status_and_output(self):
        good = PREVIEW_OUTPUT + "\n"
        for output, code in ((good, 0), (PREVIEW + "\n", 1)):
            with self.subTest(output=output):
                result = subprocess.run(
                    [sys.executable, str(SCRIPT), SHA, DATE, "2.10.0-preview"],
                    input=output,
                    text=True,
                    capture_output=True,
                )
                self.assertEqual(result.returncode, code, result.stderr)
                if code == 0:
                    self.assertEqual(result.stdout, good)
                else:
                    self.assertIn("release version check failed", result.stderr)

    @unittest.skipIf(os.name == "nt", "Linux container setup uses a POSIX shell")
    def test_container_checkout_trust_is_scoped_and_survives_checkout(self):
        # Execute the production workflow command, not a copied trust setup.
        workflow = SCRIPT.parents[1] / ".github/workflows/package-assets.yml"
        lines = workflow.read_text().splitlines()
        start = lines.index("      - name: Trust checkout in Linux container") + 1
        step = []
        for line in lines[start:]:
            if line.startswith("      - "):
                break
            step.append(line)
        command = next(
            line[len("        run: ") :]
            for line in step
            if line.startswith("        run: ")
        )
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory).resolve()
            repo, other = base / "checkout", base / "other"
            env = {
                key: value
                for key, value in os.environ.items()
                if not key.startswith("GIT_")
            }
            env.update(
                HOME=str(base),
                GIT_CONFIG_GLOBAL=str(base / "job.gitconfig"),
                GIT_CONFIG_NOSYSTEM="1",
                LC_ALL="C",
            )

            def git(*args, cwd=repo, check=True):
                return subprocess.run(
                    ["git", *args],
                    cwd=cwd,
                    env=env,
                    text=True,
                    capture_output=True,
                    check=check,
                )

            for path in (repo, other):
                git("init", str(path), cwd=base)
            git(
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--allow-empty",
                "-m",
                "fixture",
            )
            expected = git("rev-parse", "HEAD").stdout
            # Checkout wrote trust into a separate temporary global config.
            git(
                "config",
                "--file",
                str(base / "checkout.gitconfig"),
                "--add",
                "safe.directory",
                str(repo),
            )
            env.update(GIT_TEST_ASSUME_DIFFERENT_OWNER="1", GITHUB_WORKSPACE=str(repo))
            before = git("rev-parse", "HEAD", check=False)
            self.assertEqual(before.returncode, 128, before.stderr)
            self.assertIn("dubious ownership", before.stderr)
            subprocess.run(["sh", "-e", "-c", command], cwd=repo, env=env, check=True)
            self.assertEqual(git("rev-parse", "HEAD").stdout, expected)
            self.assertRegex(
                git("show", "-s", "--format=%cs", "HEAD").stdout.strip(),
                r"^\d{4}-\d{2}-\d{2}$",
            )
            self.assertEqual(
                git(
                    "config", "--global", "--get-all", "safe.directory"
                ).stdout.splitlines(),
                [str(repo)],
            )
            rejected = git("rev-parse", "--git-dir", cwd=other, check=False)
            self.assertEqual(rejected.returncode, 128, rejected.stderr)
            self.assertIn("dubious ownership", rejected.stderr)


if __name__ == "__main__":
    unittest.main()
