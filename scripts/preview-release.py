"""Reconcile the moving preview with a complete, published set of release assets."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tomllib


def asset_names():
    with Path("Cargo.toml").open("rb") as source:
        overrides = tomllib.load(source)["package"]["metadata"]["binstall"]["overrides"]
    archives = {
        target["pkg-url"].rsplit("/", 1)[1].replace("v{ version }", "preview")
        for target in overrides.values()
    }
    return archives | {"install.sh", "install.ps1"}


def previews():
    # Listing also finds an interrupted draft. API errors must stop publication.
    output = subprocess.check_output(
        [
            "gh",
            "api",
            "--paginate",
            "repos/{owner}/{repo}/releases?per_page=100",
            "--jq",
            '.[] | select(.tag_name == "preview") | @json',
        ],
        text=True,
    )
    return [json.loads(line) for line in output.splitlines()]


def complete(release, sha, expected):
    available = {
        asset["name"]
        for asset in release["assets"]
        if asset["state"] == "uploaded" and asset["size"] > 0
    }
    return (
        not release["draft"]
        and release["prerelease"]
        and f"- Commit: `{sha}`" in (release["body"] or "").splitlines()
        and expected <= available
    )


def local_assets(directory, expected):
    files = {}
    for path in directory.glob("*/*"):
        if path.name in expected:
            if path.name in files or not path.is_file() or not path.stat().st_size:
                raise ValueError(f"Duplicate or empty preview asset: {path}")
            files[path.name] = path
    if missing := expected - files.keys():
        raise ValueError(f"Missing preview assets: {sorted(missing)}")
    return [files[name] for name in sorted(files)]


def main(action):
    sha = os.environ["GITHUB_SHA"]
    expected = asset_names()
    if action == "check":
        tag = subprocess.run(
            ["git", "rev-parse", "--verify", "--quiet", "refs/tags/preview^{}"],
            capture_output=True,
            text=True,
        )
        ready = tag.stdout.strip() == sha and any(
            complete(release, sha, expected) for release in previews()
        )
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            print(f"needs_publish={str(not ready).lower()}", file=output)
        return
    if action != "publish":
        raise ValueError(f"Unknown preview action: {action}")
    files = local_assets(Path("dist"), expected)
    releases = previews()
    head = subprocess.check_output(
        ["git", "ls-remote", "--exit-code", "origin", "refs/heads/release"], text=True
    ).split()
    if head != [sha, "refs/heads/release"]:
        print(f"Skipping superseded preview build {sha}.")
        return
    subprocess.run(
        [
            "git",
            "-c",
            "user.name=github-actions[bot]",
            "-c",
            "user.email=41898282+github-actions[bot]@users.noreply.github.com",
            "tag",
            "-fa",
            "preview",
            sha,
            "-m",
            f"Preview {sha}",
        ],
        check=True,
    )
    subprocess.run(
        ["git", "push", "--force", "origin", "refs/tags/preview"], check=True
    )
    for release in releases:
        subprocess.run(
            [
                "gh",
                "api",
                "--method",
                "DELETE",
                f"repos/{{owner}}/{{repo}}/releases/{release['id']}",
            ],
            check=True,
        )
    subprocess.run(
        [
            "gh",
            "release",
            "create",
            "preview",
            "--verify-tag",
            "--draft",
            "--prerelease",
            "--title",
            "Preview",
            "--notes-file",
            "PREVIEW_BODY.md",
            *files,
        ],
        check=True,
    )
    subprocess.run(
        ["gh", "release", "edit", "preview", "--draft=false", "--latest=false"],
        check=True,
    )


if __name__ == "__main__":
    main(sys.argv[1])
