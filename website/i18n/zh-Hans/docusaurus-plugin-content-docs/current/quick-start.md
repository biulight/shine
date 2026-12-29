---
title: 快速开始
sidebar_position: 3
---

import Tabs from '@theme/Tabs';
import TabItem from '@theme/TabItem';

# 快速开始

用 2 分钟体验 Shine 的两项核心能力——安装内置预设和按需为单次命令注入变量，无需提前准备本地代理服务或特定应用。
开始前请先[安装 Shine](./installation.md)，并确认 `shine --version` 正常输出。

## 1. 查看可用预设

```bash
shine list --available
```

可以追加 `shell`、`app` 或 `sys` 按类型筛选（例如 `shine list --available shell`），或分别运行
`shine shell list`、`shine app list`、`shine sys list`。

## 2. 查看并安装一个 Shell 预设

这里以内置的 `utils` 预设为例，它不依赖外部代理或第三方应用。先查看包含的命令，再执行安装：

```bash
shine info shell/utils
shine shell install utils
```

写入任何文件前，`shine shell install` 会完整展示计划中的文件、命令入口、Shell 启动文件改动与所需权限，
默认选「否」，审阅后确认即可安装。

打开新终端，或重新加载当前 shell 配置使新命令生效：

<Tabs groupId="os">
<TabItem value="unix" label="macOS / Linux">

```bash
source ~/.zshrc   # Bash 用 source ~/.bashrc
```

</TabItem>
<TabItem value="windows" label="Windows PowerShell">

重新打开终端，使更新后的 PowerShell profile 生效。

</TabItem>
</Tabs>

查看已安装状态和详情：

```bash
shine list
shine info shell/utils
```

## 3. 按需向单个命令注入变量

Shine 可以保存环境变量，并在运行单次命令时临时注入，不污染当前终端环境：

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

如使用 PowerShell 7，也可将 `powershell` 替换为 `pwsh`。

</TabItem>
</Tabs>

体验完成后清理演示变量：

```bash
shine env delete DEMO_GREETING
```

如果要将真实的 API 密钥加密保存并在运行时按需解密，请继续阅读[加密密钥与项目工作区](./guides/secrets-and-workspaces.md)。

## 4. 安全预览并卸载

预览移除 `utils` 的影响范围：

```bash
shine shell uninstall utils --dry-run
```

确认无误后去掉 `--dry-run` 即可卸载。Shine 只移除自身管理的脚本、命令入口和相关 Shell 启动文件片段。

## 下一步

按你的实际目标继续探索：

- 用内置[代理命令](./built-in-presets/proxy.md)一键开关终端代理；
- 管理 Ghostty、Surge 或 Clash Verge Rev 等[应用配置](./guides/app-presets.md)；
- 了解如何[在 AI 辅助开发中保护密钥](./guides/agent-secret-safety.md)；
- 使用[初始化与管理系统](./guides/system-init.md)安装常用开发工具并配置 Shell 集成；
- [保存重复命令](./guides/tasks-and-serve.md)，或使用 [SSH 会话与文件传输](./guides/ssh-transfer.md)和 [SSH 密钥授权](./guides/ssh-secret-broker.md)；
- 用 [overlay 自定义内置预设](./guides/custom-presets.md)，或[编写并发布自己的预设](./guides/author-presets.md)。
