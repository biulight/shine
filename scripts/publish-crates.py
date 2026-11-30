"""Publish the tagged Shine crates in dependency order and verify their index checksums."""

import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from time import sleep
import tomllib
from urllib.error import HTTPError
from urllib.request import urlopen


INDEX = "https://index.crates.io"
REGISTRY = "crates-io"


def index_checksum(name, version):
    # Both Shine crate names use the four-or-more-letter sparse index layout.
    url = f"{INDEX}/{name[:2]}/{name[2:4]}/{name}"
    try:
        with urlopen(url, timeout=30) as response:
            if response.status != 200:
                raise ValueError(f"Unexpected HTTP {response.status} from {url}")
            lines = response.read().splitlines()
    except HTTPError as error:
        with error:
            if error.code == 404:
                return None
            raise

    if not lines:
        raise ValueError(f"Empty index response for {name}")
    checksum = None
    for line in lines:
        entry = json.loads(line)
        if not isinstance(entry, dict) or entry.get("name") != name:
            raise ValueError(f"Invalid index entry for {name}")
        entry_version, digest = entry.get("vers"), entry.get("cksum")
        if not isinstance(entry_version, str) or not entry_version:
            raise ValueError(f"Invalid index version for {name}")
        if not isinstance(digest, str) or not re.fullmatch(r"[0-9a-f]{64}", digest):
            raise ValueError(f"Invalid index checksum for {name} {entry_version}")
        if entry_version == version:
            if checksum is not None:
                raise ValueError(f"Duplicate index entry for {name} {version}")
            checksum = digest
    return checksum


def publish(name, version):
    package = f"{name}@{version}"
    options = [
        "--locked",
        "--registry",
        REGISTRY,
        "--target-dir",
        "target",
        "-p",
        package,
    ]
    subprocess.run(["cargo", "package", "--no-verify", *options], check=True)
    archive = Path("target/package") / f"{name}-{version}.crate"
    candidate = hashlib.sha256(archive.read_bytes()).hexdigest()
    remote = index_checksum(name, version)
    if remote is not None:
        print(
            f"Found {package} in the index. Checking the existing upload.", flush=True
        )
    else:
        # A failed response can follow an accepted upload. Reconcile against the
        # index even on failure, and submit at most one upload per invocation.
        result = subprocess.run(["cargo", "publish", *options])
        for attempt in range(13):
            if attempt:
                sleep(10)
            remote = index_checksum(name, version)
            if remote is not None:
                break
        else:
            raise ValueError(
                f"{package} is still absent from the index after cargo publish "
                f"(exit {result.returncode}). Check the upload log and retry the same tag."
            )

    if remote != candidate:
        raise ValueError(
            f"{package} SHA-256 conflict: candidate {candidate}, index {remote}"
        )
    print(f"Verified {package} SHA-256 {candidate}", flush=True)


def main():
    with Path("Cargo.toml").open("rb") as manifest:
        version = tomllib.load(manifest)["workspace"]["package"]["version"]
    if os.environ["RELEASE_TAG"] != f"v{version}":
        raise ValueError(f"Release tag must match workspace version v{version}")
    for name in ("shine-core", "shine-cli"):
        publish(name, version)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
