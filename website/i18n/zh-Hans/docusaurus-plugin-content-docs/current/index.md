---
title: Shine
slug: /
sidebar_position: 1
description: 统一管理常用脚本工具和应用配置，让敏感信息加密保存、按需使用。
---

# Shine

**Shine 帮你统一管理常用脚本工具和应用配置，让敏感信息加密保存、按需使用。**

常用脚本工具和应用配置往往散落在不同位置，时间久了难维护，换一台电脑又要重新整理。
Shine 帮你集中管理这些内容，也能将密码、访问密钥等敏感信息加密保存，在运行指定程序时按需提供。

[![Shine 功能概览：选择、预览和安装日常脚本工具与应用配置；加密保存敏感信息，运行时解密并交给程序；AI 辅助开发时减少项目中的明文密钥。临时文件结束后尝试清理，程序仍能读取获得的密钥。](/img/shine-overview-zh-Hans.webp)](/img/shine-overview-zh-Hans.webp)

**初次使用？** 先[安装 Shine](./installation.md)，再跟随[快速开始](./quick-start.md)体验，或直接浏览[内置预设](./built-in-presets/index.md)。升级已有安装请见[升级与迁移](./guides/upgrading.md)（1.x 用户请先看[从 Shine 1.x 升级](./guides/upgrade-to-2.md)）。

```bash
shine list --available                      # 查看可直接使用的内置预设
shine shell install utils                   # 预览变更并安装日常终端命令
shine env run --with API_KEY -- my-command  # 仅在运行单次命令时解密并注入密钥
```

## 日常脚本工具与配置

**无需自己编写脚本，也能直接使用已有预设。** **预设**（Preset）将工具脚本、应用配置和安装规则打包在一起，
让你在不同电脑上都能安全预览、安装、更新或卸载。Shine 在终端中使用；预设依赖的应用或运行环境需另行安装。

- **[Shell 预设](./guides/shell-presets.md)：** 将常用脚本（如图片压缩、代理开关、剪贴板工具）安装为日常终端命令。
- **[应用预设](./guides/app-presets.md)：** 管理 Ghostty、Surge、Clash Verge Rev 等应用的配置。替换你原本已有的配置文件前会先备份；默认保留你手动改过的文件供检查；卸载确认安全后再恢复备份。
- **变更前可预览、中断可恢复：** 安装、更新或卸载前都会列出预计改动，等你确认后再执行；支持恢复的操作中断后会给出逐步指引。

## 敏感信息按需使用

配置好加密后，Shine 会将密码、API 密钥和敏感文件以密文保存，只在运行指定程序时临时解密提供，
减少明文长期留在项目目录或整个终端会话中的风险。

对于必须读取磁盘文件的程序，Shine 可按需提供[临时解密副本](./guides/secrets-and-workspaces.md#workspace-secret-files)，
不会覆盖已有文件，并在命令结束时尝试清理。临时文件在使用期间仍是明文（异常中断后也可能残留，需按警告清理），
请只将敏感信息提供给可信程序。

## 让 AI 辅助写代码，减少项目里的明文密钥

完成加密并移除或迁走原始明文 `.env` 后，AI 工具读取项目文件时看到的是密文而非原始密钥。
注意 `.gitignore` 不会阻止 AI 读取本地文件，私钥与解密权限也需要单独保护。

Shine 用于减少项目中的明文暴露，但本身不是沙箱：任何有权调用解密或运行带注入密钥程序的工具（或 AI），
仍能读取其收到的明文。具体配置和权限边界见[在 AI 辅助开发中保护密钥](./guides/agent-secret-safety.md)。

## 按需要进一步使用

- **环境变量与命令包装器：** 用 `shine env` 管理环境变量、为单次命令注入值，或为常用命令设置透明包装（启用后会作用于该命令的所有子命令）。详见[管理环境变量与命令包装器](./guides/environment.md)。
- **项目环境与加密：** 用 `shine.workspace.toml` 声明开发、生产等分层环境和 GPG/age 加密接收者。加密后可提交配置与密文，不要提交私钥、明文密钥和个人覆盖文件。详见[加密密钥与项目工作区](./guides/secrets-and-workspaces.md#使用分层项目环境)。
- **敏感文件组：** 按用途整理签名证书或服务账号文件，分别指定密文位置与临时解密路径。详见[临时密钥文件](./guides/secrets-and-workspaces.md#workspace-secret-files)。
- **自定义预设：** 用 overlay 微调内置预设（[用 Overlay 自定义预设](./guides/custom-presets.md)），或整理个人脚本与配置复用分享（[编写与发布预设](./guides/author-presets.md)）。使用外部预设前需先审阅代码并通过 Shine 授权。
- **常用任务与远程操作：** [保存重复命令](./guides/tasks-and-serve.md)，或通过 [SSH](./guides/ssh-transfer.md) 传输文件并通过 [SSH 密钥授权](./guides/ssh-secret-broker.md)向远端按需提供密钥。
- **系统初始化与外观：** [初始化系统常用开发工具](./guides/system-init.md)，或[同步终端主题](./guides/terminal-theme-sync.md)。Shine 不负责管理第三方工具版本。

## 下一步

- 刚接触 Shine？先[安装 Shine](./installation.md)，再跟随[快速开始](./quick-start.md)。
- 想直接挑现成工具和配置？浏览[内置预设](./built-in-presets/index.md)。
- 想管理项目加密密钥？从[加密密钥与项目工作区](./guides/secrets-and-workspaces.md)开始。
- 遇到问题或查阅具体参数？看[故障排查](./troubleshooting.md)或[命令参考](./reference/commands.md)。
