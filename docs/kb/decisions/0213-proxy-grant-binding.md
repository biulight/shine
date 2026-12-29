# 0213 — Verify the proxy target and user mapping together

**Status** Accepted for Shine 3.0 stage 6B.1 (F03), reader only.

## Decision

A [historical project installation](../operations/shine-3.0-baseline.md) could replace
the target without changing the user mapping. Even exact agreement between a legacy
launcher and its receipt cannot authorize injection. A shared ID alone would miss
edits to the mapping. A digest without a fresh ID would conflate two grants with
identical settings.

Read each manifest entry as either the original path string or a table with
`format = "bound-v1"`, `target` and `binding`. The corresponding user rule has
`command`, a canonical lowercase UUIDv4 `grant_id`, ordered `mappings`, explicit
`source` (`inherit` or `project`) and the existing `enabled` switch. A legacy rule
uses `with`. Reject mixed or incomplete rule shapes. Only the user rule can provide
the grant. Each explicit authorization must use a fresh ID, even for unchanged settings.

The binding is `sha256:` followed by lowercase hexadecimal SHA-256 of a compact UTF-8
JSON array with this exact order and no trailing newline.

```json
["shine.env-proxy.binding.v1","7cd318e3-5b25-411b-a534-8184e580a5ce","/røot","demo","/bin/./tool","bound-v1",[["A","A"],["A","B"]],"inherit"]
```

Preserve the absolute runtime path used for launcher binding, original command
spelling and absolute dispatch path. Validate the mapping grammar before hashing.
`A` and `A=A` are the same pair. Repeated sources may have different destinations.
Reject duplicate destinations, including ASCII case variants on Windows.
Exclude switches, project state, TOML layout, credential values and executable
contents. A mismatch blocks even disabled pass-through. This is a consistency
check. Someone able to rewrite both files can also recompute the digest.

## Transition

The legacy `--target` route accepts only a matching legacy path and still requires
[launcher ownership](0211-proxy-launcher-ownership.md). It cannot run a bound
receipt. Legacy writers cannot replace bound records or patch bound rules.
User toggles also refuse a bound record paired with an old rule.
Management of another legacy command can retain existing grants in the same files.
Listing verifies the association without writing or resolving credentials.

Only [verified bound launchers](0219-bound-proxy-activation.md) deliver values.
[Explicit installation](0218-proxy-publication.md) can now create a grant. It leaves project disables intact.
Using `mappings` instead of `with` is only one part of downgrade protection.
The [downgrade matrix](../../shine-3.0-prd.md#降级验证) and new launcher protocol
remain prerequisites to publishing grants.
