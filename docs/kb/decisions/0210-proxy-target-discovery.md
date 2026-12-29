# 0210 — Preserve executable names while excluding proxy chains

**Status** Accepted for Shine 3.0 stage 6A.1 (F01)

## Decision

Keep the absolute PATH spelling for launch. Resolving `cargo` to `rustup` changes
the selected tool. Inspect both the original and resolved parent directories against
the installation bin, compare the opened executable with Shine and read a bounded
prefix for the generated Unix, CMD and PowerShell headers and invocation. This also
recognizes historical wrappers without a runtime argument. No other installation's
configuration or manifest is needed.

On Unix use the same execute-access check for targets and decryption tools.
Skip inaccessible PATH candidates and repeat the check on the recorded target
before preparing values and again before launch. Never switch to a different
PATH candidate during execution.

On Windows, Rust can append `.exe` even to an absolute path containing another
extension. Check that entry first in each PATH directory. If inspection excludes
an existing `.exe`, continue with the next directory. Trying the plain file in
the same directory could launch the excluded executable. If inspection returns
an error, such as failing to open an executable for reading, stop discovery.
A new sibling shadowing a recorded path requires explicit reinstallation,
including when it appears during the configuration reload.

During pass-through, retain the [installation and directory observations](0206-runtime-directory-and-held-locks.md)
across filesystem waits. Repeat target inspection before spawn. A program may update
in place. A changed destination or replacement directory during the call stops launch.

## Limits

This detects known launcher forms. It cannot identify arbitrary forwarding programs
or exclude changes after the last check. Detection confers no ownership or credential
authority. [Bound injection](0219-bound-proxy-activation.md) also
requires the same executable identity across preparation.
