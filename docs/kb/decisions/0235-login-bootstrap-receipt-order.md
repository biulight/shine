# 0235 — Save bootstrap intent before publishing any Shell integration

Amends [ADR 0234](0234-macos-login-profile-owner.md) and the successful-item
persistence order in [ADR 0128](0128-bootstrap-launcher-completion-and-broker-boundaries.md).

When bootstrap reactivated a disabled integration, it could attach a login
loader and then fail to save the receipt. After the startup file became a
link, even the correct writer's unique disabled receipt was stale. Another
configuration could take over while the old script still ran.

Software-only selections bypass account integration entirely. After installers
finish, recheck the observed inputs, permissions and ownership for successful
integrations, including detected installations. Save the batch before writing
the owner, scripts or startup entries. A failed save leaves the previous profile
intact. A later delivery failure retains intent for `shine sys refresh`. Keep the
toggle journal separate from non-transactional bootstrap delivery.
