# 0216 — Select one scope for a bound proxy rule

**Status** Accepted for Shine 3.0 stage 6C.2 (F10). Preparation only.

## Decision

Require a [matching receipt](0213-proxy-grant-binding.md) and apply
[project restrictions](0215-project-proxy-restrictions.md) before loading Env
sidecars. A disabled rule needs no values. Reject mappings to `SHINE_CONFIG_DIR`
or `SHINE_PRESETS`, including aliases and Windows case variants.

Count `KEY` and `KEY_SECRET` as the same logical source. Check the nearest
project configuration and sidecar together. If both layers together supply
every requested key, use only those layers. Reject partial coverage. A project
URL must never be paired with an inherited personal token.

Only `inherit` with zero project matches may use the four user layers, and
only if project discovery succeeded and no retired project overlay is declared.
Never inspect that old directory. Require all values in the selected scope,
prefer ciphertext within it and decrypt once per source. A failed decrypt
cannot fall back to plaintext or to another scope.

Check encodings, required tools and user identity selection across the batch.
On Unix require execute access to a regular file on PATH for each selected
backend. A later executable can satisfy lookup after an inaccessible file.
Apply the same check when counting GPG as a hybrid candidate. With no
preference, age can be the sole candidate even if a non-executable GPG file
exists. An explicit GPG choice still fails without trying age.
Unresolved identity review stops even on a terminal, before any tool probe.
GPG alone needs no age identity. Freeze one [hybrid](0084-hybrid-secret-envelope.md)
backend without an interactive choice. If both GPG and age are needed, check
the temporary destination and require age 1.3 or newer before the first decrypt.
Keep the individual backend checks. Preserve explicit Env, SSH, Broker and
declared Bun policies.

## Activation boundary

The [legacy entry point](0200-automatic-injection-during-migration.md) cannot
consume this preparation. [Bound launch](0219-bound-proxy-activation.md) checks
the runtime, launcher set and target before releasing the installation locks.
Prepare outside them. Verify any managed Git source again after decryption.
Check local Git configuration, HEAD and branch evidence after reacquiring the
locks, without launching Git. Recheck the configuration and Env inputs, nearest
project, overlay presence and identity selection. This does not pin private key
contents.
