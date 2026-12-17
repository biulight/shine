# 0206 — Keep the reviewed installation and its lifecycle locks together

**Status** Accepted for Shine 3.0 stage 4.6 (F11, F12 Shell, F20)

## Context

An installation alias can point to a second directory with identical configuration,
grants and receipts. Moving a second directory to the original path even preserves
the canonical name. The process can still hold locks in the first directory while
another process owns every lock in the second.

## Decision

Bind the resolved runtime path to the [reviewed inputs](0201-lifecycle-inputs-after-lock-waits.md).
Share one open directory handle across the CLI review, preparation and execution of
all selected domains. If the directory is absent, remember its resolved path and
bind the first observed directory without creating it during planning. Resolve
aliases before parent components. Recreating an alias to the same directory is safe.

Keep weak references to the native operation lock handles held by this Core runtime.
After subsequent waits and before guarded mutations, compare each live handle to
the current entry, including its link count. A replaced lock stays invalid for the
lifetime of its guard. A fresh operation can acquire a new guard. Keep the existing
[App](0105-app-lifecycle-and-persistent-operation-locks.md) and
[Shell and Sys](0106-shell-and-sys-lifecycle-serialization.md) lock order and timeouts.
Final self-uninstall tracks the domain and registry locks together with the account
lock. Recheck the installation and those locks after the last wait and before
removing the reviewed resources. In-memory keyed locks have no native entries to compare.

Commit, rollback and cleanup do not repeat approval checks. They still require
the held locks to protect the current installation. If an entry changes, preserve
recovery evidence and use fresh review in the correct installation.

[Live rendering](0205-shared-live-rendering.md) releases both locks before resolving
project values. Carry the directory observation through decryption and check it
again before starting Bun. A peer can still refresh the shared file in that directory.

[Ordinary Bun launchers](0204-shell-runtime-binding.md) with declared inputs take
the same directory observation before resolving values and verify it before spawn.
This covers Snapshot with or without transforms and Live without transforms. Use the
[existing argument check](0200-automatic-injection-during-migration.md) for both
generated and identical manual calls. Other explicit commands, Broker requests
and direct Bun launches without declarations keep their existing behavior.

Both routes also observe the script independently. A [historical path](0203-shell-launcher-compatibility.md)
can retain directory aliases and parent components even when the launcher passes a
resolved installation root. A Live source may live outside that root. Compare the
script's resolved path and the identity of its containing directory after decryption.
An unresolved argument must remain unresolved. Keep the original argument for Bun.
Atomic replacement within that directory is allowed. This check confers no authority
to write or remove resources.

## Limits

Each identity check opens the current directory or lock entries and reads metadata.
It does not walk presets or take another lock. These checks cannot exclude a change
after the last observation. No new lock file, persisted identity or configuration
lock migration is involved.
