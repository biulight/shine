---
title: 故障排查
sidebar_position: 7
---

# 故障排查

先运行 `shine --version` 记录版本，再使用 `shine list`、`shine info <TARGET>` 或对应命令的 `--dry-run` 收集当前状态。

## 安装与命令

### 安装后找不到命令

先确认该预设提供的是 `~/.shine/bin/` 下的独立命令（例如 `img-compress`），还是通过 Shell 启动文件加载的函数（例如 `shell/proxy` 的 `setproxy`）：

1. **重新打开终端**（或运行 `source ~/.zshrc` / `source ~/.bashrc`），让新的 `PATH` 和启动配置生效。
2. **检查 `PATH` 与已安装状态：**

```bash
echo "$PATH"
shine list
shine info shell/utils
```

如果是独立命令，请检查安装目录下的 `bin`（默认为 `~/.shine/bin`）是否在 `PATH` 中。
如果缺少 `setproxy` 等函数，请检查当前 Shell 是否加载了对应的启动文件。
更新 Shine 后命令或补全仍异常时，请[按 Shell 刷新命令和补全](./guides/shell-presets.md#refresh-shell-integration)。

如果依然缺少命令文件，先检查本地修改，再用 `shine shell install <CATEGORY> --replace-managed` 重建受管文件和命令入口。

### Shine 副本更新失败 {#copy-update-failed}

如果提示 Shine 管理的镜像只读，请检查当前运行的程序和用户 `config.toml` 中的 `self_install_dest`。
从镜像外运行 Shine。如果记录的目标指向镜像，请用 `shine self install --dest <PATH>`
登记镜像外的另一个可执行文件路径，再重试 `shine self upgrade`。

其他错误请先查找本机所有 Shine 程序副本（macOS/Linux 运行 `which -a shine`，Windows 运行 `where.exe shine`），
解决报错并确认有权写入目标位置后，用已升级的 Shine 运行 `shine self install --dest <PATH>`，
将 `<PATH>` 替换为提示中的副本路径。

### `shine self uninstall` 卸载 Shine 本体无法完成 {#uninstall-blocked}

本节仅针对**卸载 Shine 程序本体**（`shine self uninstall`）。如果是卸载某个应用或 Shell 预设时因本地修改被拦截，请查看[应用配置显示为用户修改](#应用配置显示为用户修改)，或先运行 `shine <app|shell> uninstall <CATEGORY> --dry-run`。

如果 `shine self uninstall` 需要从另一个副本完成卸载，请手动将可执行文件复制到 Shine 管理的预设镜像外的临时位置。不要用 `shine self install` 创建临时副本。

- **程序位于 Shine 管理的镜像内。** 用 `shine self uninstall --dry-run` 核对路径。如果目录链接发生了变化，请恢复原来的指向。如果程序本身位于镜像内，只将已核实的程序副本移出镜像后再重试。
- **macOS 或 Linux 提示程序受保护。** 保存副本后，请管理员删除提示中列出的可执行文件。
- **Windows 提示程序正在运行。** 关闭所有使用该可执行文件的实例。

然后以原用户身份、使用原配置运行 `<临时副本> self uninstall`。清理成功后再删除临时副本。

如果本地修改或未完成的操作阻止清理，请按提示恢复后重试。已完成的清理仍然生效。
如果 Shine 要求单独清理服务，请按[移除 HTTP 服务的步骤](./guides/upgrading.md#清理旧版本的本地-http-服务)处理。

## 配置与预设

### 应用配置显示为用户修改 {#应用配置显示为用户修改}

Shine 默认保留安装后被修改过的文件。先查看差异：

```bash
shine info app/starship --diff
```

需要采用预设版本时运行 `shine app install starship --replace-managed`。卸载时，只有明确要删除这些本地修改才使用 `shine app uninstall starship --force`；先运行相同命令并加上 `--dry-run`。

### 操作中断后阻塞后续修改

如果 `shine upgrade` 中途停止，已完成的改动会保留。如果计划在等待批准或获取锁时发生变化，
请先核对提示中的改动，再次运行 `shine upgrade` 审阅剩余工作。

如果 Shine 提示上次安装、升级或卸载中断且需要恢复，请先运行对应的命令，再重试。

```bash
shine app recover      # 应用预设
shine shell recover    # Shell 预设
shine sys recover      # 受管系统设置、旧版 managed-file 事务和 Shell 集成变更
```

审阅恢复计划后再确认。中断后被修改过的文件会被保留。不要手动删除恢复记录或 `*.shine.bak` 备份文件来绕过报错。

如果回滚 Sys 集成变更后工具仍意外加载或无法使用，请先[刷新生成的 Shell 脚本](./guides/system-init.md#profile-recovery)，无需急着重装软件。

如果 `shine shell recover` 提示无法核实缓存或快照目录，请检查中断后是否将该目录选作预设来源。
保留本地文件，恢复原先的来源选择，再在同一运行时重试。

### 外部预设代码因未受信任被拦截

内置预设无需额外授权，但外部预设和 overlay 在执行前需要审阅代码——尤其在使用 `--yes`、`--run-generators` 或 Shell `live` 模式时：

```bash
shine trust inspect <TARGET>    # 审阅代码路径与声明的能力
shine trust grant <TARGET>      # 审阅后授予快照信任
shine trust list                # 查看当前授权
```

使用 Shell `live` 开发模式时，需要加 `--development` 授予开发信任。详见[外部代码信任](./reference/configuration.md#外部代码信任)。

### 使用的不是预期预设

预设来源和 overlay 由用户设置决定。可以在任意目录查看当前选择。

```bash
shine list
shine preset overlay info
```

核对输出中的 `Preset Source` 与 `Presets Overlay`，并与[目录与来源优先级](./reference/configuration.md#目录与来源优先级)对照。

如果两个终端显示的来源不同，请对比两边的 `SHINE_CONFIG_DIR` 和 `SHINE_PRESETS`。
项目的 `shine.config.toml` 无法另选预设来源。

### 修改 env 后配置没有变化

`shine env set` 更新变量，但已安装模板不会自动重写。运行：

| 操作 | 命令 |
| --- | --- |
| 详细检查待更新内容 | `shine update --verbose` |
| 更新配置并显示详细输出 | `shine upgrade --verbose` |

共享模板使用用户环境，只改项目变量不会改变模板内容。请在项目之外运行 `shine env explain <KEY>`
核对用户值的来源。要修改用户设置，可使用 `shine env set <KEY> <VALUE> --global`。

如果问题表现为私有域名或 `192.168.x.x` 地址仍然被终端代理接管，请确认 `PROXY_NO_PROXY` 包含对应域名或网段，运行 `shine upgrade shell/proxy` 并重新打开终端；完整排查见知识库中的[终端代理误拦截 ZeroTier 私有域名的排查与修复](https://blog.biulight.top/timeline/knowledge/terminal-proxy-no-proxy-zerotier)。

### 项目配置未生效或提示存在旧环境文件 {#升级到-040-后提示旧配置文件}

项目配置使用 `shine.config.toml` 和 `shine.env.toml`。只有确认 `config.toml` 或 `.env.toml` 属于 Shine 时，才将其改为对应的文件名。

如果 Shine 提示存在 `~/.shine/env.toml`，请将其改名为 `~/.shine/shine.env.toml`。
如果两个文件都存在，先将内容合并到 `shine.env.toml` 并处理重复键，再移除 `env.toml`。

### 生成式 App 文件刷新失败

先确认类别已安装。用 `shine app info <CATEGORY>` 找到对应的源文件名。
按预设要求准备运行时，在项目之外用 `shine env explain <KEY>` 逐项核对生成器输入的用户来源。
再用源文件名替换 `<SOURCE_FILE>` 重试。

```bash
shine app refresh <CATEGORY> <SOURCE_FILE>
```

Surge 特有的订阅错误见[刷新订阅](./built-in-presets/surge.md#刷新订阅)。

如果目标文件已被修改，先查看差异；只有确定要覆盖本地修改时才加 `--force`。
刷新失败会保留上次成功生成的文件。

自动与手动生成的区别见[刷新生成的配置](./guides/app-presets.md#生成式文件与-surge-uri-订阅)。
提交问题前，请检查报错输出，避免附上密钥。

### `shine preset pull` 拒绝更新来源

先区分来源类型：通过 `shine preset overlay link --git` 创建的 overlay 是 Shine 管理的镜像，
拉取时会丢弃镜像内的本地修改和额外文件。请在上游仓库修改，不要直接编辑本机镜像；
详见[使用 Git 镜像 Overlay](./guides/custom-presets.md#使用-git-镜像-overlay)。

对于自己维护的外部来源或手动链接的 overlay，`shine preset pull` 只对干净、已设置 upstream
的普通分支执行快进更新。进入错误信息显示的仓库并检查：

```bash
git status
git branch --show-current
git branch -vv
git pull --ff-only
```

请自行提交、stash 或处理本地改动和分支分歧，再重新运行 `shine preset pull`。对于这些手动维护的来源，Shine 不会自动丢弃改动或解决冲突。若提示找不到 Git，请先安装 Git 并确认 `git` 在 `PATH` 中；非 Git 预设目录被跳过属于正常行为。

## 加密与密钥

### 加密、解密或封存失败（`age` / GPG）

先查看当前配置的本机身份与变量来源：

```bash
shine env secret identity list
shine env explain <KEY>
```

常见原因：

- **缺少加密工具：** 请安装 `age`（使用 tagged Touch ID 或手机接收者需 1.3+）或 `gpg`，并确认已在 `PATH` 中。
- **接收者不匹配：** 本机身份不在密文的 `age_recipients` 或 `gpg_recipients` 列表中。请有解密权限的协作者添加你的接收者并重新封存。
- **`shine env run` 中工作区变量看起来没生效：** 默认（`override_process_env = false`）当前终端已导出的同名变量优先于工作区值。请取消终端中的旧变量，或在 `shine.workspace.toml` 中设为 `override_process_env = true`。
- **旧版 `gpg_key_id` 或 `age1se...` 报错：** 先运行 `shine state migrate --dry-run` 预览，再运行 `shine state migrate` 迁移。

## 系统初始化与任务

### 系统初始化前想确认影响

```bash
shine sys info <ITEM>
shine sys bootstrap --dry-run
shine sys disable <ITEM> --dry-run
```

使用 `shine sys list` 和 `shine sys info` 确认当前版本提供的项目及安装要求。
如果此前合并在 Shell 启动文件中留下了冲突标记（`<<<<<<<` / `=======` / `>>>>>>>`），请先手动编辑解决后再应用改动。

### 任务运行结果和手动执行不同

保存的任务需要管道、重定向、变量展开或通配符时，请显式调用 Shell：

```bash
shine task save kill-port -- sh -c 'lsof -ti :3000 | xargs kill'
```

额外参数会追加到已保存命令末尾：

```bash
shine task run my-task -- --verbose
```

## SSH 与更新

### SSH 文件传输不可用

`shine local` 只能在 `shine ssh` 打开的远端 shell 中使用。若提示缺少 `SHINE_SSH_SESSION`、`SHINE_SSH_TOKEN` 或 `SHINE_SSH_REMOTE_SOCK`，请退出后重新用 `shine ssh <HOST>` 进入。

远端也需要能运行兼容的 `shine local`。先检查：

```bash
shine local status
which shine
shine --version
```

传输前优先预览路径和覆盖行为：

```bash
shine local download ./remote.log ./remote.log --dry-run
shine local upload ./local.log /tmp/local.log --dry-run
```

使用 rsync 时默认跳过已有文件，添加 `--force` 后才允许覆盖；目录目标已存在时，`--force` 表示合并写入。
SCP（包括自动回退）即使不带 `--force` 也可能覆盖文件。传输前请预览路径，并备份目标中需要保留的文件。

### 检查维护事项和中断操作 {#没有显示维护提醒}

`shine state check` 分别报告维护事项和中断操作。预览迁移请用 `shine state migrate --dry-run`。
如果迁移提示需要恢复，请先在同一运行时检查并执行指定的恢复命令，然后重试迁移。

自动提醒可能在后续交互命令中出现，重定向或自动化命令会
跳过它们。若检查无法完成，请确认当前用户能访问系统服务管理器后重试。

### 自动更新检查失败

网络或 GitHub API 不可用时，Shine 会跳过版本检查并继续执行原命令。恢复网络后可绕过 24 小时缓存重新检查：

```bash
shine update --refresh-release
```
