# 0230 — Source Native Live output in Fish

Fish cannot parse the Bash launcher generated for transformed Native Live commands.
Keep the [recorded launcher formats](0203-shell-launcher-compatibility.md) unchanged.
Refresh the generated Fish functions through reviewed installation or upgrade.
Recognize exact older Fish profiles during removal and inline loader migration.

Choose the function from the projected or installed receipt. Never infer its
delivery from the current file type. An interrupted switch can leave a link
to old output where a launcher should be. Ordinary native links retain their
direct source function. For transformed Native Live, pass the canonical target
to the installation's renderer. Under the
[Live rendering locks](0205-shared-live-rendering.md), require a unique transformed
Native Live receipt with `needs_source` and verify its reconstructed launcher.
Return a single UTF-8 path without line breaks only after successful rendering.
Fish sources that literal path with the caller's arguments. An error must stop the
function before sourcing any file, even if a previous render exists.
