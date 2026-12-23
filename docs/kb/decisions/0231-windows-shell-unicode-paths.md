# 0231 — Load Windows Shell paths independently of the user's text encoding

The [bound templates](0204-shell-runtime-binding.md) put literal paths in CMD files.
With code page 936, a UTF-8 path can fail before Shine reaches the installed command.
Windows PowerShell 5.1 can also fail one step earlier, while loading the user profile.
An explicit invocation of a BOM-prefixed command does not exercise that path.

## Decision

Use `windows-bun-utf8-v1` in a schema 3 Shell receipt for new Windows Bun deliveries
with non-ASCII paths or names. Keep the previous [receipt formats](0203-shell-launcher-compatibility.md)
for exact reconstruction. Only reviewed installation or upgrade replaces old companions.
Use the existing PowerShell command bytes. For these CMD launchers, use the system
Windows PowerShell without loading profiles to read both console code pages.
`chcp` reports only the input page but sets both. CMD reads the installation literals
using the output page, with delayed expansion disabled. Switch only when needed,
restore both pages before invoking the child and end the temporary variable scope.
This adds a process at startup and another when restoring a distinct non-UTF-8
output page. Preserve the same invocation routes, including direct Bun without
declared inputs. Never feed caller stdin into a code page change.
Console code pages are shared. Restoration on normal launch does not isolate other
processes sharing the console or guarantee restoration after forced termination.

Keep user startup files in their existing encoding. When the PowerShell loader would
contain non-ASCII text, represent the path as UTF-16 code units in an ASCII expression.
Write a UTF-8 BOM on Shine's own non-ASCII profile. Accept an old literal loader only
for the same expected path during replacement or removal. Account cleanup still
requires exact regeneration of the entire block. Keep the old generated profile
recognizable without its BOM.
