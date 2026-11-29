"""Summarize Bun LCOV and restrict Rust hits to lines mapped by the Shine executable."""

import argparse
import platform
import subprocess
from pathlib import Path


def read_lines(path):
    files = {}
    with path.open() as report:
        for entry in report:
            if entry.startswith("SF:"):
                source = Path(entry[3:].strip()).resolve()
                lines = files.setdefault(source, {})
            elif entry.startswith("DA:"):
                number, hits, *_ = entry[3:].split(",")
                line = int(number)
                lines[line] = lines.get(line, 0) + int(hits)
    return files


def print_row(name, covered, total):
    percent = f"{covered / total:.2%}" if total else "n/a"
    print(f"| {name} | {covered:,} / {total:,} | {percent} |")


def rust_report(directory):
    root = Path.cwd()
    baseline = read_lines(directory / "baseline.info")
    tests = read_lines(directory / "tests.info")
    if not any(tests.get(root / "cli/src/main.rs", {}).values()):
        raise ValueError("Missing coverage from the Shine CLI subprocess")

    with (directory / "lcov.info").open("w") as output:
        for crate in ("cli", "core"):
            total = covered = 0
            for path, lines in sorted(baseline.items()):
                if not path.is_relative_to(root / crate / "src"):
                    continue
                source = path.relative_to(root).as_posix()
                # The CLI library exports this test helper even in normal builds.
                if source == "cli/src/test_support.rs":
                    continue
                print(f"SF:{source}", file=output)
                hits = tests.get(path, {})
                hit_count = 0
                for number in sorted(lines):
                    count = hits.get(number, 0)
                    print(f"DA:{number},{count}", file=output)
                    hit_count += count > 0
                print(f"LF:{len(lines)}\nLH:{hit_count}\nend_of_record", file=output)
                covered += hit_count
                total += len(lines)
            if not total:
                raise ValueError(f"No production coverage mapping for {crate}")
            print_row(f"shine-{crate}", covered, total)


def preset_report(directory):
    files = read_lines(directory / "lcov.info")
    tracked = subprocess.check_output(["git", "ls-files", "-z", "--", "presets/*.ts"])
    sources = {
        Path(name.decode())
        for name in tracked.split(b"\0")
        if name and not name.endswith((b".test.ts", b".spec.ts", b".d.ts"))
    }
    measured = {path for path in sources if path.resolve() in files}
    counts = [count for path in measured for count in files[path.resolve()].values()]
    print_row(
        "TS presets (reported files)", sum(count > 0 for count in counts), len(counts)
    )
    print(f"\nBun reported {len(measured)} of {len(sources)} tracked preset scripts.")
    missing = sources - measured
    if missing:
        print("\nScripts without line data (outside the percentage):\n")
        for path in sorted(missing):
            print(f"- `{path.as_posix()}`")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kind", choices=["rust", "presets"])
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    print(f"## {platform.system()} {args.kind} line coverage\n")
    print("| Scope | Covered / executable lines | Coverage |")
    print("| --- | ---: | ---: |")
    if args.kind == "rust":
        rust_report(args.directory)
    else:
        preset_report(args.directory)
