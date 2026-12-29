---
title: 图片工具
sidebar_position: 3
---

# 图片工具

`image-tools` 提供 JPEG、PNG、WebP 的批量压缩、缩放和格式转换，支持 **macOS、Linux 和 Windows**，保留原图。
压缩后的文件不保证更小。

## 安装与使用

需要在 `PATH` 中安装 Bun 1.3.14 或更高版本；Shine 不内置 Bun，无需另外安装图片处理库。

查看并安装类别（等价于 `shine install shell/image-tools`；写入前 Shine 会展示完整计划并默认选「否」）：

```bash
shine info shell/image-tools
shine shell install image-tools
```

只需要压缩时，可改为运行 `shine shell install image-tools/img-compress`。安装后打开新终端或重新加载
Shell 配置，按需选择操作：

| 操作 | 示例 |
| --- | --- |
| 压缩一个文件及目录中的图片 | `img-compress photo.jpg screenshots/` |
| 将宽度限制为 1280，并另存到指定目录 | `img-resize --width 1280 --output-dir ./resized photos/` |
| 以质量 75 转换为 WebP | `img-convert --format webp --quality 75 --output-dir ./webp hero.png gallery/` |

更新与卸载（例如 `shine shell uninstall image-tools --dry-run`）见[管理 Shell 预设](../guides/shell-presets.md)。

## 常用参数与默认值

| 参数 / 环境变量 | 适用命令 | 说明 |
| --- | --- | --- |
| `--quality <1-100>` / `IMAGE_QUALITY`（默认 `80`） | 全部 | 仅适用于 JPEG/WebP；PNG 使用固定压缩级别。 |
| `--width`、`--height` / `IMAGE_MAX_WIDTH`（`1920`）、`IMAGE_MAX_HEIGHT`（`1080`） | `img-resize` | 最大输出尺寸；已在尺寸范围内的图片会直接跳过，不生成新文件。 |
| `--format <jpg\|jpeg\|png\|webp>`（必填） | `img-convert` | 目标格式；已是目标格式的图片会直接跳过。 |
| `--output-dir <DIR>`、`--force` | 全部 | 将结果平铺输出到 `<DIR>`；`--force` 允许覆盖已有输出文件，但绝不会覆盖原图。 |

可用 `shine env set IMAGE_QUALITY 75 --global` 设置个人默认值，或在已有项目中用 `--project` 覆盖。
已安装命令在运行时读取这些[环境设置](../guides/environment.md#查看和设置变量)。

## 批处理行为与报错

每个命令都接受多个文件或目录输入。目录只扫描第一层的 JPEG、PNG、WebP，不会递归；空目录和直接传入的符号链接参数会作为失败项被拒绝（目录内的符号链接会被跳过）。未指定
`--output-dir` 时，结果保存在来源旁边，名称形如 `photo.compressed.jpg`、
`photo.resized.jpg` 或所选转换格式的扩展名。指定输出目录后，所有结果平铺到该目录；重复目标名会明确失败。

批处理遇到单项失败后会继续，并在存在任意失败时返回非零状态。前 20 条失败会显示在终端；超过
20 条时，完整列表还会写入 `--output-dir` 下唯一命名的 `image-tools-errors-*.log`，未指定输出目录
时则写入当前目录。

如果通过 overlay 或外部来源修改了脚本，需运行 `shine upgrade` 才会更新已安装的命令。
