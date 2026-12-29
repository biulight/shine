"""Bind package names and executable versions to one release, preview or RC rehearsal."""

import datetime
import json
import os
import re
import sys


def package_plan(metadata, env):
    packages = {p["name"]: p for p in metadata["packages"]}
    cli = packages["shine-cli"]
    version = cli["version"]
    core = [d["req"] for d in cli["dependencies"] if d["name"] == "shine-core"]
    if packages["shine-core"]["version"] != version or core != ["^" + version]:
        raise ValueError("CLI, Core and the CLI dependency must agree")
    stable = r"[0-9]+\.[0-9]+\.[0-9]+"
    rc = stable + r"-rc\.[1-9][0-9]*"
    if not (re.fullmatch(stable, version) or re.fullmatch(rc, version)):
        raise ValueError("expected a stable or numbered RC workspace version")
    channel = env["PACKAGE_CHANNEL"]
    ref = env["GITHUB_REF"]
    event = env["GITHUB_EVENT_NAME"]
    sha = env["SHINE_GIT_SHA"]
    if not re.fullmatch(r"[0-9a-f]{40}", sha) or sha != env["GITHUB_SHA"]:
        raise ValueError("checkout does not match the workflow commit")
    if channel == "preview":
        if ref != "refs/heads/release" or event not in (
            "workflow_dispatch",
            "schedule",
        ):
            raise ValueError("preview requires a dispatch or schedule on release")
        suffix = ".preview" if "-" in version else "-preview"
        return "preview", version + suffix
    if channel == "release":
        if event != "push" or ref != "refs/tags/v" + version:
            raise ValueError("expected a tag push matching the workspace version")
    elif channel == "rehearsal":
        if (
            event != "workflow_dispatch"
            or not ref.startswith("refs/heads/")
            or env["CANDIDATE_SHA"] != sha
            or env["RC_VERSION"] != version
            or not re.fullmatch(rc, version)
        ):
            raise ValueError(
                "RC rehearsal requires the exact branch SHA and RC version"
            )
    else:
        raise ValueError("unknown package channel")
    return "v" + version, version


def check_version(output, sha, date, expected):
    if not re.fullmatch(r"[0-9a-f]{40}", sha):
        raise ValueError("expected the full Git commit SHA")
    if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", date):
        raise ValueError("expected an ISO commit date")
    datetime.date.fromisoformat(date)
    provenance = f"({sha[:9]} {date})"
    semver = r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?"
    if not re.fullmatch(semver, expected):
        raise ValueError("invalid expected version")
    if output.strip() != f"shine {expected} {provenance}":
        raise ValueError(f"expected shine {expected} {provenance}")


def main():
    if sys.argv[1:] == ["--plan"]:
        archive, version = package_plan(json.load(sys.stdin.buffer), os.environ)
        print(f"ARCHIVE_VERSION={archive}")
        print(f"EXPECTED_VERSION={version}")
        return
    if len(sys.argv) != 4:
        sys.exit(
            "usage: shine --version | check-release-version.py FULL_SHA COMMIT_DATE VERSION"
        )
    output = sys.stdin.read()
    try:
        check_version(output, *sys.argv[1:])
    except ValueError as error:
        sys.exit(f"release version check failed: {error}")
    print(output.strip())


if __name__ == "__main__":
    main()
