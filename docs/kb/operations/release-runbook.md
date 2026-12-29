# Release Runbook

How to prepare an RC or stable release. Prerequisite reading:
[ADR 0001](../decisions/0001-release-branch-model.md) (branch model),
[ADR 0002](../decisions/0002-hand-written-changelog.md) (changelog policy),
[`conventions.md`](../conventions.md) § Versioning.

## Select the stable baseline

Before creating a tag on `release`, use the latest stable `vX.Y.Z` for the version
decision and the hand-written changelog. Recheck it before each RC and the stable release.

```bash
baseline=$(git tag --list 'v[0-9]*' --sort=-version:refname |
  grep -E '^v[0-9]+[.][0-9]+[.][0-9]+$' | sed -n '1p')
git log "${baseline:?No stable version tag found}..HEAD" --oneline
```

For example, with `v2.14.2` and `v3.0.0-rc.1` present, review changes since
`v2.14.2`. If no stable tag is available, check the local tag history before continuing.

## Rehearse an RC

Before integrating into `release`, verify GitHub's current default branch and the
[workflow triggers](ci-pipelines.md). When `release` is the default, the 00:00 UTC Preview
can publish its new head. Matching pushes can deploy the website immediately. Obtain
approval covering those effects or stop before integration. Inspect `docs.yml` on the
selected ref before any manual check. Older versions without a `deploy` input can
deploy immediately on dispatch. Use local validation in that case. With the new
workflow, leave `deploy` off. Never use a Preview run or a `v*` tag for a rehearsal.

Confirm the default branch already exposes the manual entry in
[`package-assets.yml`](../../../.github/workflows/package-assets.yml). If missing, plan a
separately approved workflow rollout before requesting a hosted rehearsal. Check the
workflow on the selected branch too. With approval, select the candidate branch and
enter its full 40-character `candidate_sha` and exact `rc_version` (e.g. `3.0.0-rc.1`).
Record the run, commit, six archive names and digests, version probes and cross-target
limitations. Only Actions artifacts are uploaded. Check CI and MSRV separately. A
synthetic registry retry cannot establish that the candidate CLI resolves its Core RC.
Repeat affected checks and bind the evidence to the final commit after any integration.

## Steps

1. **Review the [stable baseline](#select-the-stable-baseline).** Check the actual changes
   against that version, including incompatible behavior and required migration steps.
2. **Decide the bump.** Incompatible public CLI, configuration, automation, or library contracts
   → major; backward-compatible user-facing features → minor; only backward-compatible fixes →
   patch. Ignore `fix(lint|clippy|fmt|typo|build|ci|internal)` commits.
3. **Bump versions.** For stable releases and RCs, set both `workspace.package.version`
   and `workspace.dependencies.shine-core.version` in the root `Cargo.toml` to the same
   version, including the `-rc.N` suffix when applicable. Both crates inherit the package
   version, but the CLI's dependency requirement is separate. Run `cargo check` to
   refresh `Cargo.lock` and verify both crate versions there.
4. **Write CHANGELOG.md by hand.** Maintain the English summary under `Unreleased` until
   preparing the dated `## [x.y.z] — YYYY-MM-DD` entry. Lead with breaking changes and a
   migration link when applicable, then group entries under Features / Bug Fixes / Internal / Docs.
   Exclude regressions introduced and fixed within this development cycle. The workflow
   uses git-cliff only for the GitHub Release body.
5. **Verify public documentation** when the release changes user-visible behavior: update both the
   English default manual and Simplified Chinese locale. Publish only the latest stable
   documentation within each major, plus `Next` ([ADR 0089](../decisions/0089-documentation-version-retention.md)).
   For a new major release, add its major.minor snapshot in both locales and retain the latest
   snapshot of each older major; move the previous stable version to its major.minor URL.
   For a new minor release, replace the previous same-major snapshot in `website/versions.json`
   and the Docusaurus version configuration; remove its English and Chinese snapshot directories,
   versioned sidebar, and Chinese version metadata. Patch releases refresh the existing
   major.minor snapshot instead of adding a patch-version entry. Keep the latest stable version
   first and at the root URL, older majors at their version paths, and `Next` at `/next`.
   Remove references to retired routes; they return 404 without redirects. Run
   `pnpm check:versions`, `pnpm check:locales`, `pnpm typecheck`, and `pnpm build` from `website/`.
6. **Commit** as `chore(release): prepare vX.Y.Z` (pre-commit gates must pass).
7. **Get explicit user approval before pushing anything** (Git Push Policy). Assess automatic
   publications before the branch push. For an RC, [rehearse the final commit](#rehearse-an-rc).
   Confirm separate publication approval for the exact SHA and version before creating and
   pushing the version tag.
8. **Follow the tagged workflow.** After tests and MSRV pass, all six platform jobs must build,
   pass their archive checks, and upload their tarballs before crate publication starts.
   The workflow verifies `shine-core` on crates.io before publishing `shine-cli`. Once both
   checksums match, it creates the GitHub Release, verifies cargo-binstall, and opens the
   stable `release` → `main` sync PR.
   Stable notes cover the previous stable tag through the
   new stable tag as one consolidated release section, excluding intervening RC boundaries and
   `chore(release)` commits.

For a release candidate, use `X.Y.Z-rc.N` and tag `vX.Y.Z-rc.N`. The workflow publishes crates and
assets as a GitHub prerelease, leaves the latest stable release unchanged, and skips the
`release` → `main` sync PR. RC notes remain incremental from the immediately preceding versioned
tag. The moving `preview` release remains a separate daily channel.

## Recovering a partial crate publication

If core was published and CLI failed, rerun the failed jobs for the same tag. The job packages
each crate from the tagged checkout with the pinned Cargo version and compares the candidate
`.crate` SHA-256 with the checksum in the crates.io index. A match lets it skip that upload and
continue. After an upload attempt it polls the index, including when Cargo reports an error.

- **Index lookup failed or timed out.** Check the Cargo and index errors in the job log. Once the
  registry is reachable and the index has caught up, rerun the failed jobs on the same tag.
- **SHA-256 conflict.** Stop and compare the tagged source, lockfile, and packaging toolchain
  with the original publication. Crate versions are immutable. If the intended package contents
  have changed, prepare a new version and tag through the normal release steps.

If both crates are visible, check the GitHub release and assets before retrying the
failed step. A binstall failure after publication leaves both crates and assets public.
Preserve the tag and diagnose the failing target. Verify the previous latest stable
still resolves after an RC. Never move a published tag to repair a different build.

## Post-release checks

- GitHub Release exists with tarballs for all platforms plus `install.sh`/`install.ps1`.
- All six `verify-binstall` matrix entries pass using the published crate metadata, with native
  version checks on Linux x86_64, macOS arm64, and Windows x86_64. These checks run for stable and RC
  tags and allow only the `crate-meta-data` strategy. A failure leaves publication intact but blocks
  the stable sync PR; inspect the download/version failure before rerunning verification.
- **RC** — Verify the release is marked prerelease, the latest stable tag is unchanged
  and the sync job was skipped. From the previous latest stable installation in an
  isolated environment, confirm `shine update --refresh-release` does not offer the RC.
  Verify that the lookup succeeded. An unavailable release service is inconclusive.
- **Stable** — Check that `shine update --refresh-release` on the previous stable
  installation detects the new stable version. Confirm the `release` → `main` sync PR
  was opened. If Actions cannot create it, use the compare URL from the workflow log
  with explicit approval.

## Sync PR approval and merge checks

Bot-created sync PR checks can stop at `action_required` without starting jobs. Inspect that state
before treating it as a test failure. With explicit user authorization, approve the affected runs
through GitHub or `POST /repos/biulight/shine/actions/runs/{run_id}/approve`, then wait for the
required checks on the PR head. Approval recovery is distinct from rerunning failed tests.

Before an authorized merge, re-read the PR head and required checks; use an expected-head SHA guard
to avoid merging a changed head. For every `release` → `main` sync PR, select **Create a merge commit**
on GitHub. This preserves the original commit SHAs on `main` so previously shipped commits stay
outside future release-note ranges.

After merging, compare the resulting `main` tree with the release tag's tree. Merge and tag
commit SHAs can differ while their file contents are identical. Later
KB-only commits are outside the tagged release and do not establish new release validation.
A post-merge MSRV check establishes compilation at that commit, not another native test run.

## Checking cargo-binstall metadata before release

The root crate publishes `[package.metadata.binstall]` with exact target overrides for the existing
archive names. Keep them aligned with `package-assets.yml`; do not map musl to GNU archives.
See [ADR 0122](../decisions/0122-cargo-binstall-release-verification.md).

While the manifest still names a version whose assets already exist, test local metadata without
installing a binary (use a fresh temporary root):

```bash
binstall_check_root=$(mktemp -d)
mise exec -- cargo binstall shine-cli --manifest-path "$PWD/Cargo.toml" \
  --target aarch64-apple-darwin --strategies crate-meta-data \
  --root "$binstall_check_root" --dry-run --no-confirm
```

Repeat with each of the six packaged target triples. A native smoke check can omit `--dry-run` and
run the binary from the temporary root with an isolated `SHINE_CONFIG_DIR`. This checks the local
manifest against existing assets, not new unreleased code or the metadata already on crates.io.
After a version bump, the new URLs cannot be checked live until those assets are published.
Published crate metadata is immutable; adding it in Git alone does not retrofit an older release.
Use an absolute manifest path: cargo-binstall 1.12.7 cannot resolve workspace inheritance from the
relative `Cargo.toml` path.
