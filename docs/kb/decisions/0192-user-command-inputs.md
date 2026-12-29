# 0192 — Select user inputs at command boundaries

**Status** Accepted for Shine 3.0 stage 2. [ADR 0196](0196-implicit-code-and-managed-overlay-trust.md) supersedes the temporary rebind restriction.

[ADR 0197](0197-source-selection-and-interrupted-rebinds.md) updates base source precedence for 3.0.

[ADR 0198](0198-project-execution-fields.md) limits project fields and supersedes project overrides in 3.0.

For Shell execution, [ADR 0204](0204-shell-runtime-binding.md) binds the installation
and [ADR 0205](0205-shared-live-rendering.md) separates shared rendering from project lookup.

## Decision

Choose the view before discovering projects. Management, catalogs, Trust review, lifecycle
plans and shared rendering use the user runtime. Load only settings for source edits and
synchronization, identity management, Broker policy and recovery. Reload user Env after
`--pull`. Use the same view for the [convergence check](0153-read-only-converged-upgrade.md),
review, lock-time verification and self removal. Read-only inspections can honor a fresh
cached patch gate but never start advisory workers or refresh the cache.

The [invocation override](0188-runtime-paths-and-implicit-pulls.md) `SHINE_PRESETS` takes
precedence even with explicit state. This preserves a nested task's selected source when
changing cwd. Keep explicit state's fallback at `R/presets` ahead of saved `presets_dir`
until the ownership migration. Implicit home uses the saved user directory or Embedded.
Completion and Preset migration share the user source reader. Link and unlink edit only
user settings, including in a project. A pre-existing managed checkout must not be rebound
by a link to another URL or branch. An unlinked mirror stays reserved.

Use the loaded schema for warnings. Registry-only routes need no settings read.
Workspace previews and plain dotenv exports omit project loading unless explicit Env
mappings require it. [ADR 0208](0208-workspace-encryption-owner.md) selects the project
for local Workspace cryptography from the chosen definition or standalone source.

Execution Env still discovers projects, including historical overlay and identity inputs.
[Proxy restrictions](0191-legacy-proxy-restrictions.md) remain mandatory. Transformed Live Bun
renders with user values, then loads execution values only for declared mappings after
releasing the operation lock. SSH forwarding loads execution values for explicit mappings.
Direct Broker mappings freeze the explicitly named execution ciphertext. Policy and
identity come from user settings even in the same invocation. Explicit
manual overlay edits follow the [user write checks](0189-global-env-write-inputs.md).

## Consequences

A legacy App receipt binds a logical resource, never the original artifact script. A trusted
replacement is insufficient. Core preserves teardown in uninstall plans and skips the
script in execution, including self removal. Keep independent receipt cleanup and warn
about external state. Explicit artifact removal retains its own review and trust gates.

The default directory equivalence, historical cache ownership, full mirror protection and
replacement of project crypto settings remain separate migrations. Do not infer user
consent to change identity or to expose an inherited credential from this routing change.
