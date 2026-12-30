---
title: 初始化与管理系统
sidebar_position: 1
---

# 初始化与管理系统

使用系统预设，可以在 macOS、Ubuntu、Arch Linux 或 Windows 上安装选定的开发工具，并启用相应的 Shell
集成。Shine 也能单独管理私有 DNS 等系统设置，第三方软件的日常更新仍由包管理器或上游工具负责。

:::info 会修改哪些内容与如何撤销
- **改动范围：** `sys init` 刷新当前 Shell 的启动文件；`sys bootstrap` 通过系统包管理器安装所选开发工具并启用 Shell 集成；`sys apply` 写入可撤销的系统设置（如 `split-dns`，需要时会请求管理员权限）。
- **如何撤销：** 用 `shine sys profile disable <ITEM>` 关闭工具的 Shell 集成（软件本体由系统包管理器卸载）；受管系统设置用 `shine sys uninstall <ITEM> --dry-run` 预览并移除。
:::

## `shine sys` 四个核心子命令的区别

| 命令 | 作用 | 是否安装或卸载软件 |
| --- | --- | --- |
| `shine sys init` | 为已启用的集成设置或刷新 Shine 的启动入口 | 否 |
| `shine sys bootstrap` | 通过系统包管理器安装选定的开发工具，并启用对应的 Shell 集成 | 仅安装 |
| `shine sys profile enable/disable` | 开启或关闭某个工具的 Shine 受管 Shell 集成 | 否 |
| `shine sys apply` / `uninstall` | 应用或移除受管系统设置（如 `split-dns` 私有域名解析） | 否（仅系统配置） |

## 应用系统启动配置 {#refresh-initialization}

安装 Shine 后，先预览，再应用系统预设的启动配置。修改预设后也按这两步刷新。
Shine 会将个人修改与所选配置及其启用的集成合并。这个操作不会安装或卸载软件。

```bash
shine sys init --dry-run
shine sys init
```

检查预览中的目标 Shell 和启动文件（`~/.zshrc`、`~/.bashrc` 或 PowerShell profile）。
在 macOS 上，启用 Homebrew 等登录集成后，Shine 还会使用 `~/.zprofile`。打开新的登录 Shell
即可加载两个文件。停用最后一个登录集成时，Shine 会移除自己的登录入口，保留你的个人命令。
修改预设后，重新运行 `shine sys init`。

如需撤销 Shell 集成，可用 `shine sys profile disable <ITEM>` 关闭单个工具的集成；
若要卸载 Shine 程序本体，`shine self uninstall` 会一并移除 Shine 的受管启动项（先运行 `shine self uninstall --dry-run` 预览，确认后去掉 `--dry-run`）。

在 Linux 上切换 Bash/Zsh 时，此命令会将 Shine 的 Sys 配置加载入口切换到当前 Shell。
如果你管理多套 Shine 配置目录，请为 `shine sys init` 及后续 `shine sys profile` 保持相同的 `SHINE_CONFIG_DIR`（仅在旧配置中启用的集成会从启动配置中移除）。

在 macOS 上，如果 `~/.zprofile` 是符号链接，导致无法切换配置，请保留 dotfiles 中的原文件，
将链接替换为该文件的普通副本。用 `shine sys init --dry-run` 预览，确认后执行 `shine sys init`。
恢复链接前，请把核对过的改动同步回 dotfiles，让新的登录 Shell 使用更新后的配置。

使用外部预设时，按[外部代码授权说明](./custom-presets.md#授权外部代码)审阅代码后再应用。

## 先查看，再预览 {#先查看再执行}

列出当前系统可用的项目，并查看安装要求：

```bash
shine sys list
shine sys info neovim
```

执行 `bootstrap` 时会同时配置 Shell 启动项，请使用[当前系统支持的 Shell](#平台说明)。
默认列表、交互选择和配置组合都会过滤掉已声明 Shell 集成但与当前 Shell 不匹配的工具。
用 `shine sys list --all` 查看全部工具，或用 `shine sys info <ITEM>` 检查兼容性。
直接指定项目 ID 或使用 `--item` 可以跳过项目筛选。

各平台的项目与配置组合（profile）见[内置预设](../built-in-presets/index.md#系统预设)。
所用的包管理器及准备工作见[各平台的安装方式](../built-in-presets/system-bootstrap.md#installation-methods)。

预览想要安装的项目：

```bash
shine sys bootstrap neovim fzf --dry-run
```

预览会显示安装步骤和 Shell 配置改动，不会实际执行。继续之前，请确认所需的管理员权限、
下载操作和环境变量。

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

## Arch Linux 准备工作 {#arch-linux-preparation}

内置 Arch 方案及所需全系统更新步骤见 [Arch Linux 准备工作](../built-in-presets/system-bootstrap.md#arch-linux-preparation)。

## 打开新终端并查看结果

安装完成后，打开新的 Shell，让新命令和集成生效。查看已保存的结果：

```bash
shine sys status
```

这里展示每个项目最近一次保存的结果，可能来自不同次运行；它不会实时检查软件是否仍然存在，
或系统配置是否与记录一致。

Atuin 历史导入、ZeroTier 等软件专属步骤见[安装后说明](../built-in-presets/system-bootstrap.md#post-install-notes)。

## 下载时使用代理

添加 `--proxy` 可使用 Shine 的 HTTP 代理设置。先预览，再安装：

```bash
shine sys bootstrap fzf --proxy --dry-run
shine sys bootstrap fzf --proxy
```

在 Shine 的[用户环境设置](./environment.md#查看和设置变量)中配置 `PROXY_HOST`、`HTTP_PROXY_PORT` 和
`PROXY_NO_PROXY`。默认代理地址为 `http://127.0.0.1:6152`，请在预览中确认实际值。

Windows 上，winget 可能需要先在管理员 PowerShell 中启用代理选项：

```powershell
winget settings --enable ProxyCommandLineOptions
```

## 启用或禁用 Shell 集成 {#管理-shell-集成状态}

Shell 集成用于让终端找到工具，或启用提示符、历史搜索等功能。安装所选项目时会启用对应集成，
之前启用的集成仍然保留；改选其他配置组合也不会关闭它们。

| 需求 | 命令 |
| --- | --- |
| 预览禁用 fzf 集成 | `shine sys profile disable fzf --dry-run` |
| 禁用集成 | `shine sys profile disable fzf` |
| 重新启用 | `shine sys profile enable fzf` |

这些命令只修改 Shine 管理的 Shell 配置。禁用不会卸载软件；启用前需要先安装软件。
`shine upgrade` 不会启用或禁用这些集成。修改后请打开新的 Shell。

如果结果显示 `needs action`（需要处理），请检查输出指出的文件。合并需要人工处理时，Shine
会保留当前文件；即使命令正常退出，也应确认请求的集成是否已经生效。

## 升级已安装的软件 {#用软件自己的工具升级}

请使用安装该软件的包管理器或上游工具，例如 Homebrew、apt、pacman、winget、mise 或 rustup。
重新运行 `shine sys bootstrap` 会跳过已检测为安装完成的软件；补齐不完整的包组合时，可能更新其中的已有组件，
详见[Ubuntu 安装说明](../built-in-presets/system-bootstrap.md#ubuntu-installation-notes)。`shine update` 和
`shine upgrade` 处理的是 Shine 管理的配置，不负责第三方软件版本。

## 管理系统设置 {#受管系统项目}

私有 DNS 等受管配置使用 `apply` 和 `uninstall` 管理。使用 `split-dns` 前，请先完成
[私有 DNS 准备步骤](../built-in-presets/split-dns.md)。

| 需求 | 命令 |
| --- | --- |
| 预览私有 DNS 改动 | `shine sys apply split-dns --dry-run` |
| 应用配置 | `shine sys apply split-dns` |
| 重新应用当前操作系统上已安装的全部受管设置 | `shine sys apply` |
| 预览移除 | `shine sys uninstall split-dns --dry-run` |
| 移除配置 | `shine sys uninstall split-dns` |

执行前请审阅计划并确认；需要管理员权限时，Shine 会在确认后请求。使用
`shine sys info split-dns` 查看详情，使用 `shine sys status` 查看已保存的结果。

## 处理失败与冲突

- **安装失败或超时：** 查看报错项目，按安装器或包管理器的提示修复。`shine sys recover`
  不能撤销软件安装。
- **受管操作中断：** Shine 提示需要恢复时，运行 `shine sys recover` 并审阅计划。只有相关状态
  未发生变化时，才会完成或回退原操作；修改过的资源和无关的 Shell 内容会保留。
- **Ubuntu 上 Split DNS 服务重启失败。** 配置文件可能已经恢复。文件匹配时，
  `shine sys recover` 可能只清除日志，不会再次重启服务。用 `systemctl status systemd-resolved`
  查看服务状态，再用 `resolvectl status` 核对生效的 DNS 服务器和路由域是否符合恢复后的预期。
  如果服务未运行或规则不符，请与管理员一起处理服务故障，然后重新核对。
- **另一项系统操作仍在运行：** 等待它结束。如果 Shine 提示状态发生变化，请重新审阅计划后重试。
- **Shell 配置冲突：** 结果显示 `needs action` 时，检查输出指出的文件；当前配置会保留，其他文件
  可能已经更新。只有希望备份并替换冲突配置，而非保留和合并自己的修改时，才使用
  `shine sys init --force-profile`。
- **初始化配置刷新中断：** 重新预览并运行 `shine sys init`；`sys recover` 不能回滚这次刷新。

## 支持的 Shell {#平台说明}

macOS 支持 zsh，Ubuntu 和 Arch Linux 支持 bash 和 zsh，Windows 使用 PowerShell。
Ubuntu、Arch Linux 和 macOS 的终端外观自动设置见[终端主题同步](./terminal-theme-sync.md)。
