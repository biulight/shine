---
title: Quick start
sidebar_position: 3
---

import Tabs from '@theme/Tabs';
import TabItem from '@theme/TabItem';

# Quick start

This 2-minute walkthrough covers both core parts of Shine—installing a preset and injecting an
environment variable for a single command—with no external proxy service or extra app required.
First [install Shine](./installation.md) and confirm `shine --version` works.

## 1. Browse available presets

```bash
shine list --available
```

Add `shell`, `app`, or `sys` to filter by kind (for example, `shine list --available shell`), or
run `shine shell list`, `shine app list`, and `shine sys list`.

## 2. Inspect and install a Shell preset

We’ll use `utils`, a built-in Shell preset that works out of the box without extra services.
Inspect what it includes, then run install:

```bash
shine info shell/utils
shine shell install utils
```

Before writing anything, `shine shell install` shows the full plan (files, command entries, profile
changes, and permissions) and defaults to No. Review the plan and confirm to install.

Open a new terminal or reload your shell profile so the new commands are available:

<Tabs groupId="os">
<TabItem value="unix" label="macOS / Linux">

```bash
source ~/.zshrc   # Bash: source ~/.bashrc
```

</TabItem>
<TabItem value="windows" label="Windows PowerShell">

Reopen the terminal so the updated PowerShell profile takes effect.

</TabItem>
</Tabs>

Inspect what is now installed:

```bash
shine list
shine info shell/utils
```

## 3. Provide a variable to one command

Shine can store variables and pass them only to a single command without changing your terminal
environment:

<Tabs groupId="os">
<TabItem value="unix" label="macOS / Linux">

```bash
shine env set DEMO_GREETING "hello-shine"
shine env run --no-workspace --with DEMO_GREETING -- printenv DEMO_GREETING
```

</TabItem>
<TabItem value="windows" label="Windows PowerShell">

```powershell
shine env set DEMO_GREETING "hello-shine"
shine env run --no-workspace --with DEMO_GREETING -- powershell -NoProfile -Command '$env:DEMO_GREETING'
```

If you use PowerShell 7, you can replace `powershell` with `pwsh`.

</TabItem>
</Tabs>

Clean up the demo variable when finished:

```bash
shine env delete DEMO_GREETING
```

To encrypt real API keys and secrets so they are decrypted only on demand, see
[Encrypt secrets and project workspaces](./guides/secrets-and-workspaces.md).

## 4. Preview a safe uninstall

Preview what removing `utils` will touch:

```bash
shine shell uninstall utils --dry-run
```

Remove `--dry-run` to uninstall. Shine removes only the scripts, command entries, and profile
fragments it manages.

## Next steps

Choose the workflow that matches what you need:

- toggle terminal proxy settings with the [Proxy commands](./built-in-presets/proxy.md) preset;
- manage [application configuration](./guides/app-presets.md), such as Ghostty, Surge, or Clash Verge Rev;
- [protect secrets during AI-assisted development](./guides/agent-secret-safety.md);
- install tools and shell integration with [system initialization](./guides/system-init.md);
- save [repeatable tasks](./guides/tasks-and-serve.md) or use [SSH file transfer](./guides/ssh-transfer.md) and [SSH Secret Broker](./guides/ssh-secret-broker.md); or
- customize built-in presets with an [overlay](./guides/custom-presets.md) or [author your own preset](./guides/author-presets.md).
