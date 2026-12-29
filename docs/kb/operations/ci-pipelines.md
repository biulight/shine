# CI Pipelines

All workflows live in `.github/workflows/`.

| Workflow | Trigger | What it does |
|---|---|---|
| `test.yml` | `workflow_call` only (reused by the others) | Ubuntu runs Bun checks, fmt, `cargo check --all`, workspace doctests, clippy `-D warnings`, and `cargo audit`. A blocking Ubuntu x86_64 / macOS arm64 / Windows x86_64 matrix runs `cargo nextest run --workspace --all-features` natively. |
| `msrv.yml` | reusable by releases; push/PR to `release` or `main`, manual | `cargo check --locked --workspace` with Rust 1.90; release asset building and crate publishing wait for it |
| `ci.yml` | push to `release`; PRs to `release`/`main` | calls `test.yml` |
| `release.yml` | push of a `v*` tag | test + MSRV → six checked and uploaded platform tarballs → crates.io publication → GitHub Release → six-target cargo-binstall verification → stable `release` → `main` sync PR. RC notes are tag-to-tag increments, while stable notes cover the previous stable release through the new stable tag. |
| `preview.yml` | daily cron (00:00 UTC) + manual dispatch on `release` | test and build when the scheduled preview is incomplete or publication was requested manually. Before moving the tag, compare the run's commit with the remote `release` head. A superseded run leaves the published preview in place. |
| `package-assets.yml` | reusable by release and preview, or manual RC rehearsal | packages six targets with read-only repository permissions. A direct run ends with Actions artifacts. |
| `docs.yml` | documentation changes pushed to `release`, matching PRs, or manual dispatch | Checks types, version retention, resources, locale parity and the build. Only matching pushes to `release` and manual runs on `release` with `deploy` enabled deploy to Pages and, if enabled, the documentation server. |
| `setup-labels.yml` | (repo maintenance) | syncs GitHub issue labels |

Notes:

- The Ubuntu quality job runs the library and integration tests from an unpacked Core crate and exercises Cargo uploads and retries against a local registry. For a
  failed tagged publication, follow the [crate recovery steps](release-runbook.md#recovering-a-partial-crate-publication).
- `test.yml` runs offline release-installer tests on Linux, macOS, and Windows. These execute
  the real scripts with local archives and mocked downloads, including preview selection and
  failure preservation. Unix runners also check the existing shell PATH hints.
- Linux release builds run in `ubuntu:22.04` containers, independently of `ubuntu-latest`.
  The Linux job explicitly trusts only `GITHUB_WORKSPACE` in its own global Git config after
  checkout; checkout's temporary safe-directory config does not cover later steps.
  Both GNU targets use Ubuntu 22.04 headers/libraries and a baseline-specific Rust cache key.
  Before upload, the extracted archive must pass `scripts/check-linux-glibc.py` (all glibc
  version requirements at most 2.35, including weak references) and version/help/schema smoke
  checks. x86_64 runs natively; aarch64 runs under QEMU with the Ubuntu 22.04 cross sysroot.
  This gates both stable and preview publication; it is not full native ARM lifecycle coverage.
  `test.yml` also runs the ABI checker's offline regression tests.
- Packaging checks the event, ref, full checkout SHA, both Cargo versions and the CLI's Core
  requirement. A [manual RC rehearsal](release-runbook.md#rehearse-an-rc) requires the exact
  branch commit and numbered RC. Only Preview adds `-preview` or the RC suffix `.preview`.
  Each archive must contain only the target executable, without macOS metadata sidecars.
  Every release build explicitly receives the checked-out commit SHA and commit date. Before
  upload, both Linux targets and the native macOS/Windows targets must print a complete
  `shine <version> (<short SHA> <commit date>)` matching the exact expected version and those inputs. The version checker has
  offline regressions for missing, partial and incorrect provenance. Non-native macOS/Windows
  targets receive the same build metadata but are not executed by this gate.
- Both stable and preview releases include `install.sh` and `install.ps1` alongside platform
  tarballs. The preview workflow generates both installer assets with preview as the default,
  allowing `curl … | sh` and `irm … | iex` without setting `SHINE_VERSION`. Explicit
  `SHINE_VERSION` values still override the default. Source and stable installer assets default
  to latest stable. Preview asset URLs use
  `preview/shine-preview-<target>.tar.gz`.
  The preview installer commands become available after the first publication containing them.

- `docs.yml` push/PR path filters cover `docs/manual/**`, `website/**`, and the workflow itself.
  KB-only changes do not trigger the public documentation build or deployment; manual dispatch
  remains available independently of these path filters.
- `verify-binstall` uses cargo-binstall 1.12.7 and the exact tagged version from crates.io, with
  `--strategies crate-meta-data` so third-party binaries and source compilation cannot hide a broken
  official download. All six targets download/extract in dry-run mode; Linux x86_64, macOS arm64,
  and Windows x86_64 also install under the runner's temporary directory and check `shine --version`.
  The other targets are download checks only. The job runs after publication, so a failure does not
  roll back published crates or assets; it fails the workflow and blocks the stable sync PR.
- The `open-main-pr` job is `continue-on-error`; if repo settings forbid Actions from creating
  PRs, it logs a warning with a manual compare URL instead of failing the release.
- Stable release-note range selection ignores prerelease tags as section boundaries, consolidates
  their commits into the stable section, and fails when no earlier stable `v*` tag exists.
  `chore(release)` preparation commits are excluded from generated notes.
- Preview publication marks the rolling release as a prerelease with `--latest=false`.
  The schedule runs on the default branch and the workflow requires `refs/heads/release`.
  A manual Preview run on that branch requests publication even with complete assets.
- Each Rust matrix job installs the pinned Rust and Bun versions and invokes nextest through
  `mise exec` so subprocesses launched from temporary directories inherit concrete runtime paths.

## Reading coverage reports

Open the Actions run summary for Linux line coverage. It reports `shine-cli`, `shine-core`
and TypeScript presets separately. Coverage percentages are informational.

- Download `coverage-rust-linux` and open `html/index.html` to inspect missed lines, or use
  `lcov.info` in an LCOV viewer. The Linux workspace nextest run collects hits from unit tests,
  integration tests and instrumented CLI subprocesses. The denominator uses lines mapped by
  the non-test `shine` executable under `cli/src` and `core/src`, excluding the exported
  `cli/src/test_support.rs` helper. This filters inline test modules even in mixed source files.
  Doctests and native macOS/Windows runs have separate test results.
- Download `coverage-presets-linux` for Bun's LCOV. The percentage weights the reported
  executable lines across tracked preset scripts. Compare it with the file count and missing
  script list in the summary. Scripts exercised only in a child process can be absent from
  the Bun test runner's trace.

## Documentation server deployment

`docs.yml` always keeps GitHub Pages deployment enabled. A second deployment uploads the same
`website/build` artifact to a server over SSH and rsync when the repository variable
`SERVER_DEPLOY_ENABLED` is exactly `true`. Configure the `docs-server` GitHub environment with:

| Kind | Name | Purpose |
|---|---|---|
| Variable | `SERVER_HOST` | SSH hostname or IP address |
| Variable | `SERVER_USER` | SSH login user |
| Variable | `SERVER_PORT` | SSH port; defaults to `22` |
| Variable | `SERVER_PATH` | Absolute destination directory; `/` is rejected |
| Variable | `SERVER_URL` | Optional deployment URL shown by GitHub |
| Secret | `SERVER_SSH_KEY` | Private SSH key used only for this deployment |
| Secret | `SERVER_KNOWN_HOSTS` | Pre-verified `known_hosts` line for the server |

Set the repository-level `SERVER_DEPLOY_ENABLED=true` only after the environment configuration is
complete. The deploy uses `rsync --delete-delay`, so files removed from the documentation build are
also removed from `SERVER_PATH`; the SSH account should be restricted to that destination.
