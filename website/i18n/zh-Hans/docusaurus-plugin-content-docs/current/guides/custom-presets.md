---
title: 用 Overlay 自定义预设
sidebar_position: 4
---

# 用 Overlay 自定义预设

只需要微调少量内置文件（例如 Surge 或 Clash 规则）时，优先使用 **overlay**，其余文件继续跟随内置预设更新；
需要完全维护一整套自有预设时，再使用外部 `presets_dir`。

如果要从零编写新的 App、Shell 或 Sys 预设、校验元数据或打包分发，请阅读[编写与发布预设](./author-presets.md)与[预设编写规范（shine.toml）](../reference/preset-configuration.md)。

Overlay 按相对路径覆盖同名文件，其余内容沿用基础来源。完整外部 `presets_dir` 提供全部 App 与 Shell
类别，缺少的文件不会从内置预设补齐。

查看 `shine list` 输出中的 `Preset Source` 和 `Presets Overlay`，确认 Shine 当前使用的文件来源。
请将示例路径和 `<PATH>` 替换为自己的目录，包含空格的路径需要加引号。

如果 Shine 提示默认使用的 `$SHINE_CONFIG_DIR/presets/` 可能包含旧缓存，请先核对文件。
审阅和安装时都将 `SHINE_PRESETS` 指向你要使用的预设根目录。即使目录相同，显式选择来源时的授权
也不会自动用于隐式选择的 App 或 Shell 代码。

## 使用 Overlay 覆盖少量文件 {#使用-overlay-覆盖少量文件}

定制内置类别时，先创建 overlay 目录，复制该类别，再关联目录。例如，从 Surge 开始：

```bash
mkdir -p ~/dotfiles/shine-overlay
cd ~/dotfiles/shine-overlay
shine preset copy app/surge
shine preset overlay link .
shine preset overlay info
```

编辑 `app/surge/` 下的文件，删除不需要定制的复制文件，让它们继续沿用基础来源。
后续应用步骤见 [Surge 配置](../built-in-presets/surge.md)。Overlay 也可以增加新类别。

`preset copy` 按 `app/<name>`、`shell/<name>` 或 `sys/<name>` 复制完整类别；
已有文件时只有加 `--force` 才会覆盖。

不再使用此 overlay 时再执行：

```bash
shine preset overlay unlink
```

解除链接只移除用户设置，保留源文件。Shine 管理的镜像目录仍是保留位置。需要开发信任时，请保持 Git overlay
关联或使用单独的工作副本。通过 `SHINE_PRESETS` 选择已解除关联的镜像无法获得开发信任。

### 使用 Git 镜像 Overlay {#使用-git-镜像-overlay}

要让多台设备共用一个只读 overlay，请在每台设备上执行以下命令。即使在项目内运行，修改的也是用户配置。

```bash
shine preset overlay link --git https://example.com/team/shine-overlay.git --branch main
shine preset pull
shine preset overlay info
```

请把 Shine 管理的镜像当作只读副本：拉取会替换其内容，包括本地修改和额外文件。请在另一个工作副本修改、
推送，再在各设备运行 `shine preset pull`。需要保留本地修改时，使用手动关联的 overlay。
未指定 `--branch` 时，Shine 跟随远端默认分支。如果提示镜像路径被其他目录占用，请将该目录移到
别处后重试。

切换仓库或分支时，用新的来源重新运行 `shine preset overlay link --git`。如果已安装的命令直接
指向镜像，请先卸载该命令，切换后再安装。Shine 会保留旧副本并显示路径，删除前请检查其中的本地文件。

如果 Shine 提示切换中断，请在同一配置目录下单独运行 `shine preset pull`。这次调用只恢复用户配置
中已保存的选择。检查 `shine preset overlay info` 的结果和保留的副本，确认需要同步后再运行一次
拉取命令。如果恢复时报告冲突，请原样保留镜像及其同级目录，以便检查。

如果 Shine 无法核实镜像，先用 `shine preset overlay info` 确认来源，再运行 `shine preset pull`。
如果镜像未经核实导致 Shine 无法加载其中的 `shine.env.toml`，也按此处理。
授权新来源前，用 `shine trust inspect <TARGET>` 复核受影响的授权。

## 导出完整预设 {#导出完整预设}

要独立维护一套完整预设时，先关联目标目录再导出（不传目标目录时，`shine preset export` 会写入已关联的目录）：

```bash
shine preset link ~/dotfiles/shine-presets --create
shine preset export
```

导出内容包括内置预设以及当前 overlay 中的覆盖与新增文件（仅存在于外部基础目录中的文件不参与导出；
`preset copy` 始终只提取原始内置类别）。未指定 `--force` 时，已有普通文件会保留。

<details>
<summary>导出与复制的安全限制（符号链接与路径冲突）</summary>

- 覆盖内置预设时请使用普通文件。导出会跳过 overlay 内部的符号链接，同名的内置文件仍会导出。
- `preset copy` 和 `preset export` 都会拒绝作为输出的符号链接、特殊文件及链接子目录，即使指定 `--force` 也不例外。请选择普通目录树作为输出位置。
- 如果导出会覆盖 overlay 源文件或写入 Shine 管理镜像的保留位置，请另选输出目录。即使指定 `--force`，将包含 `overlay/` 子目录的内容导出到镜像的父目录时也会停止。
- 如果两个 overlay 文件的名称在目标文件系统上发生冲突，请给其中一个改名，或选择能区分这两个名称的目标目录。

</details>

配置外部目录后，`install`、`list` 和 `update` 都从该目录读取。如果移动了已关联的预设目录或 overlay，
请在安装或升级前恢复目录，或重新关联到新位置。

也可以通过环境变量临时试用一个预设目录，而不改写用户配置：

```bash
SHINE_PRESETS=~/dotfiles/shine-presets shine list --available
```

不再使用整套外部预设时，运行 `shine preset unlink`。它只移除来源设置，不删除源文件或卸载
已安装预设。`SHINE_CONFIG_DIR` 或 `SHINE_PRESETS` 仍可能指定其他来源，请再次检查 `Preset Source`。

### 选择外部 Shell 的部署方式 {#选择外部-shell-的部署方式}

外部 Shell 预设默认采用 **snapshot（快照）** 模式：已安装命令持续使用审阅过的副本，直到你应用更新。
编辑来源后，运行 `shine update` 检查变化，再用 `shine upgrade` 应用。

编写预设、希望反复测试源文件内容时，可在关联来源时显式启用 **live** 模式：

```bash
shine preset link ~/dotfiles/shine-presets --live
```

以 live 模式安装后，Shell 和 Bun 源文件的修改在下一次调用时生效。修改 `target`、`runtime`、
`transforms` 或 `env` 后，仍需执行 `shine upgrade`。

每次调用时，Live 模板都用用户级的值刷新共享脚本。需要随项目变化的值，请在 Bun 命令的
`env` 中声明，并从进程环境读取。模板替换失败时，命令停止，原脚本保留。如果渲染成功后
解密或启动失败，请解决相应错误后重试。Shine 会保留刷新后的脚本，其他调用还可能再次更新它。

如果其他命令也使用同一份渲染脚本，Shine 可能会阻止单独修改。请用
`shine upgrade shell/<CATEGORY>` 一起审阅该类别的已安装命令，解决部署模式或来源冲突后再重试安装。
多个命令渲染同一源文件时，转换步骤和顺序必须一致。需要不同转换时，请使用不同的源文件。

保留同一来源并恢复 snapshot 模式时，运行不带 `--live` 的
`shine preset link ~/dotfiles/shine-presets`。无论向哪个方向切换，都要对需要切换的已安装类别
运行 `shine update shell/<CATEGORY>`，再运行 `shine upgrade shell/<CATEGORY>`。
只修改关联设置不会改变已安装命令。

Live 模式需要[开发信任](#授权外部代码)，也就是同时授权未来的代码修改。移动已关联的来源后，请关联
新路径并运行 `shine update`，再用 `shine upgrade` 应用报告中的变更。

## 拉取 Git 管理的来源

外部预设目录或手动关联的 overlay 是 Git 仓库时，按需选择拉取操作：

| 操作 | 命令 |
| --- | --- |
| 仅拉取预设源 | `shine preset pull` |
| 拉取后检查更新 | `shine update --pull` |
| 拉取后更新配置 | `shine upgrade --pull` |

请先确保 `PATH` 中有 Git，并提交或另行保存本地修改。拉取完成后，
`update` 和 `upgrade` 会重新加载用户设置和所选 overlay 的环境值。

当 Shine 默认使用 `$SHINE_CONFIG_DIR/presets/` 时，只有确认该目录是独立的 Git 工作树根目录才会拉取。
Shine 会跳过包含运行时的父仓库，仍可更新独立的 overlay。显式选定的预设来源或手动关联的 overlay
可以是仓库的子目录，此时拉取会更新整个仓库。

拉取前，所有待处理仓库都必须满足以下条件：

- 工作区没有已跟踪或未跟踪的改动；
- 当前处于分支上，而不是 detached HEAD；
- 当前分支已经设置 upstream。

这些来源使用 `git pull --ff-only`。Shine 不会自动 stash、rebase、reset 或解决分支冲突；请自行
处理报告中的工作区或分支问题后重试。上述限制不适用于 `--git` 管理的 overlay，其本地镜像会被拉取替换。

## 授权外部代码 {#授权外部代码}

外部预设与 overlay 脚本以当前用户权限运行，没有沙箱隔离。交互式安装或更新时，请审阅操作计划并确认
其中列出的代码。本次授权仅适用于当前操作和已审阅内容，也包含安装后才运行的 Shell 命令。审阅后内容变化
需要重新批准。`--yes` 不能代替人工确认；自动化操作必须事先获得匹配的信任授权。

需要持久授权时，先检查目标，再选择所需范围：

| 操作 | 命令 |
| --- | --- |
| 检查代码及所需访问 | `shine trust inspect <TARGET>` |
| 信任已审阅的版本 | `shine trust grant <TARGET>` |
| 同时信任未来的代码修改 | `shine trust grant <TARGET> --development` |
| 查看授权 | `shine trust list` |
| 撤销授权 | `shine trust revoke <TARGET>` |

目标写作 `app/<CATEGORY>`、`shell/<CATEGORY>/<COMMAND>`、`sys/<ITEM>`，
或用于系统公共启动配置的 `sys/profile/<os>`（`macos`、`ubuntu`、`arch`、`windows`）。
`preset` 代表当前预设中的所有可执行目标；
`shine trust revoke preset` 会清除所有已保存的预设信任授权。

快照信任在类别文件、元数据、来源层或可执行权限变化后需要重新审阅；它不会验证外部依赖、解释器、
工具或下载内容。开发信任还会接受所选本地来源中的未来代码修改；移动来源、新增目标或所需能力都
需要重新授权。对 Shine 管理的 Git overlay，开发信任允许所选 URL 和分支的后续更新。
更改其中任一项后，请重新审阅使用该 overlay 的代码。仅在接受这一范围时使用开发信任。
Shell 的 live 模式必须使用它。希望逐次审阅更新时，请选择 snapshot 模式。

显式 `info`/`update --run-generators` 同样需要持久信任；若只想授权一次生成操作，可使用交互式
`shine app refresh`。旧授权若提示需要重新审阅，请检查目标后重新授权。

AI 生成的代码也需要你审阅。对 AI 可写目录授予开发信任，也会授权所覆盖目标将来的 AI 修改。

## 编写自己的预设

准备新建 App、Shell 或 Sys 类别、声明脚本权限，或打包分享预设？请继续阅读[编写与发布预设](./author-presets.md)。
