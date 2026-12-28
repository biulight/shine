---
title: 管理环境变量与密钥
sidebar_position: 4
---

# 管理环境变量与密钥

Shine 可以保存预设模板变量，也可以使用 GPG 或 age 封存项目环境中的敏感值。封存后的
密钥既可以提供给本机子进程，也可以通过 SSH Secret Broker 由远端命令按需请求本机解密。
不要把真实密钥写进公开仓库或文档示例。

按需求选择流程：

- [设置预设变量](#查看和设置变量)，例如代理地址。
- [只向一个命令提供变量](#只向一个命令提供变量)，不改变当前终端。
- 使用 [GPG](#使用-gpg-加密值) 或 [age](#使用-age-identity) 加密敏感值。
- [共享项目环境](#使用分层项目环境)，或[导入已有 dotenv 文件](#从-dotenv-初始化工作区)。
- [在构建时使用加密文件](#workspace-secret-files)，或[向远端提供密钥](#向远端命令提供变量与密钥)。

## 涉及哪些配置文件？

| 使用场景 | 涉及文件 | 能否提交到 Git |
| --- | --- | --- |
| 用户级安装输入与个人默认值 | `~/.shine/config.toml`（`[env]`）、`~/.shine/shine.env.toml` | 否（本机个人配置） |
| 项目执行变量（如 Shell Bun 命令声明的输入） | `shine.config.toml`（`[env]`）、`shine.env.toml` | 仅限非敏感值或密文 |
| 分层项目环境与团队密钥 | `shine.workspace.toml` + `.env*.shine.toml` | 加密敏感值后可以提交 |
| 仅限本机的个人覆盖 | `shine.config.local.toml` | 绝不提交（加入 `.gitignore`） |

不要把私有身份文件或尚未封存的明文密钥提交到版本控制。只为可信命令批准解密；接收值的命令
及拥有足够权限的其他进程都可能读取明文。

## 查看和设置变量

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
若 `shine.config.toml` 仍含 `presets_dir`、`presets_overlay_dir` 或 `presets_overlay_git`，
`env list` 默认隐藏所有值。删除这些设置前，请检查旧目录中的 `env.toml` 是否标记了额外的敏感变量，
并在用户预设目录的 `env.toml` 中保留这些标记。

如果 `env list` 提示无法读取 `env.toml`，请按报错路径恢复对该文件或其 overlay 目录的访问后重试。

如果 Shine 报告 TOML 格式错误，请修正提示的文件或字段后重试。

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

安装或更新共享模板、运行 App 生成器和应用 Sys 设置时，Shine 读取用户层的值。
在项目内运行 `shine env explain KEY` 可能看到项目覆盖。要核对安装输入，
请在项目之外用同一运行时检查。自定义运行时请用绝对路径，以免切换目录后选中别处。
用户目录的 `shine.env.toml` 优先于 `--global` 写入的 `config.toml`。

当前项目配置损坏时，仍可用 `--global` 修改用户设置。
全局编辑完成后，先查看全局生效结果。如果另有警告提示无法核对项目覆盖，说明编辑已经保存。
修复项目后，运行 `shine env explain KEY` 查看项目中实际生效的来源。

同名变量被更高优先级的文件覆盖时，不指定目标的写入会被拒绝。先用 `shine env explain KEY`
查找生效来源，再选择要修改的位置。写入低优先级文件不会覆盖高优先级的值，完成后请检查输出中的生效来源。

按需选择操作和写入位置：

| 操作 | 命令 |
| --- | --- |
| 写入全局配置 | `shine env set HTTP_PROXY_PORT 7890 --global` |
| 写入项目配置 | `shine env set HTTP_PROXY_PORT 8080 --project` |
| 写入项目 env 文件 | `shine env set HTTP_PROXY_PORT 8081 --project --env-file` |
| 写入手动 overlay | `shine env set HTTP_PROXY_PORT 6152 --overlay` |
| 从全局 env 文件删除 | `shine env delete HTTP_PROXY_PORT --global --env-file` |
| 加密项目中的 `MY_TOKEN`，将密文以 `MY_TOKEN_SECRET` 保存到项目 env 文件中 | `shine env secret encrypt --from MY_TOKEN --project --env-file` |

`env secret encrypt --from KEY` 会保留原明文，默认将密文保存为 `KEY_SECRET`，也可用 `--set`
指定其他名称。写入位置决定了 Shine 在哪里查找 `KEY`。

- 写入项目时（包括在项目内默认写入），先查项目的 `shine.env.toml`，再查 `shine.config.toml`
  的 `[env]`。项目的加密设置可以继承用户默认值。
- 使用 `--global`、手动 `--overlay` 或在项目外默认写入时，只从用户层读取变量值和加密设置。

如果只有另一范围定义了该键，Shine 会在调用 GPG 或 age 前停止。确需跨范围复制时，先核对目标的接收者，
再明确指定写入位置和 `--set KEY_SECRET`，通过标准输入传入原始字节，省略 `--from`。
同时省略 `--from` 和 `--set` 时，Shine 默认按用户加密设置加密标准输入并打印密文。

<details>
<summary>存储规则与写入边界说明</summary>

- `delete` 只删除目标文件实际存在的项，不删除其他层或同时删除 `KEY_SECRET`；不存在则报错。删除会恢复继承，不表示禁用变量，空字符串仍是合法值。
- Git 托管 overlay 镜像禁止直接写入；应修改上游、使用手动关联的 overlay，或选择本地覆盖文件。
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

## 只向一个命令提供变量

使用 `--with` 提供变量，不修改当前终端，也不创建 workspace 文件：

| 操作 | 命令 |
| --- | --- |
| 按原名称注入变量 | `shine env run --with MY_TOKEN -- bun run build` |
| 为子进程重命名变量 | `shine env run --with MY_TOKEN=API_TOKEN -- bun run build` |
| 注入多个变量 | `shine env run --with TOKEN_A --with TOKEN_B=OTHER_TOKEN -- bun run build` |
| 跳过工作区加载 | `shine env run --no-workspace --with MY_TOKEN -- bun run build` |

每个 `KEY` 都优先解密 `<KEY>_SECRET`，不存在时才读取明文 `<KEY>`。等号右侧是子进程中
的变量名。显式 `--with` 值优先于当前进程和 workspace 的同名变量。

Shine 向上查找到最近的 `shine.workspace.toml` 就会停止。如果它不可读、是目录或是悬空链接，
请修复该位置，或用 `--workspace <FILE>` 指定要使用的文件。Shine 不会自动改用上级工作区。

`--no-workspace` 会完全跳过 `shine.workspace.toml` 查找，只合并当前进程环境和显式
`--with`；它不能与 `--workspace` 或 `--mode` 同时使用。

## 为单次命令或包装器提供凭据 {#选择单次注入还是透明代理}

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

### 安装或重绑命令包装器 {#为固定凭据变量安装透明代理}

如果每次运行某个可信程序都要提供相同的一组变量，可以安装包装器。任何能运行该包装器的人
都能使用这项授权。偶尔执行一次时，请先核对变量来源，再直接调用真实程序。把示例路径换成
真实程序的绝对路径。

```bash
shine env explain GH_TOKEN
shine env explain GH_TOKEN_SECRET
shine env run --no-workspace --with GH_TOKEN -- /verified/path/to/gh pr list
```

**先检查版本兼容性。** 如果还要用 Shine 2.14.2 读取同一份用户配置，请暂缓安装或重绑。
旧版无法读取新规则，其他命令也可能失败。计划迁移时，先停用受影响的包装器，备份整个
Shine 运行时和相关项目配置。退回 2.x 前请[成套恢复安装](./upgrading.md#downgrade-to-shine-2)。

如果旧脚本使用 `shine env proxy install --project`，请先暂停脚本。直接删掉 `--project`
会改为用户级授权。`--source project` 只限制取值来源，任何能提供全部映射值的项目都可能符合条件。

**安装前先选择来源。** 首次安装或重绑旧规则时默认使用 `inherit`。对已绑定的规则，
省略 `--source` 会沿用原策略。对于已启用且通过验证的包装器，Shine 会合并检查最近项目的
`shine.config.toml` 和 `shine.env.toml`。同一个键及其 `_SECRET` 形式算一项输入。

| 项目输入 | `inherit` | `project` |
| --- | --- | --- |
| 未发现项目 | 使用完整的一组用户值 | 停止 |
| 提供全部映射键 | 使用项目值 | 使用项目值 |
| 只提供部分映射键 | 停止 | 停止 |
| 项目未提供任何映射键 | 使用完整的一组用户值，仍有旧项目 overlay 声明时停止 | 停止 |
| 查找项目失败或授权无效 | 停止 | 停止 |

项目仍声明 `presets_overlay_dir` 或 `presets_overlay_git` 时，不能回退到用户值。
选定来源后，如果值不全或解密失败，命令会停止。

例如，包装器需要 `GH_HOST` 和 `GH_TOKEN`，而项目只提供 `GH_HOST` 时，两种策略都不会补入个人令牌。
在选定的作用域内，`GH_TOKEN_SECRET` 优先于 `GH_TOKEN`。因此项目提供全部变量时，即使用户
有同名密文，也可以使用项目明文。单次运行的 `env run --with` 仍会跨作用域优先使用密文。

自动包装器无法提示你[核对身份路径](#升级后核对身份路径)。请先处理待确认的路径，再重试。
如果两个 hybrid 后端都可用，请在用户 `config.toml` 中用 `hybrid_decrypt_backend` 选定一个。

在准备运行命令的目录中执行 `shine env proxy list`。标为 `rebind required` 的旧包装器即使
已经启用，也会在启动程序前停止。安装或重绑时，请核对 PATH 找到的真实程序，并重新指定
**全部映射**。映射的目标不能是 `SHINE_CONFIG_DIR` 或 `SHINE_PRESETS`，包括通过别名指定的目标。
在 Windows 上，大小写不同的同名变量也受此限制。以下示例要求项目同时提供两个变量。

```bash
shine env proxy install gh --with GH_TOKEN --with GH_HOST --source project --expect-target /verified/path/to/gh
shine env proxy list
```

`--expect-target` 仅核对 PATH 实际找到的绝对路径，包括原始程序名。请传入实际路径，不要照抄
确认提示中的转义形式。非交互重绑必须提供该选项。省略时，重绑需要在终端确认。
每个变量各用一次 `--with KEY` 或 `--with KEY=ALIAS`。在 PATH 中把运行时的 `bin` 目录排在
真实程序所在目录之前。

新包装器默认启用。重绑会保留用户停用状态。查询显示规则和安装记录，不解密，
也不检查所有变量是否齐全。如果旧版只为某个项目安装了包装器，离开该项目后可能会看到
`pass-through, no user rule`，表示包装器只转发命令，不注入变量。

用 `shine env proxy disable gh` 在用户范围内停用注入，用 `shine env proxy enable gh`
重新启用已经验证的规则。子进程仍可能继承 Shell 中的变量。早期包装器可能没有记录
运行时路径。如果停用后 `list` 仍显示 `blocked`，请先重绑这类包装器再使用透传，
或将其卸载。

如果看到 `recursive proxy dependency`，请检查准备映射值时是否再次调用了正在等待
取值的 Git、GPG 或 age 包装器。例如，Git 包装器需要调用 Git 验证托管 overlay 时，
可运行 `shine env proxy disable git`，等解除循环依赖后再启用。也可以调整 PATH，
让原始 Git 程序排在包装器之前，直接绕过该包装器。

对于已绑定的规则，`shine env proxy disable gh --project` 会把命令加入当前项目的
`[proxy].disable`。`shine env proxy enable gh --project` 只移除这一项，不能重新启用
用户已停用的规则，也不能清除旧项目停用项。旧版包装器需要单独保持停用。
`shine env proxy uninstall gh` 移除包装器和用户规则，保留项目限制。

要把旧项目规则转入 `[proxy].disable` 并让命令继续保持停用，请先按上文备份，并确认
**使用该项目的所有机器都已停用 Shine 2.x**。旧版会忽略新列表。在项目目录中预演，
核对全部改动后，选择同一运行时执行迁移。

```bash
shine state migrate --convert-project-disables --dry-run
shine state migrate --convert-project-disables
shine env proxy list
```

只有停用规则明确且唯一，用户授权绑定、目标程序和包装器均可核实时才会转换。
转换不会授予访问权限。请逐项检查保留的规则，包括别名映射和重复项。
如果凭据原来由项目 overlay 提供，请先在项目中补齐所需值，再使用包装器。

如果安装中断或授权失配已导致包装器无法运行，`disable` 也可能失败。请停止使用该包装器，
按上述范围备份现状，然后直接重绑或卸载。

如果 `list` 提示规则重名，请先备份文件，再分别检查用户的 `config.toml` 和最近项目的
`shine.config.toml`。同一命令的用户规则和项目限制各自最多保留一条。
Windows 上仅大小写不同的名称也算重名。重装或卸载都无法消除重复的用户规则。

如果命令应保持停用，请保留停用项。如果项目用两种格式停用了同一命令，且你仍在使用
Shine 2.14.2，请保留 `enabled = false` 的 `[[env_proxy]]` 条目，确保命令名与包装器中的
拼写完全一致，包括大小写。只从 `[proxy].disable` 中移除该命令。Shine 2.14.2 会忽略这个
列表，仅保留列表可能让旧版重新注入用户凭据。改完后在项目中再次运行 `shine env proxy list` 核对。

如果卸载或重装时提示包装器冲突，请检查当前 Shine 运行时的 `bin` 目录。如果它是符号链接或
Windows 目录联接，请恢复原来的目录，不要移动链接目标中的文件。Windows 上要一起检查
`gh`、`gh.cmd` 和 `gh.ps1`。Shine 会在改动前核对所有现存包装器的归属。
先备份本地修改，查明冲突文件属于哪个程序，再决定是否将它移到别处。解决冲突后，重新卸载即可清理
剩余的受管文件和安装记录。

如果 Shine 提示 `proxy rollback incomplete`，可能仍有部分改动未恢复。请先备份提示中列出的文件，
用 `shine env proxy list` 核对规则和实际包装器，再决定是否重试。已归其他程序所有的文件请保留在原处。
在 Windows 上，请妥善保管提示中列出的备份和暂存文件，避免他人读取。备份可能包含原配置，
暂存文件也可能保留原文件中的其他数据。

## 向远端命令提供变量与密钥

通过 `shine ssh` 运行远端命令时，根据远端需要看到明文的范围选择方式：

| 目标 | 本机命令 | 明文可见范围 |
| --- | --- | --- |
| 转发普通变量 | `shine ssh --with API_URL dev` | 远端登录 shell 或指定命令 |
| 解密并直接转发一个密钥 | `shine ssh --with-secret API_TOKEN dev` | 远端登录 shell 或指定命令 |
| 由远端子命令按需请求本机解密 | `shine ssh --secret-broker ... dev` | 仅获准启动的远端子进程 |

直接转发密钥适合可信远端上的临时操作，但远端登录 Shell 和同账号进程可能读取明文。若解密私钥
必须保留在本机，而且只有指定远端子进程应接收明文，请使用 SSH Secret Broker；远端管理员或
同账号进程仍可能检查该子进程。

通过 Broker 直接请求密钥前，请确认发起端支持[本机 Broker 交互](./ssh-transfer.md#broker-client)。
设置命令、本机策略、登记流程和完整安全边界见
[SSH 会话、文件传输与远程密钥授权](./ssh-transfer.md#按需向远端命令提供密钥)。

## 使用 GPG 加密值

请安装所选加密后端（`gpg` 或 `age`）及其所需的身份插件。

先确认本机的 `gpg` 可以使用对应公钥；私钥保存在 YubiKey 时，可参考
[在 macOS 和 Windows 使用 YubiKey OpenPGP](https://blog.biulight.top/timeline/knowledge/yubikey-openpgp)完成接入。然后在
`~/.shine/config.toml` 中指定默认接收者（可同时加密给多把 GPG 公钥）：

```toml
gpg_recipients = ["user@example.com", "team-backup@example.com"]
```

要加密并核对用户层已有的明文变量，请在项目目录外执行以下命令。

```bash
shine env secret encrypt --from MY_TOKEN --set MY_TOKEN_SECRET
shine env secret decrypt MY_TOKEN_SECRET
```

加密只需要接收者公钥；解密需要对应私钥。如果私钥保存在 YubiKey 中，请连接它并按提示输入
PIN 或触摸设备。`decrypt` 会输出明文，只应在安全终端中执行。加密不会删除原来的明文变量，
不再需要时请显式删除。

要把旧版 `gpg_key_id` 或工作区中的 `[env.encryption].recipient` 转为 `gpg_recipients`，
先用 `shine state migrate --dry-run` 预览，再去掉 `--dry-run` 执行。
如果之前用 `--workspace <FILE>` 指定了工作区，请在这两次迁移命令中传入同一选项。

需要导出到当前 shell 时：

按需选择保留原变量名或重命名：

```bash
export_code="$(shine env secret export MY_TOKEN)" && eval "$export_code"
export_code="$(shine env secret export MY_TOKEN --as API_TOKEN)" && eval "$export_code"
```

在 PowerShell 中，仅在导出成功后执行生成的代码：

```powershell
$exportCode = shine env secret export MY_TOKEN --as API_TOKEN
if ($LASTEXITCODE -eq 0) { Invoke-Expression $exportCode }
```

也可按需使用封装此操作的 [Shell 小工具](../built-in-presets/utils.md#export-a-value)。
导出的值会留在当前 Shell 中；只有一个命令需要时，优先使用[单次注入](#只向一个命令提供变量)。
含 NUL 的值不能导出为环境变量。

## 使用 age identity

使用 age 可将项目密钥加密给一个或多个接收者（recipient）。已有 GPG 密文仍可读取，无需转换。

先安装 age 1.3 或更高版本，确认 `age` 和 `age-keygen` 都在 `PATH` 中。
生成一个普通软件 identity，并记录输出中的 recipient：

```bash
shine env secret identity init
shine env secret identity list
```

软件身份默认写入所选用户配置目录（通常是 `~/.shine`）下的 `age/identity.txt`。
`--output` 的相对路径从当前目录算起。使用自定义文件时，请将其 UTF-8 绝对路径写入用户
`config.toml` 的 `age_identity` 或 `age_identities`。显式指定的文件缺失时不会回退到默认文件。

替换已有身份需要 `--force`。若仍需用旧身份解密历史数据，请先妥善备份。
Unix 身份文件仅允许所有者访问。

### 升级后核对身份路径

`config.toml` 中的相对身份路径以该文件所在目录为基准。例如，使用 `--config-dir /work/shine`
时，`age/identity.txt` 在任何项目中都指向 `/work/shine/age/identity.txt`。
Shine 不会尝试当前目录中的同名文件。
在 Windows 上，请将 `D:secret` 这样的驱动器相对路径或 `\secret` 这样缺少盘符的路径
改成完整路径，例如 `D:/keys/identity.txt`。

如果身份路径是相对路径，列出身份或解密前请核对终端显示的路径。若旧项目设置会改变身份选择，
或 Shine 无法确认新旧选择一致（包括项目显式设置空列表），age 和混合解密前也需要核对。
Shine 只使用列出的用户身份，确认仅对本次调用有效。若有路径不符合预期，请拒绝并核对文件后再试。

需要确认时，非交互命令会停止，自动代理也会直接停止。要在无人值守时运行，请在用户配置中填写绝对路径，
用 `shine env secret identity list` 核实身份，再从项目的 `shine.config.toml` 移除过时的
`age_identity` 和 `age_identities`。

### 验证恢复接收者 {#test-age-recipients}

在单独的测试工作区中，将 `[env.encryption]` 的 `backend` 设为 `"age"`，并在
`age_recipients` 中列出准备一起使用的全部接收者。在环境源文件的 `[secret]` 中填入一个
无敏感信息的测试字符串，运行 `shine env secret seal`。只用 `[plain]` 无法验证加密。
确认无需原设备及其插件，只用恢复身份就能从新密文中读回原值。

例如，`age-keygen` 1.4.0 默认生成的接收者可能以 `age1pq...` 开头。
它与经典的 `age1tag...` 接收者一起使用时，可能报 `incompatible recipients`。
封存失败后，先检查源文件中是否还有明文，确认安全后再共享或提交。
保留原有身份，另行测试兼容的组合。

### 在 macOS 上使用 Touch ID

如果希望解密时需要本机用户授权，请使用配备 Secure Enclave 的 Mac，并先核对插件版本的系统要求。
[Homebrew 提供的 `age-plugin-se`](https://formulae.brew.sh/formula/age-plugin-se)
0.3.0 要求 macOS 26 或更高版本。在符合条件的 Mac 上安装这两个工具：

```bash
brew install age age-plugin-se
```

不要再执行上面的普通 identity 初始化，而是运行 Touch ID 形式，然后记录它的 recipient：

```bash
shine env secret identity init --touch-id
shine env secret identity list
```

保存真实密钥前，请[加入恢复接收者并封存测试值](#test-age-recipients)。
先在日常使用的终端里只用 Touch ID 身份解密，再只用恢复身份解密同一份密文，
确认不依赖原 Mac 或插件也能恢复。两次都应读回原值。

`--touch-id` 只适用于 macOS。用这个身份解密需要原来 Mac 的 Secure Enclave，并按所选访问策略授权，
默认使用 Touch ID。即使 identity 文件被复制到另一台机器，通常也不能直接解密。看到意外的授权提示时，
应取消授权并检查触发它的命令。如果 AI Agent 可以在本机运行命令，请继续阅读
[在 AI Agent 参与开发时保护环境密钥](./agent-secret-safety.md#touch-id-改善什么)，了解这种方式的安全边界。

新建 Touch ID identity 会输出 `age1tag...` recipient。age 1.3 可以在 macOS、Linux 或
Windows 上直接向这个公开 recipient 加密，无需在加密端安装 `age-plugin-se`。
只有使用 Touch ID 身份解密时才需要该插件和原来的 Mac。已经知道这个 tagged recipient 的人
可以判断某份密文是否发给它。

如需在本机所有项目中使用同一默认后端和 recipient，将它们写入 `~/.shine/config.toml`：

```toml
secret_backend = "age"
age_recipients = ["age1tag1qexample...", "age1qteammate..."]
age_identity = "~/.shine/age/identity.txt"
age_identities = ["C:/Users/<user>/AppData/Local/age-plugin-phone/identity-....txt"]
```

`age_identity` 指定一个身份，`age_identities` 可添加更多身份，包括硬件保护的身份。
这些文件应保存在需要解密的设备上。

如果 recipient 是某个项目团队共享的名单，应将它写入项目根目录的
`shine.workspace.toml` 的 `[env.encryption]`；这样可以随项目提交，而不会影响本机的其他
项目。该配置会优先于全局默认值，完整格式见下文“使用分层项目环境”。不要将私有
`age_identity` 提交到仓库。

也可以只在单次命令中选择后端和 recipient：

```bash
shine env secret encrypt --backend age -r age1tag1qexample... -r age1qteammate... --from MY_TOKEN
shine env secret seal --backend age -r age1tag1qexample... -r age1qteammate...
```

`-r/--recipient` 对 GPG 和 age 都可以重复使用。

旧版 Secure Enclave identity 可能使用 `age1se...` recipient，导致仅执行加密的电脑也必须
安装 `age-plugin-se`。在 workspace 所在项目中预览并应用公开 recipient 转换：

| 操作 | 命令 |
| --- | --- |
| 预览旧状态迁移 | `shine state migrate --dry-run` |
| 审阅预览后应用迁移 | `shine state migrate` |

迁移将配置中的 `age1se...` 转为等价的 `age1tag...`，不会解密密钥。
迁移后请重新封存，以使用新 recipient。已有密文保持不变，仍可解密。

### 为已有 workspace 密钥添加接收者

仅修改 `age_recipients` 不会更新已有密文。先[验证新组合](#test-age-recipients)，
再把新成员的公开接收者追加到 `shine.workspace.toml` 中，保留原有接收者。

```toml
[env.encryption]
backend = "age"
age_recipients = ["age1existing...", "age1newmember...", "age1backup..."]
```

将所有占位符替换为实际 recipient，然后在本机 identity 仍能解密旧 payload 的设备上运行：

```bash
shine env secret seal
```

`seal` 会解密旧 payload，再按当前完整接收者名单重新加密。即使 `[secret]` 中所有项都是
`true`，也会保留原值并重新加密；保持这些项为 `true` 即可，无需导出明文或重新输入值。
新增成员只需提供公开 recipient，不需要提供私有 identity。解密旧 payload 时，仍可能
要求 Touch ID、手机授权或对应 identity 的其他确认。

不指定文件时，`seal` 会处理 workspace 在已配置的各个 mode（包括 `default_mode`）下
引用的已存在源文件。使用 `shine env secret seal <FILE>` 可只处理一个源文件。如果封存
因错误中止，部分文件可能已更新；应解决报告的错误并重新运行，再共享结果。

将更新后的 workspace 配置和重新封存的共享源文件一起提交。名单中的每个接收者都能
独立解密新密文；请新成员在自己的设备上验证访问。新接收者无法解密 Git 历史中的旧密文。
同样，移除接收者并重新封存也不会撤销其对历史密文的访问，或轮换上游服务中的真实凭据；
必要时应在上游服务中轮换已泄露的凭据。

### 在 Windows 和 macOS 上实验手机授权 {#在-windows-上实验手机授权}

:::caution 实验性功能（Beta）
[`age-plugin-phone`](https://github.com/biulight/age-plugin-phone) 集成仍属实验功能，
只用于合成或可丢弃数据，不用于真实或生产密钥。请保留[独立验证过的恢复接收者](#test-age-recipients)。
恢复路径不能依赖同一部手机、同一台电脑或同一份插件状态。
:::

<details>
<summary>展开查看手机配对、tagged 接收者与解密配置步骤</summary>

安装 age 1.3+，以及版本匹配且支持 tagged 接收者的桌面插件和手机应用。硬件要求、
支持的传输方式、安装与恢复步骤以插件的
[Windows 快速入门](https://github.com/biulight/age-plugin-phone/blob/main/docs/windows-beta-quickstart.md)或
[macOS 快速入门](https://github.com/biulight/age-plugin-phone/blob/main/docs/macos-quickstart.md)为准。
不要把私有测试签名根证书导入系统信任库。

通过 Wi-Fi 配对时，先在手机应用中打开 **Pair · Wi-Fi**，再运行：

```powershell
shine env secret identity init --phone --label "Work laptop" --transport auto
```

`auto` 先查找 Wi-Fi 手机；没有响应时，Windows 会选择 Developer USB/ADB，macOS 会选择 QR。
本指南只覆盖 Wi-Fi 和 Android ADB。请保持手机 Wi-Fi 监听就绪，或显式选择 ADB；
使用 tagged 接收者时不要通过 QR 回退方式完成配对。USB 配对的顺序相反：先启动桌面命令，等它提示连接手机，
再在手机选择 **Pair · USB**：

```sh
shine env secret identity init --phone --label "Work Mac" --transport adb --adb-serial SERIAL
```

连接多台 ADB 设备时用 `--adb-serial` 指定一台。若提示设备不唯一或发现失败，请解决后再试。
配对中断时，按插件文档使用 `setup --resume` 或 `setup --cleanup`，不要另起一次配对代替恢复。

指纹确认成功后，Shine 将身份路径加入用户的全局 `age_identities`。配对和 `shine env secret identity list`
使用用户设置。

若配对成功后 Shine 无法重新读取或保存配置，配对仍然有效，无需重新配对。
打开最新的用户 `config.toml`，保留所有已有身份。若之前依赖隐式默认身份 `age/identity.txt`，
先把它的绝对路径列在首位。若顶层 `age_identities` 数组中还没有手机身份路径，
将 Shine 输出的路径连同引号一起追加到数组中，再运行 `shine env secret identity list` 核对接收者。

该命令不会修改 `secret_backend` 或添加接收者。将输出的接收者和验证过的恢复接收者
加入项目的 `shine.workspace.toml`：

```toml
[env.encryption]
backend = "age"
age_recipients = ["age1tag...", "age1..."]
```

默认 tagged 接收者允许其他电脑仅用 age 1.3+ 加密，无需手机插件，也不会触发手机提示。
解密仍需要插件、匹配的手机应用和新的手机生物验证。知道 tagged 接收者的人可以判断密文是否
发给它。如需插件的 `age1phone...` 格式，使用
`shine env secret identity init --phone --recipient-type phone`；该格式也要求每台加密电脑安装插件。

已有配对无需重建。先确认桌面插件与手机应用支持 tag，再导出公开 tagged 接收者：

```powershell
age-plugin-phone recipients -i <IDENTITY_STUB> --recipient-type tag
```

替换配置中对应的接收者，保留恢复接收者，再[重新封存工作区密钥](#为已有-workspace-密钥添加接收者)。
仅导出接收者不会更新已有密文；`shine state migrate` 不转换手机接收者。
重新封存可能需要手机授权，也不会撤销对历史密文的访问。

后续通过 Wi-Fi 解密时，启用 **Wi-Fi auto-listen** 并保持手机应用在前台。需要插件提示时设置
`AGE_PLUGIN_PHONE_MESSAGES=1`。若配置多个手机身份后解密失败，检查插件更新，或临时只选择
匹配的身份；保留原配对与恢复状态。

如果 AI Agent 能在本机执行命令，使用前请阅读
[在 AI Agent 参与开发时保护环境密钥](./agent-secret-safety.md)。

</details>

## 使用分层项目环境

在项目根目录创建 `shine.workspace.toml`，声明可用 mode、按顺序合并的文件和项目共享的
GPG recipient：

```toml
version = 2

[env]
modes = ["development", "production"]
default_mode = "development"
files = [
  ".env.shine.toml",
  ".env.local.shine.toml",
  ".env.{mode}.shine.toml",
  ".env.{mode}.local.shine.toml",
]

[env.encryption]
gpg_recipients = ["user@example.com", "team-backup@example.com"]
# 团队使用 age 时，取消以下两行注释，并填入每位成员的 recipient
# backend = "age"
# age_recipients = ["age1tag1qexample...", "age1qteammate..."]
```

后面的环境文件覆盖前面的文件。`{mode}` 会替换为 `--mode` 指定的值；省略 `--mode`
时使用 `default_mode`。环境源文件可以同时包含明文值和待封存的 secret：

```toml
version = 1

[plain]
VITE_APP_NAME = "Example App"

[secret]
DATABASE_URL = false
API_TOKEN = false
```

`false` 会在封存时提示输入值。Shine 加密后会将该项改为 `true`，并自动保存密文；无需手写
`[payload]`。已有的 `true` 项会在再次封存时保留原值。也可把待封存的值写成字符串，
但它在封存前仍是明文，不能提交到仓库。

封存待处理的 secret，再用合并后的环境启动命令：

```bash
shine env secret seal
shine env run --mode production -- bun run build
```

`seal` 默认处理 workspace 引用的环境文件。可用 `shine env secret seal <FILE>` 只处理一个文件，
或通过 `--workspace <FILE>` 指定其他工作区。单独封存文件时仍使用指定或自动发现的工作区加密设置。
没有工作区时，Shine 从该文件所在目录向上查找最近的 `shine.config.toml`，缺少的设置由用户配置补齐。
使用 GPG 或 age 时，可用 `-r/--recipient` 临时覆盖本次命令的接收者名单。

默认情况下，当前进程已经存在的环境变量优先于 workspace。设置
`env.override_process_env = true` 后改由 workspace 值覆盖；显式 `--with` 始终具有最高
优先级。

个人覆盖文件应加入 `.gitignore`：

```gitignore
.env.local.shine.toml
.env.*.local.shine.toml
```

不要提交含有尚未封存字符串的环境文件。提交前请检查 `[secret]` 项，确认它们都已变为
`true`。

环境文件结构和覆盖顺序见[配置参考](../reference/configuration.md)。

## 从 dotenv 初始化工作区

已有 Vite 风格的 `.env` 文件时，可在项目根目录生成 Shine workspace 和对应的 TOML 环境源。
导入前先列出全部敏感键，并为每个键添加 `--secret`。未标记的值会进入 `[plain]`；
标记的值会进入 `[secret]`，但在封存前仍是明文。

下面以 `DATABASE_URL` 为敏感键。请替换为实际键名；只有全部导入值都不敏感时，才省略 `--secret`：

| 操作 | 命令 |
| --- | --- |
| 预览导入 dotenv 文件 | `shine env workspace init --from-dotenv --secret DATABASE_URL --dry-run` |
| 执行已审阅的导入 | `shine env workspace init --from-dotenv --secret DATABASE_URL` |

它读取 `.env`、`.env.local`、`.env.<mode>` 与 `.env.<mode>.local`，自动发现 mode，并保持该覆盖顺序。
只导入指定 mode 时，在预览和导入命令中都添加 `--mode`，可重复使用，
例如 `--mode development --mode production`。文件名与 `--mode` 参数中的模式名大小写应一致。
默认保留已有文件，确认要覆盖时才添加 `--force`。

导入后，检查生成的环境源是否仍有敏感值落在 `[plain]` 中。
按[使用分层项目环境](#使用分层项目环境)在 `shine.workspace.toml` 中配置加密后端和 recipient，再封存：

```bash
shine env secret seal
```

Unix 上，生成的工作区与环境源文件仅允许所有者访问。不要提交尚未封存的密钥。
原 dotenv 文件保持不变，其中的凭据仍是明文；即使 Shine 环境源已经封存，也要继续妥善保管这些原文件。

导入前请先展开变量引用。Shine 会拒绝含 `$` 的值、带转义的双引号值和跨行引号值。
如需保留字面量 `$`，请直接编辑 Shine 环境源。值中含有 `#` 时请加引号，避免后面的内容被当作注释。

## 将工作区导出为 dotenv {#将-workspace-导出为-dotenv}

为要导出的模式单独指定输出文件。默认只导出工作区中最终生效的 `[plain]` 值，
跳过被密钥覆盖的同名值，也不包含当前进程的环境变量或 `--with` 指定的值。

```bash
shine env workspace export \
  --format dotenv \
  --mode production \
  --output .env.production.local
```

- 只有目标工具需要密钥时才加 `--include-secrets`。**输出文件会包含明文密钥**，请将其排除在版本控制之外并限制访问权限。
- 用 `--dry-run` 确认输出路径和非敏感变量的数量，不会解密或写入文件。
- 只有确定要覆盖已有输出文件时才加 `--force`。

请用目标工具验证导出的文件。遇到无法导出的值时，可使用 `shine env run`，或为目标工具单独准备文件。

如果准备停用 Shine，请先验证所有需要的模式，再移除 `shine env run` 包装、归档工作区和源文件。导出会保留这些文件。

## 与 GPG 和 age 用户共享密钥 {#让-gpg-与-age-成员共享一份-payload}

请先确认所有需要读取密钥的设备（包括运行 SSH Secret Broker 的电脑）都使用支持 `hybrid:` 密文的 Shine。
封存需要 GnuPG 2.2–2.5 和 age 1.3+，读取时只需安装所选后端。

在 `shine.workspace.toml` 中用团队成员的公钥填写两组接收者。

```toml
[env.encryption]
backend = "hybrid"
gpg_recipients = ["<full 40-hex primary fingerprint>"]
age_recipients = ["age1..."]
```

在能够解密已有密钥、并已安装两种加密工具的电脑上运行
`shine env secret seal --workspace shine.workspace.toml`。之后任一接收者组都可独立解密共享密钥。
GPG 接收者须使用完整主密钥指纹，不接受组名或不完整名称，也不会加入本机 GPG 设置中隐含的接收者。

每次使用仍须遵循所选后端的授权要求。解密失败或取消时，命令会停止，不会改用另一后端。

可在选定的 `shine.workspace.toml` 旁创建个人配置 `shine.config.local.toml`，
使用 `--workspace` 时也以该工作区所在目录为准：

```toml
hybrid_decrypt_backend = "age"
```

值可以是 `gpg` 或 `age`。将 `/shine.config.local.toml` 加入项目的 `.gitignore`。
本机运行、封存和导出命令使用此设置；未设置时使用全局偏好，或提示选择可用后端。
能够修改该文件的程序也能改变所用授权方式。SSH broker 请求使用实际解密机器自己的选择。

封存只接受普通源文件，拒绝符号链接；Unix 上也拒绝具有多个硬链接的文件。
封存期间（包括等待硬件授权时），请勿编辑工作区文件或源文件，也不要删除 `.shine-seal.lock`。
封存失败时，部分文件可能已更新，其他文件中可能仍有明文。重试或提交前请检查提示的文件。

## 临时密钥文件 {#workspace-secret-files}

启用临时密钥文件前，请将所有读取同一工作区的客户端升级到 Shine 2.5 或更高版本。

使用 workspace version 3，可将签名 keystore、密码文件和服务凭据加密后保存在 Git 中。
按用途为文件分组：`source` 是密文文件，`target` 是普通工具读取解密内容的位置。
使用 `--file-group` 选择一个或多个组。

将接收者占位符替换为实际公钥，解密身份保存在仓库外：

```toml
version = 3

[env]
default_mode = "staging"
modes = ["staging", "production"]

[env.encryption]
backend = "age"
age_recipients = ["<actual age recipient>"]

[[file_groups.android-signing.files]]
source = ".secrets/{mode}/release.jks.enc"
target = ".android-signing/release.jks"

[[file_groups.android-signing.files]]
source = ".secrets/{mode}/signing.properties.enc"
target = ".android-signing/signing.properties"

[[file_groups.service-account.files]]
source = ".secrets/{mode}/service-account.json.enc"
target = "app/.credentials/service-account.json"
```

路径相对 workspace 所在目录解析。`{mode}` 使用 `--mode` 指定的值，省略时使用
`env.default_mode`；所选环境必须已在工作区中声明。缺失文件会停止操作，不会回退到其他环境。
如果工作区只有文件组、没有 `env.files`，运行 `env run` 时必须显式选择 `--file-group`。

### 准备并封存文件

在 Git 仓库中，先将所有明文目标加入 `.gitignore`，例如 `.android-signing/` 和
`app/.credentials/`。目标必须在各自所属仓库（包括嵌套仓库）中未被跟踪且已被忽略。
Shine 不修改 `.gitignore`；遇到 Git 检查错误时，请解决后再继续。文件组也可用于 Git 仓库之外。

准备好明文目标文件后，先预览，再封存：

```bash
shine env secret seal --mode production --file-group android-signing --file-group service-account --dry-run
shine env secret seal --mode production --file-group android-signing --file-group service-account --remove-plaintext
```

封存会读取每个 `target`，按工作区加密设置写入对应密文 `source`。默认保留明文，只有添加
`--remove-plaintext` 才会删除。该选项需要可用的解密身份，并在删除前验证全部已写入密文；
删除前验证失败或取消时，原始明文全部保留。后续写入或删除中途失败可能留下部分结果，
重试前请检查报告的文件。文件组封存必须有明文目标，修改接收者时也一样。

### 使用临时文件运行命令

```bash
shine env run --mode production --file-group android-signing --file-group service-account -- pnpm android:build
```

Shine 在全部选中文件解密后才启动命令，并拒绝覆盖已有目标。命令结束或正常中断时，
Shine 尝试删除本次创建的文件；运行期间被替换的文件会保留并报告。请检查清理警告，
确认是否仍有明文残留。

不要启动需要在命令结束后继续使用这些文件的脱离后台任务，剩余受管子进程会被终止。
解密文件中的改动不会自动加密回仓库。

### 保留解密文件供其他工具使用

如果希望直接使用普通工具，而不必每次通过 Shine 启动，可导出选中文件组：

```bash
shine env workspace export --format files --mode production --file-group android-signing --file-group service-account --dry-run
shine env workspace export --format files --mode production --file-group android-signing --file-group service-account
```

`--mode` 必填。此操作向配置的目标路径导出文件，不导出环境变量；全部选中文件解密成功后
才开始写入。已有目标会保留，请先检查并移走后重试。`files` 格式没有 `--force`、`--output`
或 `--include-secrets` 选项。工作区配置和密文源保持不变。

导出成功后，文件会持续保留，直到你自行删除。`env run --file-group` 会拒绝这些已有目标，
不会接管清理。导出失败或中断时，Shine 尝试移除本次创建的文件和空目录，保留被替换的文件，
并报告可能残留的内容。重试前请检查这些警告，不要将明文提交到仓库。

### 限制与注意事项

- 明文文件仅允许当前用户访问；Windows 文件系统须支持这种私有权限。命令本身和拥有足够
  本机权限的其他进程仍可读取这些文件。
- 路径必须位于工作区内。链接、重叠映射和与工作区定义文件冲突的映射会被拒绝；每个密文源与
  明文目标都应使用独立路径。
- 单个明文文件最大为 16 MiB，单次总量为 64 MiB；密文文件分别限制为 32 MiB 和 128 MiB。
  这些密文应使用 Shine 读取，不是原生 `.age` 或 `.gpg` 文件。
- `--dry-run` 只检查配置和元数据，不读明文、不解密、不写入、不启动命令，也无法验证密文
  完整性或私钥可用性。
- 必须显式选择文件组。`--file-group` 不能与 `seal <FILE>` 同用，也不能与 `env run` 的
  `--no-workspace`、`--secret-broker` 同用。持久文件导出支持下文的 `--secret-broker`。
- 强制结束 Shine 或断电可能留下明文，重试前请检查目标。删除文件不代表安全擦除，移除
  接收者也不能撤销其对 Git 历史密文的访问。

### 通过 SSH broker 导出

为 `env workspace export --format files` 添加 `--secret-broker`，即可在启用了
`shine ssh --secret-broker` 的会话中请求本机授权和解密。该选项要求明确选择文件组，
并匹配文件策略，不适用于 dotenv 导出。未指定时，手动导出仍使用执行机器的后端。
参见 [SSH 文件授权](ssh-transfer.md#file-secret-broker)和
[App 自动密钥文件安装](app-presets.md#managed-secret-files)。

## Env 分层变更的人工升级与回退

从 2.3.x 或更早版本升级时，请按[升级与迁移](./upgrading.md#从-23x-或更早版本升级环境分层)检查变量优先级、
更新脚本并准备回退。
