# 工程版本升级（kubbo.version-bump）

一个 OpenIdea 插件：一键批量升级当前工程中识别到的版本文件。功能移植自 [oh-my-gitty](https://github.com/AceyKubbo/oh-my-gitty) 的「升级版本」能力，只替换版本号字面量，完整保留文件原有排版与后缀。

## 功能

- **查看版本文件**：列出当前工程中识别到的版本文件、格式与当前版本。
- **升级工程版本**：选择 `patch` / `minor` / `major`，把所有识别到的版本文件统一升级到新版本。

识别的文件（按优先级排序，第一个作为「主版本」来源）：

| 文件 | 格式 |
| --- | --- |
| `package.json` | JSON |
| `Cargo.toml` | TOML |
| `src-tauri/Cargo.toml` | TOML |
| `pyproject.toml` | TOML |
| `pubspec.yaml` | YAML |
| `tauri.conf.json` | JSON |
| `src-tauri/tauri.conf.json` | JSON |
| `manifest.json` | JSON |

版本号支持 `major.minor[.patch][suffix]`，至少两段数字；`+42`、`-beta.1` 这类后缀原样保留。升级规则：

- `major` → `(major+1).0.0`
- `minor` → `major.(minor+1).0`
- `patch` → `major.minor.(patch+1)`

JSON 扫描会跳过 `manifest_version` 之类的键；TOML/YAML 扫描会跳过注释、章节名和 `version_code` 之类的键。

## 命令

| 命令 ID | 标题 | 能力 |
| --- | --- | --- |
| `bump-version` | 工程版本升级: 升级工程版本 | 选级别 → 确认 → 批量写回 |
| `show-versions` | 工程版本升级: 查看版本文件 | 只读列出识别结果 |

通过 **Find Action**（`Shift+Shift`）搜索命令标题即可调用，也可绑定到快捷键。

## 构建与测试

```sh
cargo test                 # 纯逻辑 + Mock 宿主集成测试
openidea-plugin build      # 产出 dist/plugin.wasm 并执行 check
```

CLI 安装：

```sh
cargo install --locked --git https://github.com/l0ng-ai/openidea ide-host --bin openidea-plugin
rustup target add wasm32-wasip2
```

构建产物 `dist/plugin.wasm`，本地可在 **Settings › Plugins** 中选择插件目录点 **Reload from disk**；也可 `openidea-plugin pack` 打包成 `.oiplugin` 后用 **Install Plugin from Disk…** 安装。

## 自动打包（GitHub Actions）

`.github/workflows/package.yml` 会在以下情况自动构建并产出 `.oiplugin`：

- 推送到 `main` 分支：构建产物作为 Actions artifact 上传（保留 30 天，可在 Actions 运行页下载）。
- 推送 `v*` 标签：除上传 artifact 外，还会把 `.oiplugin` 附加/更新到对应 GitHub Release，方便直接安装。
- 手动触发：在 Actions 页点击 **Run workflow**。

发布新版本示例：

```sh
git tag v0.1.1
git push origin v0.1.1
```

工作流固定使用与 SDK 相同的 OpenIdea CLI 版本（`v0.1.60`），依次执行 `openidea-plugin build` → `openidea-plugin pack .` → `openidea-plugin check`。

## 项目结构

```
plugin.toml          # 清单：id / 能力 / 命令贡献
Cargo.toml           # 依赖 openidea-plugin SDK
src/lib.rs           # 版本解析/扫描/升级 + 插件入口 + 单测
dist/plugin.wasm     # 构建产物（build 生成）
```

## 设计说明

核心逻辑来自 oh-my-gitty 的 `src-tauri/src/version.rs`，但原本用 `std::fs` 直接读写磁盘；本插件改为通过 IDE 宿主的 `host::invoking_project()` 拿到 `host::Project`，再调用其 `read_file` / `write_file`，因此只操作当前打开工程内的文件，并在清单里声明 `project.read` / `project.write` 能力。弹窗（选择级别、确认）使用宿主的 `host::pick` / `host::confirm`，通知使用 `host::notify`。文案直接为中文，无需额外 `locales/`。
