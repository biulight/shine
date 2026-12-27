---
title: 管理 Shell 预设
sidebar_position: 1
---

# 管理 Shell 预设

Shell 预设可为 Bash、Zsh 和 PowerShell 等安装命令。有些命令还需要 Bun 等运行环境。
要在当前会话中修改环境，脚本必须兼容你使用的 Shell。

:::info 会修改哪些内容与如何撤销
- **写入位置：** 在 `~/.shine/bin/` 创建命令入口、在 `~/.shine/presets/shell/` 保存内部预设文件，并对需要修改当前终端会话的命令（如 `setproxy`）在 Shell 启动文件中加入受管片段。
- **如何撤销：** 先运行 `shine shell uninstall <CATEGORY> --dry-run` 预览，再运行 `shine shell uninstall <CATEGORY>` 仅移除 Shine 安装的内容。
:::

## 查看与安装

先查看预设，再选择一种安装范围：

| 操作 | 命令 |
| --- | --- |
| 查看 Shell 预设 | `shine shell list` |
| 安装 proxy 类别 | `shine shell install proxy` |
| 只安装这一个命令 | `shine shell install utils/shine-env-export` |
| 安装当前平台可用的全部类别 | `shine shell install` |

安装类别会启用其中适用于当前平台的全部命令；只需要一个命令时，使用 `category/command`。
不要仅传命令名，因为不同类别可能有同名命令。

执行前请审阅计划中的命令、配置改动、备份和所需权限，确认后才会安装，默认为否。
需要详细路径和权限时，添加 `--verbose`。

Shell 命令以你的权限运行，没有沙箱隔离。外部预设与 overlay 中的代码需要审阅和授权：
交互确认可以只批准本次操作；自动化中使用 `--yes` 前须已有信任授权。
该选项只跳过提示，不会跳过安全检查，且不能与 `--dry-run` 同用。
具体授权步骤见[自定义预设](./custom-presets.md#声明权限)。

安装后打开新终端。要为 Bash、Zsh 或 PowerShell 注册 Shine 命令补全，请运行以下命令。
在 Unix 上先检查 `SHELL` 是否指向目标 Shell，尤其是在另一个 Shell 里启动 Bash 时。

```bash
shine completions install
```

## 更新 Shine 后刷新命令和补全 {#refresh-shell-integration}

仅更新程序不会刷新已安装的启动器或当前会话中的函数。使用自定义运行时时，
升级命令或安装补全时请在 `shine` 后加上 `--config-dir <DIR>`，指定原安装目录。

- **macOS Bash 3.2**。如果能运行 Shine 但补全失效，重新运行 `shine completions install`，
  打开加载了 `~/.bashrc` 的新 Bash 会话。用 `complete -p shine` 核对注册，再输入
  `shine compl` 并按 Tab。
- **Fish**。如果 Live 命令需要加载到当前会话，确认 `SHELL` 指向 Fish，运行
  `shine upgrade shell/<CATEGORY>/<COMMAND>`，审阅并确认计划后，在新会话里试用该函数。
  Fish 不支持自动注册 Shine 补全。
- **Windows**。如果运行时目录、脚本路径（包括外部 Live 来源）、分类名或命令名
  包含非 ASCII 字符，请用
  `shine upgrade shell/<CATEGORY>` 刷新受影响的 Bun 启动器，审阅计划后再确认。
  旧 PowerShell 启动文件仍无法加载受管脚本时，运行 `shine completions install` 刷新受管加载块。
  分别在新开的 CMD 和加载了启动文件的 PowerShell 会话中验证命令。
  如果 Shine 提示加载块已被修改，先核对并保留个人修改。

## 修复安装

命令入口或 Shell 配置损坏时，先检查差异，再决定是否用预设内容替换：

```bash
shine info shell/proxy --diff
shine shell install proxy --replace-managed
```

`--replace-managed` 可以覆盖受管设置。预设文件经过修改或归属不明时，Shine 不会接管。
如果安装或升级因此停止，请先确认要使用哪份预设。

- 使用自己的预设时，将 `SHINE_PRESETS` 指向包含 `shell/` 的来源根目录，再审阅计划。
- 使用内置预设时，先备份冲突文件，再将它们移出 `~/.shine/presets/shell/<CATEGORY>/`。
- 如果无法核实外部预设的快照，请先确认原始来源可用。旧版安装记录可能不包含完整的快照信息。
  备份并移走对应的 `~/.shine/installed/shell/<CATEGORY>/` 目录，再重新安装需要的命令。
  完成前，共用该快照的命令可能暂时无法使用。

命令与已有文件冲突时，请先检查提示中的路径，再决定是否删除或替换。
切换预设来源或更新 Shine 后，可运行 `shine upgrade shell/<CATEGORY>` 更新已安装命令。
外部代码仍需审阅和授权。

## 安装、升级或卸载中断后怎么办 {#恢复中断的-shell-事务}

若另一项 Shell 操作仍在运行，请等待它结束。如果 Shine 提示已审阅的变更发生变化，
请重新审阅 Plan 后再重试。

如果 Shell 预设操作意外中断，Shine 可能会暂停后续修改操作，并提示先执行恢复：

```bash
shine shell recover
```

查看恢复计划，确认后执行。Shine 会根据中断位置撤销未完成的变更，或保留已完成的操作并清理残留文件。
恢复 Shell 配置时，Shine 会保留无关内容。

如果相关文件在中断后被修改，Shine 会停止恢复并保留这些文件，避免覆盖你的修改。请保留报错信息和相关文件，根据提示排查，不要手动删除恢复记录或回滚文件。

自动化环境可使用 `shine shell recover --yes` 跳过交互确认；安全检查仍会执行。

## 卸载

| 操作 | 命令 |
| --- | --- |
| 预览卸载类别 | `shine shell uninstall proxy --dry-run` |
| 审阅后执行 | `shine shell uninstall proxy` |
| 另一种范围：仅卸载此命令 | `shine shell uninstall utils/shine-env-export` |

卸载前同样需要审阅并确认计划。按命令卸载会保留同类别中其他已安装命令及它们需要的共享文件。
外部预设源目录和 `~/.shine/config.toml` 始终保留；Shell 配置中的其他内容也会保留。

不指定目标的 `shine shell uninstall` 会卸载全部已安装的 Shell 预设，并清理剩余的受管启动配置。
在内部 Shell 缓存中，Shine 仅清理与安装记录和内置预设核对一致且未经修改的脚本。
修改过的脚本、额外文件和无法核实的副本（包括外部预设快照）会保留。请先用 `shine shell uninstall --dry-run` 核对范围。

卸载和恢复不需要先授权被移除的代码。旧脚本若仍使用 `--purge`，请按
[升级与迁移](./upgrading.md#upgrade-to-shine-26)移除该选项。

## 更新外部预设

默认的 **snapshot（快照）模式**下，同一类别的已安装命令共用一份审阅过的副本。
用 `shine update shell/<CATEGORY>` 查看变化，再用 `shine upgrade shell/<CATEGORY>` 一起更新已安装的命令。

即使写了命令名，`shine upgrade shell/<CATEGORY>/<COMMAND>` 仍会升级整个类别中所有已安装的命令，
不会添加未安装的命令。如果单独安装一个命令会替换另一个已安装命令的脚本，Shine 会停止。
请先审阅并升级整个类别，再重试安装。

即使只改了共享辅助文件，也请核对计划列出的每个已安装命令。每个受影响的外部命令
都需要匹配的信任授权，或由你交互确认本次操作。使用 `--yes` 前，必须已具备所有必要授权。

如果类别升级中断，且 Shine 提示需要恢复，请先运行 `shine shell recover`。
随后重新运行 `shine upgrade shell/<CATEGORY>`。即使脚本内容已经一致，也请核对待更新的安装记录。
完成升级后再卸载单个命令。

live 模式会在下次调用时直接使用修改后的来源，需要 `--development` 授权。
只有确实信任该来源的未来代码修改时才使用它；普通快照授权不能用于 live 模式。
如果 `list` 或 `info` 显示 `development trust required`，请先审阅来源并按提示重新授权。
设置方式见[自定义预设](./custom-presets.md)。

## 内置常用命令

可选命令及其前置条件见[内置 Shell 预设](../built-in-presets/index.md#shell-预设)。
`shine shell list` 只显示当前平台可用条目。

用 Bun 编写跨平台预设的方法见[可选运行时的 Shell 入口](./custom-presets.md#可选运行时的-shell-入口)。
