# 0207 — Bind plaintext lookup to the destination of directed encryption

**Status** Accepted for Shine 3.0 stage 5

## Decision

The merged environment lets a project use personal defaults. Encrypting such a default for
project recipients would disclose a user value without an explicit transfer.

Use the [planned write layer](0109-env-baseline-and-directed-writes.md) to scope `--from KEY`.
Project targets accept the winning value from project config or its Env file, including when
cwd selects the project. User targets keep the [user view](0189-global-env-write-inputs.md),
including builtin defaults and the overlay. Check value provenance even for equal strings.
Reject a missing or out-of-scope key before any backend probe. Explicit recipients and backend
flags change encryption policy only. Project policy may still inherit user defaults.

## Consequences

Use stdin with an explicit destination for intentional transfers. With neither `--from` nor
`--set`, print ciphertext using user defaults. Keep the existing preflight and commit checks
on captured inputs. Ordinary Env reads, secret injection and Workspace sealing are unchanged.
