# 0189 — Bind explicit global Env edits to user inputs

**Status** Accepted for Shine 3.0 stage 2

## Decision

The [2.x baseline](../operations/shine-3.0-baseline.md) shows that selecting a global output
could still encrypt project plaintext for project recipients. Resolve `--global` set, delete
and encryption through the shared Env resolver without discovering a project. Include user
overlay and user Env files in the captured inputs. Keep CLI encryption options authoritative.

Bind the write plan to this scope through commit and mandatory reload. For cwd-dependent
targets, verify the original project selection, including absence. A newly discovered project
cannot change a pending implicit global edit into a project edit.

## Consequences

Project-only `--from` keys fail before encryption with `--global`. An explicit stdin value
remains available. After saving, failure to verify the selected target is an error. Checking
the two project Env layers for shadowing is advisory and cannot change the result of a
successful global edit. The retired `--force` diagnostic retains its historical lookup.

Stage 2 retained the original target locks and transitional preset selection.
See [runtime locking](0223-runtime-configuration-lock.md), [source selection](0197-source-selection-and-interrupted-rebinds.md)
and [directed encryption](0207-directed-encryption-scope.md) for the subsequent changes.
