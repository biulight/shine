# 0209 — Bind local environment caches to their encryption policy

**Status** Accepted for Shine 3.0 stage 5

## Decision

An ordinary cache hit requires the [selected Workspace's](0208-workspace-encryption-owner.md)
effective backend and ordered recipients. Hash the JSON tuple of `shine-env-cache-policy-v1`,
the existing v2 input hash, backend name and recipient array. Check the result in the
outer record and inside the encrypted payload. A missing recipient list disables reuse
and publication. Old ordinary records miss without changing source hashing, filenames
or the [hybrid-local context](0085-local-hybrid-preferences-and-cache.md).

Read the cache before compiling sources. An outer read or parse error may fall back
to compilation. Preserve identity review for a matching ordinary record that requests
age, even if the tag disagrees with policy. Never decrypt a mismatched tag. Once cache
decryption begins, failure, cancellation or invalid plaintext stops the command.
Retrying from sources could request a second authorization. Keep identity selection
errors distinct. For a failed cache decryption or payload check, escape control characters
in the path and captured diagnostic. Report the resolved path used for the read so
that a directory alias retargeted during decryption cannot direct recovery to another
cache. Never move or delete the file automatically on failure.

## Publication

Keep the original destination and its bytes or absence. Before encryption and again
after private staging, recheck discovery, loaded settings, Workspace and source bytes,
source presence, applicable personal preference and destination. Use exclusive
publication for an absent target. Both cache types warn on update failure and keep
the successfully compiled values. Reject empty GPG output before encoding it.

This is a snapshot check with the same final filesystem race as ordinary seal.
It adds no lock, automatic revocation or cleanup of historical ciphertext. Anyone
with the public key can still create a new encrypted record.
