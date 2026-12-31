---
title: 管理环境变量与命令包装器
sidebar_position: 5
---

# 管理环境变量与命令包装器

Shine 可以保存预设模板使用的变量，并在运行指定命令时按需注入变量或解密后的密钥，
不污染整个终端会话。不要把真实密钥写进公开仓库或文档示例。

**简单选择规则：** 个人默认值和预设参数从 `shine env set KEY VALUE --global` 开始；
团队加密密钥、分层项目环境和临时密钥文件请使用[加密密钥与项目工作区](./secrets-and-workspaces.md)（`shine.workspace.toml`）。

按需求选择流程：

- [设置预设变量](#查看和设置变量)，例如代理地址。
- [只向一个命令提供变量](#只向一个命令提供变量)，不改变当前终端。
- [安装命令包装器](#为固定凭据变量安装透明代理)，为可信 CLI 每次自动注入固定凭据变量。
- [向远端 SSH 命令提供变量与密钥](#向远端命令提供变量与密钥)。
- [配置 GPG/age 加密、项目工作区与临时密钥文件](./secrets-and-workspaces.md)。

## 涉及哪些配置文件？

| 使用场景 | 涉及文件 | 能否提交到 Git |
| --- | --- | --- |
| 用户级安装输入与个人默认值 | `~/.shine/config.toml`（`[env]`）、`~/.shine/shine.env.toml` | 否（本机个人配置） |
| 项目执行变量（如 Shell Bun 命令声明的输入） | `shine.config.toml`（`[env]`）、`shine.env.toml` | 仅限非敏感值或密文 |
| 分层项目环境与团队密钥 | `shine.workspace.toml` + `.env*.shine.toml` | 加密敏感值后可以提交 |
| 仅限本机的个人覆盖 | `shine.config.local.toml` | 绝不提交（加入 `.gitignore`） |

不要把私有身份文件或尚未封存的明文密钥提交到版本控制。只为可信命令批准解密；接收值的命令
及拥有足够权限的其他进程都可能读取明文。

## 查看和设置变量 {#查看和设置变量}

要检查用于安装的值，请在项目之外运行以下命令。按需选择操作，删除会移除保存的用户设置。

| 操作 | 命令 |
| --- | --- |
| 查看变量及其来源 | `shine env list` |
| 读取生效值 | `shine env get HTTP_PROXY_PORT` |
| 检查优先级和来源 | `shine env explain HTTP_PROXY_PORT` |
| 为安装设置用户默认值 | `shine env set HTTP_PROXY_PORT 6152 --global` |
| 删除该用户设置 | `shine env delete HTTP_PROXY_PORT --global` |

预设专属的默认值与用法见[内置预设](../built-in-presets/index.md)。

`shine env list` 隐藏敏感值；`shine env explain KEY` 隐藏所有值，并指出生效值来自哪个文件。
只在安全终端中使用 `--reveal`；它不会解密密钥。注入时优先使用 `KEY_SECRET`，再使用 `KEY`，
因此修改明文值不一定会改变命令收到的值。

进入项目后，缺省说明和敏感标记仍来自用户预设目录中的 `env.toml`。
若 `shine.config.toml` 仍含已废弃的预设来源字段（`presets_dir`、`presets_overlay_dir` 或
`presets_overlay_git`），`env list` 默认隐藏所有值；移除前请先检查旧目录中的 `env.toml`
是否标记了额外的敏感变量。

全局 `~/.shine/config.toml` 和项目 `shine.config.toml` 的 `[env]` 支持简写字符串，也支持
同时记录值和说明：

```toml
[env]
HTTP_PROXY_PORT = "6152"
API_URL = { value = "https://api.example.com", description = "API 地址" }
```

`value` 的使用方式与简写字符串完全相同；`description` 会显示在 `shine env list` 中。
对已有详细条目执行 `shine env set API_URL https://api.example.org` 时，Shine 会更新 `value` 并保留
说明。

写入目标由参数和当前目录确定，与有效值来自哪里无关：

| 参数 | 目标 |
| --- | --- |
| 无范围参数 | 当前项目 `shine.config.toml` 的 `[env]`，无项目时为全局配置 |
| `--global` | 全局 `config.toml` 的 `[env]` |
| `--project` | 最近项目的 `[env]`，无项目时报错 |
| `--env-file` | 所选或默认范围的 `shine.env.toml` |
| `--overlay` | 当前手动 overlay 的 `shine.env.toml` |

在 `--global`、`--project` 和 `--overlay` 中选择一个范围。需要写入该范围的环境文件时，
添加 `--env-file`；对 `--overlay`，加与不加都指向同一个文件。脚本中应明确指定写入位置，
避免依赖执行时的目录。

共享模板、App 生成器和 Sys 设置只读取**用户层**的值。在项目内运行 `shine env explain KEY`
会在项目覆盖该键时额外显示共享预设使用的来源（`Shared preset input`）。用户目录的 `~/.shine/shine.env.toml`
优先于 `--global` 写入的 `config.toml`。当前项目配置损坏时，仍可用 `--global` 修改用户设置。

同名变量被更高优先级的文件覆盖时，不指定目标的写入会被拒绝。先用 `shine env explain KEY`
查找生效来源，再选择要修改的位置。

| 操作 | 命令 |
| --- | --- |
| 写入全局配置 | `shine env set HTTP_PROXY_PORT 7890 --global` |
| 写入项目配置 | `shine env set HTTP_PROXY_PORT 8080 --project` |
| 写入项目 env 文件 | `shine env set HTTP_PROXY_PORT 8081 --project --env-file` |
| 写入手动 overlay | `shine env set HTTP_PROXY_PORT 6152 --overlay` |
| 从全局 env 文件删除 | `shine env delete HTTP_PROXY_PORT --global --env-file` |
| 加密项目中的 `MY_TOKEN`，将密文以 `MY_TOKEN_SECRET` 保存到项目 env 文件中 | `shine env secret encrypt --from MY_TOKEN --project --env-file` |

`env secret encrypt --from KEY` 会保留原明文，默认将密文保存为 `KEY_SECRET`，也可用 `--set`
指定其他名称。写入位置决定了 Shine 在哪里查找 `KEY`（项目写入查项目层；`--global`、`--overlay`
或项目外写入查用户层）。确需跨范围复制时，先核对目标的接收者，再省略 `--from`、明确指定写入位置
和 `--set KEY_SECRET` 并通过标准输入传入原始字节。

<details>
<summary>存储规则与写入边界说明</summary>

- `delete` 只删除目标文件实际存在的项，不删除其他层或同时删除 `KEY_SECRET`；不存在则报错。删除会恢复继承，不表示禁用变量，空字符串仍是合法值。
- Shine 管理的 Git overlay 镜像禁止直接写入；应修改上游、使用手动关联的 overlay，或选择本地覆盖文件。
- 环境变量写入期间请勿同时编辑配置。若提示文件发生变化，请检查后重试。若提示“文件已保存，但有效状态核对失败”，说明写入已发生；再次修改前，请重新查询该值。
- 写入会保留注释和无关条目，拒绝符号链接及特殊文件。Unix 文件仅允许所有者访问，但未加密的值仍然是明文。

</details>

不带 `[env]` 表头的全局、overlay 和项目 `shine.env.toml` 覆盖文件也支持这两种格式：

```toml
HTTP_PROXY_PORT = "7890"
PROXY_HOST = { value = "127.0.0.1", description = "本地代理主机" }
```

可用的值格式、说明和覆盖顺序见[配置参考](../reference/configuration.md#env-条目格式与说明)。

首次使用时，先设置预设所需的变量，再安装 [Shell](./shell-presets.md) 或 [App](./app-presets.md)
预设。修改模板变量后，要更新已安装的预设，运行：

```bash
shine upgrade
```

## 只向一个命令提供变量 {#只向一个命令提供变量}

使用 `--with` 提供变量，不修改当前终端，也不创建工作区文件：

| 操作 | 命令 |
| --- | --- |
| 跳过工作区加载 | `shine env run --no-workspace --with MY_TOKEN -- bun run build` |
| 按原名称注入变量 | `shine env run --with MY_TOKEN -- bun run build` |
| 为子进程重命名变量 | `shine env run --with MY_TOKEN=API_TOKEN -- bun run build` |
| 注入多个变量 | `shine env run --with TOKEN_A --with TOKEN_B=OTHER_TOKEN -- bun run build` |

每个 `KEY` 都优先解密 `<KEY>_SECRET`，不存在时才读取明文 `<KEY>`。等号右侧是子进程中
的变量名。`--with` 从当前目录对应的配置取值，覆盖进程和工作区的同名变量。
即使用 `--workspace <FILE>` 选择另一个项目的工作区，`--with` 的来源也不变。
其他工作区变量仍会加载，除非指定 `--no-workspace`。

:::tip `--with` 在三个命令中的差异
- `shine env run --with KEY`：跨层优先解密 `KEY_SECRET`，不存在时退回明文 `KEY`。
- `shine env proxy --with KEY`：整组取自项目层或用户层，在所选层内优先使用 `KEY_SECRET`。
- `shine ssh --with KEY`：**仅读取**明文 `KEY`（不会自动解密 `KEY_SECRET`；需要解密时请使用 `--with-secret KEY`）。
:::

Shine 向上查找到最近的 `shine.workspace.toml` 就会停止。如果它不可读、是目录或是悬空链接，
请修复该位置，或用 `--workspace <FILE>` 指定要使用的文件。Shine 不会自动改用上级工作区。

`--no-workspace` 会完全跳过 `shine.workspace.toml` 查找，只合并当前进程环境和显式
`--with`；它不能与 `--workspace` 或 `--mode` 同时使用。

## 为单次命令或命令包装器提供凭据 {#选择单次注入还是透明代理}

偶尔执行一次敏感操作时，优先使用单次注入。例如，Cargo 的 `cargo:token` credential
provider 启用时，可以通过 `CARGO_REGISTRY_TOKEN` 读取 crates.io token，因此执行 yank 时
不必把 token 留在 Shell 中，也不必长期启用命令包装器：

```bash
shine env run --no-workspace \
  --with CARGO_REGISTRY_TOKEN \
  -- cargo yank my-crate@1.2.3
```

`--with CARGO_REGISTRY_TOKEN` 会优先解密 `CARGO_REGISTRY_TOKEN_SECRET`，只在本次运行中
注入 Cargo。Cargo 及其启动的后代进程仍然可以读取该值。日常持久使用 Cargo 认证时，Cargo
官方更推荐操作系统 credential provider；只有明确希望把 token 加密保存在 Shine 中时，才选择
Shine 注入。详见 [Cargo registry authentication](https://doc.rust-lang.org/stable/cargo/reference/registry-authentication.html)
和 [`cargo yank`](https://doc.rust-lang.org/stable/cargo/commands/cargo-yank.html)。

### 安装或重新绑定命令包装器 {#为固定凭据变量安装透明代理}

如果每次运行某个可信 CLI 都要提供相同的一组变量，可以安装命令包装器（`shine env proxy`）。
任何能运行该包装器的人（或 AI Agent）都能使用对应凭据；偶尔使用时，建议改用一次性
`shine env run --no-workspace --with ...` 并直接指定真实程序路径。

先核对 `PATH` 上真实程序的绝对路径，再连同**全部映射**一起安装包装器，并确保 Shine 的 `bin` 目录
（`~/.shine/bin`）在 `PATH` 中排在真实程序之前：

```bash
shine env proxy install gh --with GH_TOKEN --with GH_HOST --source project --expect-target /verified/path/to/gh
shine env proxy list
```

- `--expect-target` 用于核对 `PATH` 实际找到的绝对路径（非交互重绑必填；省略时在终端确认）。
- 每个变量使用一次 `--with KEY` 或 `--with KEY=ALIAS`。映射目标不得为 `SHINE_CONFIG_DIR` 或 `SHINE_PRESETS`（含别名及 Windows 大小写变体）。
- 选择 `--source` 取值策略：
  - `inherit`（首次安装和旧规则重绑的默认值）：项目提供**全部**映射键时使用项目值；项目一个都不提供时回退到完整用户值（若项目仍声明旧的 `presets_overlay_dir` 或 `presets_overlay_git` 则禁止回退）；若项目只提供部分键则直接停止（不会混用项目和个人凭据）。
  - `project`：要求项目提供全部映射键；在项目外或缺键时停止。
- 在选定的作用域内，`KEY_SECRET` 优先于明文 `KEY`。选定来源中缺值或解密失败时会停止运行。

日常管理命令包装器：

| 操作 | 命令 |
| --- | --- |
| 查看包装器与绑定状态 | `shine env proxy list` |
| 在用户范围停用注入（仅转发命令，子进程仍会继承 Shell 变量） | `shine env proxy disable gh` |
| 重新启用已验证的包装器 | `shine env proxy enable gh` |
| 在当前项目停用注入（写入 `[proxy].disable`） | `shine env proxy disable gh --project` |
| 移除当前项目的停用项（不会启用已停用的用户规则，也不清除旧项目限制） | `shine env proxy enable gh --project` |
| 卸载包装器并移除用户规则（保留项目限制） | `shine env proxy uninstall gh` |

自动命令包装器无法在交互终端中提示你[核对身份路径](./secrets-and-workspaces.md#升级后核对身份路径)，
请先完成待确认的核对再重试。如果本机同时可用两个混合加密后端，请在 `~/.shine/config.toml` 中设置
`hybrid_decrypt_backend`。

如果遇到 `recursive proxy dependency`，说明准备映射值时又调用了另一个已启用包装器的程序
（例如 Git 包装器调用 Git 验证 Shine 管理的 overlay）。请先运行 `shine env proxy disable git`
解除循环依赖，或将真实可执行文件排在 `PATH` 最前面以绕过包装器。

<details>
<summary>从 Shine 2.x 升级、旧规则重新绑定与冲突恢复</summary>

- **与 Shine 2.14.2 共存：** 如果还有机器用 Shine 2.14.2 读取同一份用户配置，请暂缓安装或重新绑定。升级前请按[从 2.x 升级到 3.0](./upgrading.md#upgrade-to-shine-3)备份；退回 2.x 前请[成套恢复备份](./upgrading.md#downgrade-to-shine-2)。
- **已移除的 `--project` 安装参数：** Shine 3.0 不再接受 `shine env proxy install --project`。直接删掉 `--project` 会变成用户级授权；`--source project` 只限制取值来源。
- **重新绑定旧版包装器：** 标为 `rebind required` 的已启用旧包装器会在启动前停止。重新运行 `shine env proxy install` 并给出全部映射即可完成绑定，同时保留用户规则的停用状态。旧版仅在某项目安装的包装器在项目外显示为 `pass-through, no user rule`（仅转发命令，不注入变量）；若停用早期包装器后仍报 `blocked`，请先重新绑定或卸载。
- **转换旧项目停用规则：** 确认**使用该项目的所有机器均已停用 Shine 2.x** 后，再预览并转换旧规则到 `[proxy].disable`：
  ```bash
  shine state migrate --convert-project-disables --dry-run
  shine state migrate --convert-project-disables
  shine env proxy list
  ```
  转换不会授予访问权限；请逐项复核保留的规则（含别名和重复项），如果凭据原由旧项目 overlay 提供，请先在项目中补齐所需值再使用包装器。
- **`disable` 本身失败时：** 如果安装中断或授权失配已导致包装器无法运行，`disable` 也可能失败。请停止使用该包装器，先按上述范围备份，然后直接重新绑定或卸载。
- **规则重名：** 若 `list` 提示规则歧义，请先备份用户 `config.toml` 和项目 `shine.config.toml`，确保每个命令最多保留一条用户规则和一条项目限制（Windows 不区分大小写）。如仍与 2.14.2 共存，请保留 `enabled = false` 的 `[[env_proxy]]` 条目，只从 `[proxy].disable` 中移除该命令。
- **包装器冲突与回滚未完成：** 检查 `~/.shine/bin`（若为符号链接或 Windows 目录联接，请恢复原目录，不要移动链接目标中的文件；Windows 上需同时检查 `gh`、`gh.cmd`、`gh.ps1`），备份本地修改后再移走冲突文件。若提示 `proxy rollback incomplete`，请备份列出的文件、保留已归属其他程序的文件（Windows 上妥善保管备份和暂存文件），并用 `shine env proxy list` 核对后再重试。

</details>

## 向远端命令提供变量与密钥 {#向远端命令提供变量与密钥}

通过 `shine ssh` 运行远端命令时，根据远端需要看到明文的范围选择方式：

| 目标 | 本机命令 | 明文可见范围 |
| --- | --- | --- |
| 转发普通变量 | `shine ssh --with API_URL dev` | 远端登录 shell 或指定命令 |
| 解密并直接转发一个密钥 | `shine ssh --with-secret API_TOKEN dev` | 远端登录 shell 或指定命令 |
| 由远端子命令按需请求本机解密 | `shine ssh --secret-broker ... dev` | 仅获准启动的远端子进程 |

直接转发密钥适合可信远端上的临时操作，但远端登录 Shell 和同账号进程可能读取明文。若解密私钥
必须保留在本机，而且只有指定远端子进程应接收明文，请使用 [SSH 密钥授权（Secret Broker）](./ssh-secret-broker.md)
（请先确认[本机 Broker 终端要求](./ssh-secret-broker.md#broker-client)）。

## 下一步：加密密钥与项目工作区

想用 GPG 或 age（含 Touch ID）加密保存 API 密钥、在 Git 中共享分层项目环境、导入 `.env` 文件
或使用临时密钥文件？请继续阅读[加密密钥与项目工作区](./secrets-and-workspaces.md)。
