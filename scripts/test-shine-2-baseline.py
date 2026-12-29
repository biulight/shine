#!/usr/bin/env python3
"""Replay 2.14.2 histories for the 3.0 migration. Old failures are observations.

Run with Python 3.11+ on POSIX and a trusted 2.14.2 binary. All values are
synthetic. The tool stand-ins below deliberately do no cryptography.
"""

import json
import os
import subprocess
import sys
import tempfile
import time
import tomllib
import unittest
from pathlib import Path

if os.name != "posix":
    raise SystemExit("Requires POSIX shell probes and file locks.")

import fcntl


def executable(path, body):
    path.write_text("#!/bin/sh\nset -eu\n" + body + "\n")
    path.chmod(0o700)


class History(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="shine-2142-")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        # Shine reads HOME as Unicode. PATH must keep the probe directory intact.
        str(self.root).encode("utf-8")
        self.assertNotIn(os.pathsep, str(self.root))
        for parent in self.root.parents:
            if os.path.lexists(parent / "shine.config.toml"):
                self.fail("Choose a temporary directory outside any Shine project")
        self.state = self.root / "home/.shine"
        self.project = self.root / "project"
        self.tools = self.root / "tools"
        for directory in (self.state, self.project, self.tools):
            directory.mkdir(parents=True)
        self.user = self.state / "config.toml"
        self.local = self.project / "shine.config.toml"
        self.user.write_text("schema_version = 2\n")
        (self.tools / "shine").symlink_to(BINARY)
        self.env = dict(
            HOME=str(self.state.parent),
            TMPDIR=str(self.root),
            SHINE_CONFIG_DIR=str(self.state),
            PATH=f"{self.tools}:/usr/bin:/bin",
            NO_COLOR="1",
            GIT_CONFIG_NOSYSTEM="1",
            GIT_CONFIG_GLOBAL=os.devnull,
            GIT_ALLOW_PROTOCOL="file",
        )
        self.assertIn("2.14.2", self.call(BINARY, "--version").split())
        (self.state / "update-check.json").write_text(
            json.dumps(
                dict(latest_version="2.14.2", checked_at_unix_secs=int(time.time()))
            )
        )

    def call(self, *args, cwd=None, env=None, error=None, private=()):
        result = subprocess.run(
            args,
            cwd=cwd or self.root,
            env=self.env if env is None else env,
            capture_output=True,
            text=True,
            input="",
            timeout=15,
        )
        for value in private:
            self.assertNotIn(value, result.stdout)
            self.assertNotIn(value, result.stderr)
        if error is not None:
            self.assertEqual(result.returncode, 1, result)
            self.assertIn(error, result.stderr)
            self.assertEqual(result.stdout, "")
        else:
            self.assertEqual(result.returncode, 0, result)
        return result.stdout.strip()

    def shine(self, *args, **kwargs):
        return self.call(BINARY, *args, **kwargs)

    def test_default_path_and_project_change_the_source(self):
        (self.state / "presets").mkdir()
        self.local.touch()
        implicit = self.env.copy()
        del implicit["SHINE_CONFIG_DIR"]
        for env, cwd, flags, embedded in [
            (implicit, self.root, [], True),
            (implicit, self.root, ["--config-dir", self.state], False),
            (self.env, self.root, [], False),
            (self.env, self.project, [], True),
        ]:
            listing = self.shine(*flags, "app", "list", cwd=cwd, env=env)
            source = next(s for s in listing.splitlines() if "Preset Source" in s)
            expected = "built-in" if embedded else f"external · {self.state}/presets"
            self.assertEqual(source.split("Preset Source", 1)[1].strip(), expected)

    def test_mixed_source_and_cache(self):
        # A synthetic cache fragment has no ownership evidence or metadata.
        app = self.state / "presets/app"
        local = app / "stage-zero-local"
        cache = app / "stage-zero-cache"
        local.mkdir(parents=True)
        cache.mkdir()
        (local / "shine.toml").write_text("dest='~/demo'\n[[files]]\nsource='config'\n")
        (local / "config").write_text("source")
        (cache / "config").write_text("cached")
        self.local.touch()
        outside = self.shine("app", "list")
        inside = self.shine("app", "list", cwd=self.project)
        for category in (local, cache):
            self.assertIn(category.name, outside)
            self.assertNotIn(category.name, inside)
        self.assertEqual((local / "config").read_text(), "source")
        self.assertEqual((cache / "config").read_text(), "cached")

    def test_broken_project_blocks_read_only_loads(self):
        damaged = "field = ['private-probe'\n"
        self.local.write_text(damaged)
        for args in [("env", "proxy", "list"), ("upgrade",)]:
            self.shine(
                *args,
                cwd=self.project,
                error=f"Failed to parse project config file {self.local}",
                private=("private-probe",),
            )
            self.assertEqual(self.local.read_text(), damaged)

    def test_implicit_subdirectory_pulls_parent(self):
        def git(*args):
            return self.call(
                "git",
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                *args,
            )

        git("init", "-q", "origin")
        origin = self.root / "origin"
        (origin / ".gitignore").write_text("/runtime/\n")
        note = origin / "note"
        note.write_text("before")
        git("-C", origin, "add", ".")
        git("-C", origin, "commit", "-qm", "base")
        git("clone", "-q", "origin", "checkout")
        note.write_text("after")
        git("-C", origin, "commit", "-qam", "advance")
        checkout = self.root / "checkout"
        runtime = checkout / "runtime"
        (runtime / "presets").mkdir(parents=True)
        self.assertEqual((checkout / "note").read_text(), "before")
        self.shine("preset", "pull", env=dict(self.env, SHINE_CONFIG_DIR=str(runtime)))
        self.assertEqual((checkout / "note").read_text(), "after")
        self.assertEqual(
            git("-C", checkout, "rev-parse", "HEAD"),
            git("-C", origin, "rev-parse", "HEAD"),
        )

    def test_inactive_mirror_accepts_project_write(self):
        nested = self.state / "overlay/sub"
        nested.mkdir(parents=True)
        config = nested / "shine.config.toml"
        config.touch()
        self.shine("env", "set", "MARK", "local", "--project", cwd=nested)
        self.assertEqual(tomllib.loads(config.read_text())["env"]["MARK"], "local")
        self.assertTrue((nested / ".shine.config.toml.shine.lock").is_file())

    def test_relative_identity_follows_caller(self):
        executable(
            self.tools / "age",
            """
if [ "$1" = --version ]; then echo v1.3.2; exit; fi
echo decrypt >> "$TMPDIR/calls"
shift
while [ "$1" = -i ]; do cat "$2"; shift 2; done""",
        )
        self.user.write_text(
            "age_identity='id'\nage_identities=['second']\n[env]\nX_SECRET='age:eA=='\n"
        )
        for directory in (self.state, self.root, self.project):
            (directory / "id").write_text(directory.name)
            (directory / "second").write_text("-" + directory.name)
        for cwd in (self.root, self.project):
            self.assertEqual(
                self.shine("env", "secret", "decrypt", "X_SECRET", cwd=cwd),
                cwd.name + "-" + cwd.name,
            )
        self.local.write_text("age_identity='second'\n")
        self.assertEqual(
            self.shine("env", "secret", "decrypt", "X_SECRET", cwd=self.project),
            "-project",
        )
        default = self.state / "age/identity.txt"
        default.parent.mkdir()
        default.write_text("default")
        self.local.write_text("age_identities=[]\n")
        self.assertEqual(
            self.shine("env", "secret", "decrypt", "X_SECRET", cwd=self.project),
            "default",
        )
        calls = self.root / "calls"
        self.assertEqual(calls.read_text(), "decrypt\n" * 4)
        self.local.write_text("age_identity='missing'\n")
        self.shine(
            "env",
            "secret",
            "decrypt",
            "X_SECRET",
            cwd=self.project,
            error="age identity file not found: missing",
        )
        self.assertEqual(calls.read_text(), "decrypt\n" * 4)

    def test_cross_scope_plaintext_and_recipients(self):
        executable(
            self.tools / "gpg",
            """
printf '%s\\n' "$*" >> "$TMPDIR/args"
cat > "$TMPDIR/input"
printf fake""",
        )
        self.user.write_text(
            "gpg_recipients=['personal']\n[env]\nUSER_ONLY='user-probe'\n"
        )
        self.local.write_text(
            "gpg_recipients=['company']\n[env]\nPROJECT_ONLY='project-probe'\n"
        )
        backend_input = self.root / "input"
        for scope, key, expected, target in [
            ("--project", "USER_ONLY", "user-probe", self.local),
            ("--global", "PROJECT_ONLY", "project-probe", self.user),
        ]:
            self.shine(
                "env",
                "secret",
                "encrypt",
                scope,
                "--from",
                key,
                cwd=self.project,
                private=(expected,),
            )
            self.assertEqual(backend_input.read_text(), expected)
            saved = tomllib.loads(target.read_text())["env"]
            self.assertEqual(saved[key + "_SECRET"], "ZmFrZQ==")
        # B cannot be discovered by walking up from A.
        workspace = self.root / "B/shine.workspace.toml"
        workspace.parent.mkdir()
        workspace.write_text("[env]\nfiles=['source.toml']\n")
        source = workspace.parent / "source.toml"
        source.write_text("[secret]\nTOKEN='workspace-probe'\n")
        self.shine(
            "env",
            "secret",
            "seal",
            "--workspace",
            workspace,
            cwd=self.project,
            private=("workspace-probe",),
        )
        self.assertEqual(
            tomllib.loads(backend_input.read_text())["values"],
            {"TOKEN": "workspace-probe"},
        )
        sealed = tomllib.loads(source.read_text())
        self.assertEqual(sealed["secret"], {"TOKEN": True})
        self.assertEqual(sealed["payload"]["data"], "ZmFrZQ==")
        self.assertEqual(
            (self.root / "args").read_text().splitlines(),
            ["--encrypt --output - -r company"] * 3,
        )

    def install(self, name, key, project=False):
        directory = self.root / name
        directory.mkdir()
        executable(directory / "sample", f"printf '{name}:%s' \"${{VALUE-none}}\"")
        self.shine(
            "env",
            "proxy",
            "install",
            "sample",
            "--with",
            key + "=VALUE",
            *(["--project"] if project else []),
            cwd=self.project if project else self.root,
            env=dict(self.env, PATH=f"{directory}:{self.env['PATH']}"),
        )
        return self.state / "bin/sample"

    def test_other_runtime_proxy_on_path(self):
        self.user.write_text("[env]\nX='first'\n")
        first = self.install("A", "X")
        second = self.root / "second"
        second.mkdir()
        (second / "config.toml").write_text("[env]\nY='second'\n")
        env = dict(
            self.env,
            SHINE_CONFIG_DIR=str(second),
            PATH=f"{first.parent}:{self.root}/A:{self.env['PATH']}",
        )
        self.shine("env", "proxy", "install", "sample", "--with", "Y=VALUE", env=env)
        manifest = tomllib.loads((second / "proxy-manifest.toml").read_text())
        self.assertEqual(Path(manifest["entries"]["sample"]), first)
        self.assertEqual(self.call(second / "bin/sample", env=env), "A:first")

    def test_unrecorded_marker(self):
        path = self.state / "bin/sample"
        path.parent.mkdir()
        path.write_text("# shine-env-proxy\nuser file\n")
        self.assertFalse((self.state / "proxy-manifest.toml").exists())
        self.shine("env", "proxy", "uninstall", "sample")
        self.assertFalse(path.exists())

    def test_project_reinstall_changes_shared_target(self):
        self.user.write_text("[env]\nX='user'\n")
        self.local.write_text("[env]\nY='project'\n")
        launcher = self.install("A", "X")
        original = self.user.read_bytes()
        self.assertEqual(self.call(launcher), "A:user")
        self.install("B", "Y", project=True)
        self.assertEqual(self.user.read_bytes(), original)
        manifest = tomllib.loads((self.state / "proxy-manifest.toml").read_text())
        self.assertEqual(Path(manifest["entries"]["sample"]), self.root / "B/sample")
        self.assertEqual(self.call(launcher, cwd=self.project), "B:project")
        self.assertEqual(self.call(launcher), "B:user")

    def test_project_only_and_duplicate_rules(self):
        self.local.write_text("[env]\nY='project'\n")
        launcher = self.install("B", "Y", project=True)
        self.assertEqual(self.call(launcher), "B:none")
        self.assertEqual(self.call(launcher, cwd=self.project), "B:project")
        rule = "[[env_proxy]]\ncommand='sample'\nwith=['Y=VALUE']\n"
        disabled = rule + "enabled=false\n"
        for path, cwd in [(self.local, self.project), (self.user, self.root)]:
            project = path == self.local
            for rules, action, first_enabled in [
                (disabled + rule, "disable", False),
                (rule + disabled, "enable", True),
            ]:
                path.write_text("[env]\nY='project'\n" + rules)
                # Execution selects the last project rule or the first user rule.
                enabled = not first_enabled if project else first_enabled
                expected = "B:project" if enabled else "B:none"
                self.assertEqual(self.call(launcher, cwd=cwd), expected)
                before = path.read_bytes()
                flags = ["--project"] if project else []
                self.shine("env", "proxy", action, "sample", *flags, cwd=cwd)
                self.assertEqual(path.read_bytes(), before)
                self.assertEqual(self.call(launcher, cwd=cwd), expected)
                # Toggle in the opposite direction to distinguish first-match
                # editing from silently ignoring both edits.
                opposite = "disable" if first_enabled else "enable"
                self.shine("env", "proxy", opposite, "sample", *flags, cwd=cwd)
                edited = tomllib.loads(path.read_text())["env_proxy"]
                self.assertEqual(
                    [r.get("enabled", True) for r in edited], [not first_enabled] * 2
                )

    def test_overlay_only_credential(self):
        for name in ("personal", "company"):
            directory = self.root / name
            directory.mkdir()
            (directory / "shine.env.toml").write_text(f"X='{name}'\n")
        self.user.write_text("presets_overlay_dir='../../personal'\n")
        self.local.write_text("presets_overlay_dir='../company'\n")
        launcher = self.install("A", "X")
        self.assertEqual(self.call(launcher, cwd=self.project), "A:company")
        # Simulate dropping just the legacy field. No proxy rule was in this project.
        self.local.write_text("")
        self.assertEqual(self.call(launcher, cwd=self.project), "A:personal")

    def test_old_launcher_ignores_proposed_restrictions(self):
        self.user.write_text("[env]\nX='personal'\n")
        launcher = self.install("A", "X")
        self.local.write_text("[proxy]\ndisable=['sample']\n")
        self.assertEqual(self.call(launcher, cwd=self.project), "A:personal")
        # Synthetic 3.0 candidate fields in a 2.x file, not a migrated state.
        with self.user.open("a") as config:
            config.write("\nsource='project'\n")
        rule = tomllib.loads(self.user.read_text())["env_proxy"][0]
        self.assertEqual(rule["source"], "project")
        self.assertEqual(self.call(launcher), "A:personal")

    def test_disable_during_decrypt(self):
        self.user.write_text("[env]\nX_SECRET='eA=='\n")
        launcher = self.install("A", "X")
        executable(
            self.root / "A/sample",
            """case "${VALUE-absent}" in
    synthetic) printf injected ;;
    absent) printf passthrough ;;
    *) exit 1 ;;
esac""",
        )
        executable(
            self.tools / "gpg",
            """
shine env proxy disable sample >/dev/null
echo called >> "$TMPDIR/calls"
printf synthetic""",
        )
        self.assertEqual(self.call(launcher, private=("synthetic",)), "injected")
        rule = tomllib.loads(self.user.read_text())["env_proxy"][0]
        self.assertIs(rule["enabled"], False)
        self.assertEqual(self.call(launcher, private=("synthetic",)), "passthrough")
        self.assertEqual((self.root / "calls").read_text(), "called\n")

    def test_interrupted_reinstall(self):
        self.user.write_text("[env]\nX='old'\nY='new'\n")
        launcher = self.install("A", "X")
        paths = [launcher, self.user, self.state / "proxy-manifest.toml"]
        old = [p.read_bytes() for p in paths]
        self.install("B", "Y")
        new = [p.read_bytes() for p in paths]
        for previous, current in zip(old, new):
            self.assertNotEqual(previous, current)
        for image, name in [(old, "A"), (new, "B")]:
            entry = tomllib.loads(image[2].decode())["entries"]["sample"]
            self.assertEqual(Path(entry), self.root / name / "sample")
        # Synthesize each Unix write prefix from the two real installations.
        for n, expected in enumerate(("A:old", "B:old", "B:new", "B:new")):
            image = new[:n] + old[n:]
            for path, contents in zip(paths, image):
                path.write_bytes(contents)
            self.assertEqual(self.call(launcher), expected)
            self.assertEqual([p.read_bytes() for p in paths], image)

    def test_same_name_teardown_after_source_replacement(self):
        category = self.state / "presets/app/demo"
        category.mkdir(parents=True)
        base = "dest='~/demo'\n[[files]]\nsource='config'\n"
        (category / "shine.toml").write_text(base)
        (category / "config").write_text("managed")
        self.shine("install", "app/demo", "--yes")
        receipt = self.state / "app-manifest.toml"
        before = receipt.read_bytes()
        category.rename(self.root / "original")
        preview = ("uninstall", "app/demo", "--dry-run")
        self.assertIn("would remove managed content", self.shine(*preview))
        self.assertEqual(receipt.read_bytes(), before)
        self.assertEqual((self.state.parent / "demo/config").read_text(), "managed")
        category.mkdir()
        (category / "config").write_text("replacement")
        (category / "shine.toml").write_text(
            base + "[artifact]\nscript='stub.sh'\nteardown='stub.sh'\n"
            "[permissions]\nschema_version=1\n"
            "filesystem=[{access=['execute'],base='preset',path='stub.sh'}]\n"
        )
        marker = self.state.parent / "teardown-ran"
        executable(category / "stub.sh", 'printf called > "$HOME/teardown-ran"')
        self.shine("trust", "grant", "app/demo", "--yes")
        self.assertIn("would remove managed content", self.shine(*preview))
        self.assertFalse(marker.exists())
        self.assertEqual(receipt.read_bytes(), before)
        self.assertEqual((self.state.parent / "demo/config").read_text(), "managed")
        result = self.shine("uninstall", "app/demo", "--yes")
        self.assertIn("artifact:teardown", result)
        self.assertEqual(marker.read_text(), "called")
        self.assertFalse((self.state.parent / "demo/config").exists())

    def test_env_changes_between_approval_and_shell_lock(self):
        self.user.write_text("schema_version=2\nexternal_shell_mode='live'\n")
        env = self.state / "shine.env.toml"
        env.write_text("VALUE='before'\n")
        category = self.state / "presets/shell/demo"
        category.mkdir(parents=True)
        (category / "run.ts").write_text("// @@VALUE@@\n")
        (category / "shine.toml").write_text(
            "[permission_defaults]\nschema_version=2\nopaque_code='unrestricted'\n"
            "environment=[{ name='VALUE', sensitivity='plain' }]\n"
            "[[files]]\nsource='run.ts'\ntarget='run'\nruntime='bun'\ntransforms=['template']\n"
        )
        self.shine("trust", "grant", "shell/demo/run", "--development", "--yes")
        # Approved Shell install holds App while waiting for Shell. Observe the
        # actual lock instead of assuming a sleep is long enough for review.
        rendered = self.state / "rendered/shell/demo/run.ts"
        with (self.state / "shell-lifecycle.lock").open("ab") as shell, (
            self.state / "app-lifecycle.lock"
        ).open("ab") as app:
            fcntl.flock(shell, fcntl.LOCK_EX)
            child = subprocess.Popen(
                [BINARY, "install", "shell/demo/run", "--yes"],
                cwd=self.root,
                env=self.env,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            try:
                deadline = time.monotonic() + 10
                while True:
                    if child.poll() is not None:
                        self.fail(child.communicate())
                    try:
                        fcntl.flock(app, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    except BlockingIOError:
                        break
                    fcntl.flock(app, fcntl.LOCK_UN)
                    self.assertLess(time.monotonic(), deadline, "no App lock")
                    time.sleep(0.01)
                self.assertFalse(rendered.exists())
                env.write_text("VALUE='after'\n")
                fcntl.flock(shell, fcntl.LOCK_UN)
                output = child.communicate(timeout=15)
                self.assertEqual(child.returncode, 0, output)
            finally:
                if child.poll() is None:
                    child.kill()
                    child.communicate()
        self.assertEqual(env.read_text(), "VALUE='after'\n")
        self.assertEqual(rendered.read_text().strip(), "// before")


if __name__ == "__main__":
    if len(sys.argv) < 2:
        raise SystemExit("Pass a path to a 2.14.2 Shine binary")
    BINARY = Path(sys.argv.pop(1)).resolve(strict=True)
    unittest.main(verbosity=2)
