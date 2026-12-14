# 更新日志

每个版本 Release 的正文由本文件对应段落自动填充，直接列出该版本的更新功能。

## v0.4.0

- 升级确认弹窗直接显示逐文件变更明细：`package.json: 1.4.0 → 2.0.0`。
- 升级完成后的结果通知和命令返回值同样列出每个文件的「路径: 旧版本 → 新版本」。
- 明细按每个文件的实际旧版本生成，多个文件版本不一致时也能如实展示。
- 新增预览与结果明细单测，`cargo test` 共 9 项通过。

## v0.3.0

- 升级选择新增「自定义版本号 (Custom)」，可输入 `2.0.0`、`2.1.0-beta.1` 等目标版本。
- 输入值按 `x.y` / `x.y.z`（可带后缀）校验，非法版本会中止且不会写回文件。
- 自定义值原样写入所有识别到的版本文件，不再自动保留旧后缀。
- 原有 `patch` / `minor` / `major` 规则保持不变。

## v0.2.0

- 在 OpenIdea 主工具栏右上角增加固定的「升级工程版本」入口（↑ 图标），位于设置齿轮左侧。
- 仍可通过 Find Action / 快捷键调用，命令行为不变。
- 插件 API 要求提升到 `^1.4` 以支持工具栏菜单与命令图标。

## v0.1.0

- 首个版本：插件从 oh-my-gitty 移植，支持一键批量升级当前工程中的版本文件。
- 识别 `package.json`、`Cargo.toml`、`src-tauri/Cargo.toml`、`pyproject.toml`、`pubspec.yaml`、`tauri.conf.json`、`src-tauri/tauri.conf.json`、`manifest.json`，以第一个识别到的文件作为主版本来源。
- 支持 `patch` / `minor` / `major` 三级升级，保留文件原有排版和版本后缀。
- 提供 `bump-version`（升级）与 `show-versions`（只读查看）两个命令。
- 通过 IDE 宿主读写当前工程文件，声明 `project.read` / `project.write` 能力。
