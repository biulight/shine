---
title: 安装与升级
sidebar_position: 2
---

import Tabs from '@theme/Tabs';
import TabItem from '@theme/TabItem';

# 安装与升级

官方脚本从 GitHub Releases 下载适用于 macOS、Linux 或 Windows 的 Shine，支持 x86_64 和 ARM64。
已经在用 Shine？替换程序前请先[确认升级方式](#升级-shine)。

## 选择版本 {#choose-release}

当前正在阅读 **Next（Shine 3.0）** 文档。

- **最新稳定版（目前为 2.x）：** 直接运行下方默认的 macOS/Linux 或 Windows 安装脚本（不要设置 `SHINE_VERSION`），并将右上角文档版本切换为对应稳定版。
- **Shine 3.0 候选发布版（RC.2）：** 先在 [GitHub Releases](https://github.com/biulight/shine/releases) 确认 `v3.0.0-rc.2` 和安装脚本均已发布，再使用对应平台的**指定版本**选项卡。稳定版更新会跳过候选版，从 RC.1 升级也需指定版本。
- **滚动预览版：** 参见[安装预览版](#安装-preview)（可能每天更新）。

从 2.x 升级时，请先[完整备份](./guides/upgrading.md#upgrade-to-shine-3)。在 macOS 上更新外部预设前，
请先阅读 [Zsh 升级步骤](./guides/upgrading.md#macos-zsh-login)。安装后打开新终端，运行
`shine --version`，确认版本号为 `3.0.0-rc.2` 再迁移。若不一致，请检查当前终端通过 `PATH` 找到的是哪个程序。

## macOS 与 Linux

官方 Linux 二进制文件支持 Ubuntu 22.04 及更新版本，最低支持 glibc 2.35。
使用更旧 glibc 的系统需要在兼容环境中从源码编译。

```bash
curl -fsSL https://github.com/biulight/shine/releases/latest/download/install.sh | sh
```

默认安装到 `~/.local/bin/shine`。如果运行 `shine --version` 提示找不到命令，请按脚本提示将该目录加入 `PATH`（例如在 shell 配置文件中加入 `export PATH="$HOME/.local/bin:$PATH"`），然后重新打开终端。

验证安装：

```bash
shine --version
```

如果需要更换安装目录或安装特定版本，可选用下面对应的命令。

<Tabs>
<TabItem value="directory" label="指定安装目录">

```bash
curl -fsSLo install.sh https://github.com/biulight/shine/releases/latest/download/install.sh
SHINE_INSTALL_DIR="$HOME/bin" sh install.sh
```

</TabItem>
<TabItem value="version" label="指定版本">

```bash
curl -fsSLo install.sh https://github.com/biulight/shine/releases/download/v3.0.0-rc.2/install.sh &&
  SHINE_VERSION=3.0.0-rc.2 sh install.sh
```

</TabItem>
</Tabs>

## Windows PowerShell

```powershell
irm https://github.com/biulight/shine/releases/latest/download/install.ps1 | iex
```

默认安装到 `%LOCALAPPDATA%\Programs\shine\shine.exe`。如果安装目录尚未加入用户 `PATH`，请按脚本提示添加，再打开新终端。

运行 `shine --version` 验证安装。

如果需要更换安装目录或安装特定版本，可选用下面对应的命令。

<Tabs>
<TabItem value="directory" label="指定安装目录">

```powershell
Invoke-WebRequest https://github.com/biulight/shine/releases/latest/download/install.ps1 -OutFile install.ps1
$env:SHINE_INSTALL_DIR = "$env:USERPROFILE\bin"
.\install.ps1
```

</TabItem>
<TabItem value="version" label="指定版本">

```powershell
& {
    Invoke-WebRequest https://github.com/biulight/shine/releases/download/v3.0.0-rc.2/install.ps1 -OutFile install.ps1 -ErrorAction Stop
    $env:SHINE_VERSION = "3.0.0-rc.2"
    .\install.ps1
}
```

</TabItem>
</Tabs>

以上环境变量在当前 PowerShell 会话中持续生效。

:::tip 下一步
确认 `shine --version` 正常输出后，即可前往[快速开始](./quick-start.md)体验常用操作，或浏览[内置预设](./built-in-presets/index.md)。
:::

## 安装预览版 {#安装-preview}

预览版会替换同一目录中的稳定版。
在已有的 2.x 安装上试用 3.0 预览版前，请先[完整备份](./guides/upgrading.md#upgrade-to-shine-3)并保留配套的 2.x 程序。
预览版的稳定性可能低于正式版。如果之前设置过 `SHINE_VERSION`，请先取消设置再运行安装脚本（例如在 PowerShell 中运行 `Remove-Item Env:SHINE_VERSION`）。

macOS 或 Linux：

```bash
curl -fsSL https://github.com/biulight/shine/releases/download/preview/install.sh | sh
```

Windows PowerShell：

```powershell
irm https://github.com/biulight/shine/releases/download/preview/install.ps1 | iex
```

安装后运行 `shine --version` 检查版本。更新预览版或切回稳定版，请参阅[升级 Shine](#升级-shine)。

## 使用 cargo-binstall 安装

已安装 [cargo-binstall](https://github.com/cargo-bins/cargo-binstall) 时：

```bash
cargo binstall shine-cli
```

安装完成后，确认 `$CARGO_HOME/bin`（通常为 `~/.cargo/bin`）已加入 `PATH`，再运行 `shine --version` 验证。升级时，再次运行 `cargo binstall shine-cli` 即可。

## 从源码安装

已安装 Rust **1.90 或更高版本**时，可从 crates.io 安装：

```bash
cargo install shine-cli
```

如需安装本地源码版本，请在 Shine 仓库根目录运行 `cargo install --path .`。

## 升级 Shine

<span id="升级到-shine-28" />
<span id="升级到-shine-272" />
<span id="升级到-shine-271" />
<span id="升级到-shine-27" />
<span id="升级到-shine-26" />
<span id="清理旧版本的本地-http-服务" />

升级前请阅读[升级与迁移](./guides/upgrading.md)，按当前版本和使用的功能确认必要操作。
新增功能与修复列表见[版本说明](https://github.com/biulight/shine/releases)。

从 2.x 升到 3.0（包括预览版）前，请先[完整备份](./guides/upgrading.md#upgrade-to-shine-3)。
切换渠道会更换程序，之前的配置和安装记录不会自动还原。

**要从 3.x 退回 2.x？** 即使显式指定渠道，`shine self upgrade` 也会拒绝安装旧主版本。
预览版和候选发布版（RC）同样适用。如果 3.x 已写入变更，或你无法确定，
请先[成套恢复 2.x 安装](./guides/upgrading.md#downgrade-to-shine-2)，再运行任何 2.x 命令。
只替换程序可能让已停用命令包装器的项目重新注入凭据。

| 操作 | 命令 |
| --- | --- |
| 升级到最新稳定版 | `shine self upgrade` |
| 重装最新稳定版，或在同一大版本内切回稳定版 | `shine self upgrade --channel stable` |
| 更新到滚动预览版 | `shine self upgrade --channel preview` |

## 安装额外的 Shine 副本

使用 `shine self install --dest <PATH>`（`<PATH>` 为目标可执行文件路径，例如 `~/bin/shine`）将 Shine 安装到另一个位置。
在 Unix 上省略 `--dest` 时默认安装到 `/usr/local/bin/shine`（可能需要 `sudo`），与默认安装到 `~/.local/bin/shine` 的 `install.sh` 不同。
请选择 Shine 管理的预设镜像以外的可写目录，即使镜像已解除链接也一样。如需通过命令名运行该副本，请将其所在目录加入 `PATH`。

Shine 将目标路径记录在所选用户配置的 `config.toml` 中。从任何目录自升级都会同步这个副本。
如果旧版只在项目的 `shine.config.toml` 中记录了路径，请从另一份 Shine 可执行文件运行
`shine self install --dest <PATH>`，将该副本登记为今后的同步目标。卸载时会保留项目里的旧设置。

如果提示副本更新失败，请参阅[故障排查](./troubleshooting.md#copy-update-failed)。

## 卸载 Shine

在需要清理的账户和配置下，运行 `shine self uninstall --dry-run`，查看将移除哪些内容、哪些 Shine
程序副本会保留。Shine 会保留个人配置、任务、外部预设、加密身份，以及通过系统初始化（bootstrap）安装的软件。

运行 `shine self uninstall` 并确认卸载。如需跳过确认，可加 `--yes`。
卸载最后一份已知程序时，Shine 也会解除当前运行时可核实的 Sys 集成。
清理完成后，按 Shine 的提示处理剩余的可执行文件或启动项。

如果预览提示需要手动移除受保护或正在运行的程序，或清理中断，请参阅[卸载 Shine 无法完成](./troubleshooting.md#uninstall-blocked)。
