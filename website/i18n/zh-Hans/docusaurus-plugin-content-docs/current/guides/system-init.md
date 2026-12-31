---
title: 初始化与管理系统
sidebar_position: 1
---

# 初始化与管理系统

使用系统预设，可以在 macOS、Ubuntu、Arch Linux 或 Windows 上安装选定的开发工具，并启用相应的 Shell
集成。Shine 也能单独管理私有 DNS 等系统设置，第三方软件的日常更新仍由包管理器或上游工具负责。

## 查看可用软件 {#先查看再执行}

不使用系统预设时可以跳过 Sys。先运行 `shine sys list`，再用 `shine sys info fzf` 查看详情。
**Installed** 表示当前能否检测到软件，`Unknown` 表示无法核实。**Enabled** 表示已保存的集成选择或受管设置记录。
即使 **Enabled** 显示 **Yes**，也可能同时看到 **Resource missing**，表示DNS 资源缺失。
Shell 摘要单独核对共享启动入口和生成脚本。`--all` 会列出其他系统的目录项，仅供浏览。

用 `shine sys info fzf --diff` 检查单项差异。共享启动内容的变化请用 `shine update --diff` 查看。
这些检查不会应用变更。涉及私密文件内容或无法安全展示的变化只显示摘要。预设缺失时仍能查看记录，恢复预设后再核实。

## 选择并安装工具 {#交互选择或应用-profile}

按需选择一种方式：

| 需求 | 命令 |
| --- | --- |
| 交互选择项目 | `shine sys bootstrap` |
| 只安装 fzf | `shine sys bootstrap fzf` |
| 依次安装 Neovim 和 fzf | `shine sys bootstrap neovim fzf` |
| 使用命名组合 | `shine sys bootstrap --preset <PROFILE>` |

批准前请检查改动、所需权限和恢复限制。需要详情时加上 `--verbose`。
外部脚本会以你的权限运行，没有沙箱隔离，请先审阅代码。

安装期间按提示操作，并等待本次操作结束。项目按顺序执行，遇到首个失败或超时便停止，
每个安装器最多运行 30 分钟。是否成功请以 Shine 的最终结果为准，不要仅凭安装日志中的成功提示判断。

在脚本中使用时，请参阅[系统命令选项](../reference/commands.md#系统预设)，了解 `--yes`
及外部代码的授权要求。

安装不带 Shell 集成的软件时，Shine 不改启动文件。带集成的工具安装成功或检测到已安装时，会自动启用集成。
如果 Shine 已保存启用选择，但写入启动文件失败，处理报错后运行 `shine sys refresh` 即可，无需重装软件。

默认选择按当前 Shell 筛选。直接指定 ID 或使用 `--item` 可以跳过筛选。
另见[安装方式](../built-in-presets/system-bootstrap.md#installation-methods)和[安装后操作](../built-in-presets/system-bootstrap.md#post-install-notes)。

## Arch Linux 准备工作 {#arch-linux-preparation}

内置 Arch 方案及所需全系统更新步骤见 [Arch Linux 准备工作](../built-in-presets/system-bootstrap.md#arch-linux-preparation)。

## 管理单个工具 {#管理-shell-集成状态}

`shine sys disable fzf` 停用集成并保留 fzf。用 `shine sys enable fzf` 重新启用。
没有集成的工具无需执行这两条命令。

## 管理系统设置 {#受管系统项目}

[配置私有 DNS](../built-in-presets/split-dns.md) 后，运行 `shine sys enable split-dns`。
用 `shine sys disable split-dns` 撤销受管设置。授权前请核对计划。

### 处理旧版 Sys 文件 {#legacy-sys-files}

3.0 移除了 `managed-file`。请从外部预设或 Overlay 删除旧声明。需要继续交付文件时，改用 [App 预设](./app-presets.md)。
Shine 不会自动转换记录或更新这些文件。先运行 `shine sys info <ITEM>` 查看原路径、备份和停用条件。

- 文件与记录一致时，用 `shine sys disable <ITEM>` 移除文件或还原原件。确认旧记录已解除，再安装新的 App 配置。
- 文件已丢失且没有备份记录时，停用只清除旧记录。有备份记录时，需先将与上次交付完全一致的文件放回原路径。
- 文件已修改、备份不可用或无法确认路径时，请保留文件、备份和记录，先核实现场。

## 刷新启动配置和系统设置 {#refresh-initialization}

修改预设、Overlay 或用户配置后，运行 `shine sys refresh`。它会应用已启用的受管设置，也可以首次接入 Shell。
打开终端或切换项目时无需刷新。

- `shine sys refresh --diff` 只查看具体变化。只想看计划时用 `--dry-run`。
- `shine sys refresh --skip-admin` 把需要管理员权限的变更留到下次刷新。
- `shine update --diff` 检查全部已安装配置，包括**已经接入**的 Sys 启动配置。
  `shine upgrade` 应用审阅过的更新。两者都不会重新接入已解除的运行时。
  用 `shine upgrade --skip-admin` 可以先应用其他更新，推迟需要管理员权限的变更。

打开新 Shell 加载改动。macOS 的 [Homebrew 登录集成](./upgrading.md#macos-zsh-login) 还会使用
`~/.zprofile`。请在新登录 Shell 中运行 `brew --prefix` 核实路径。
个人定制请放在用户 Overlay 或 Shine 管理块之外。刷新会替换 `~/.shine/profile/` 下生成的脚本，清理已无命令的阶段。

## 更换运行时目录

切换 `SHINE_CONFIG_DIR` 前，在旧运行时执行 `shine sys detach`。它会移除启动块、生成脚本和归属记录，
保留软件、启用选择和受管系统设置。需要在新运行时接入时，运行 `shine sys refresh`。
若旧目录已删除，请核对记录中的路径后再确认 `detach`。存储设备暂时不可用时先重新连接。
Shine 不会接管仍然存在的其他运行时。

## 操作中断后 {#profile-recovery}

按提示在同一运行时执行 `shine sys recover`。如果回滚了启动入口，请用 `shine sys refresh --dry-run`
核对计划。刷新也会处理已启用的受管设置。需要推迟管理员操作时可用 `shine sys refresh --skip-admin`。

如果启动文件是链接，请在 dotfiles 中保留原件，用普通副本替换链接。检查后重试，确认新 Shell 正常再同步回去。
外部代码请参阅[授权说明](./custom-presets.md#授权外部代码)。

## 下载时使用代理

添加 `--proxy` 可使用 Shine 的 HTTP 代理设置。例如：

```bash
shine sys bootstrap fzf --proxy
```

在 Shine 的[用户环境设置](./environment.md#查看和设置变量)中配置 `PROXY_HOST`、`HTTP_PROXY_PORT` 和
`PROXY_NO_PROXY`。默认代理地址为 `http://127.0.0.1:6152`，请在计划中确认实际值。

Windows 上，winget 可能需要先在管理员 PowerShell 中启用代理选项：

```powershell
winget settings --enable ProxyCommandLineOptions
```

## 升级已安装的软件 {#用软件自己的工具升级}

请使用安装该软件的包管理器或上游工具，例如 Homebrew、apt、pacman、winget、mise 或 rustup。
重新运行 `shine sys bootstrap` 会跳过已检测为安装完成的软件；补齐不完整的包组合时，可能更新其中的已有组件，
详见[Ubuntu 安装说明](../built-in-presets/system-bootstrap.md#ubuntu-installation-notes)。`shine update` 和
`shine upgrade` 处理的是 Shine 管理的配置，不负责第三方软件版本。

## 支持的 Shell {#平台说明}

macOS 支持 zsh，Ubuntu 和 Arch Linux 支持 bash 和 zsh，Windows 使用 PowerShell。
Ubuntu、Arch Linux 和 macOS 的终端外观自动设置见[终端主题同步](./terminal-theme-sync.md)。
