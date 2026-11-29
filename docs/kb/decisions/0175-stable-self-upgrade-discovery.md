# 0175 — Discover stable self-upgrades from the latest release redirect

A shared outbound IP can exhaust GitHub's anonymous REST quota while public release assets
remain available. Stable archives already have deterministic names for every supported target
([ADR 0122](0122-cargo-binstall-release-verification.md)).

Use an anonymous HEAD request to the official repository's `releases/latest` page for explicit
stable self-upgrades. Accept a first-hop redirect to that repository's stable `v` tag, then
build the download URL from the pinned version and target. GitHub documents the latest-release
link but does not guarantee its redirect shape. If discovery fails, use the Releases API's tag
and asset list. Once a version is selected, surface download failures for that version.
