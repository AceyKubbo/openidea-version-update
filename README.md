# 工程版本升级（kubbo.version-bump）

一个 OpenIdea 插件：一个工程里可能存在多个包管理文件（如前端 `package.json`、Rust `Cargo.toml`、Python `pyproject.toml`），插件把每个文件视为独立工程，**分别展示各自版本、可勾选部分工程独立升级**。功能移植自 [oh-my-gitty](https://github.com/AceyKubbo/oh-my-gitty) 的「升级版本」能力，只替换版本号字面量，完整保留文件原有排版与后缀。

## 功能

- **查看多个工程版本**：列出当前工程中识别到的所有版本文件，每个文件作为一个独立工程分别显示格式与当前版本，不再只显示一个主版本。
- **勾选升级多个工程**：执行升级时先弹出多选列表勾选要升级的工程（可多选），再选择 `patch` / `minor` / `major`，或选「自定义版本号」直接输入目标版本（如 `2.0.0`、`2.1.0-beta.1`）。`patch` / `minor` / `major` 会按**每个工程各自的当前版本**独立计算新版本；`custom` 则把输入的目标版本写入所有勾选的工程。只有被勾选的工程会被改写。
- **变更明细直接可见**：确认弹窗和升级结果里逐行列出每个版本文件的「路径: 旧版本 → 新版本」（例如 `package.json: 1.4.0 → 1.5.0`、`Cargo.toml: 0.9.0 → 0.10.0`），不只是「更新 N 个文件」。
- **右上角工具栏入口**：「升级工程版本」已固定到主工具栏右侧（设置齿轮按钮左侧），点击即可触发；也可通过 Find Action / 快捷键调用。

## 支持的生态、构建工具与包管理

插件只扫描**项目根目录**（以及 `src-tauri/`）下的固定文件名，按下列顺序识别；**每个识别到的文件视为一个独立工程**，拥有各自的版本，可分别勾选升级，互不强制统一。

| 语言 / 生态 | 构建工具 / 框架 | 对应包管理器 | 识别文件 | 格式 |
| --- | --- | --- | --- | --- |
| JavaScript / TypeScript | npm、yarn、pnpm、Bun 脚本 | npm / yarn / pnpm / Bun（都读取 `package.json`） | `package.json` | JSON |
| Rust | Cargo | cargo | `Cargo.toml`、`src-tauri/Cargo.toml` | TOML |
| Python | PEP 621 / Poetry / Hatch / setuptools | pip、Poetry、uv、PDM 等（均以 `pyproject.toml` 为元数据来源） | `pyproject.toml` | TOML |
| Dart / Flutter | Dart SDK / Flutter | pub（`dart pub` / `flutter pub`） | `pubspec.yaml` | YAML |
| Tauri 桌面应用 | Tauri CLI + Cargo | cargo 与前端包管理器（由前端栈决定） | `tauri.conf.json`、`src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml` | JSON / TOML |
| 浏览器扩展（WebExtension） | Chrome / Edge / Firefox 扩展运行时、`web-ext` | 无（扩展清单文件，不由包管理器管理） | `manifest.json` | JSON |

> 注意：上表是“文件被识别并改写”的对应关系，**不会执行** `npm install` / `cargo update` / `flutter pub get` 等命令；锁文件需要由对应包管理器自行刷新。

版本字段的匹配规则：

- **JSON**：匹配字符串值 `"version": "1.2.3"`；跳过 `"manifest_version"` 等非独立键和非字符串值。
- **TOML**：匹配 `version = "1.2.3"`；跳过注释、`[section]` 行以及 `version_code`、`rust-version` 等相似键；取文件中**第一个**可解析的 `version` 行。
- **YAML**：匹配 `version: 1.2.3` 或带引号写法；跳过注释和 `version_code` 等相似键。

版本号格式为 `major.minor[.patch][suffix]`，至少两段数字；`+42`、`-beta.1` 这类后缀原样保留。升级规则：

- `major` → `(major+1).0.0`
- `minor` → `major.(minor+1).0`
- `patch` → `major.minor.(patch+1)`
- `custom` → 手动输入目标版本号，原样写入（不再自动保留当前后缀）；格式同样要求 `x.y` / `x.y.z` 并可带后缀。

### 暂不支持

- 子目录递归扫描：只认上述固定路径，monorepo 子包 / 嵌套模块不会升级。
- 锁文件：`package-lock.json`、`yarn.lock`、`pnpm-lock.yaml`、`Cargo.lock`、`poetry.lock`、`pubspec.lock` 等不改，升级源文件后由包管理器重新生成。
- 其他生态清单：`setup.py` / `setup.cfg`、`requirements.txt`、`Pipfile`、`go.mod`、`pom.xml`、`build.gradle`、`*.gemspec` 等。
- 特殊版本写法：前导 `v`（`v1.2.3`）、四段数字（`1.2.3.4`）、JSON 数字类型版本值。

## 命令

| 命令 ID | 标题 | 能力 | 入口 |
| --- | --- | --- | --- |
| `bump-version` | 工程版本升级: 升级工程版本 | 勾选要升级的工程（多选）→ 选级别或输入版本 → 查看逐文件变更明细 → 确认 → 写回勾选工程 | 右上角主工具栏按钮（`Ver` 图标）、Find Action、快捷键 |
| `show-versions` | 工程版本升级: 查看版本文件 | 只读列出各工程识别结果与各自版本 | Find Action、快捷键 |

通过 **Find Action**（`Shift+Shift`）搜索命令标题即可调用，也可在 Keymap 中绑定到快捷键。主工具栏入口由 `plugin.toml` 的 `[[contributes.menus]] menu = "mainToolbar"` 声明，需要 OpenIdea API 1.4 及以上。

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

核心逻辑来自 oh-my-gitty 的 `src-tauri/src/version.rs`，但原本用 `std::fs` 直接读写磁盘；本插件改为通过 IDE 宿主的 `host::invoking_project()` 拿到 `host::Project`，再调用其 `read_file` / `write_file`，因此只操作当前打开工程内的文件，并在清单里声明 `project.read` / `project.write` 能力。弹窗（勾选工程、选择级别、确认）使用宿主的 `host::pick_many` / `host::pick` / `host::confirm`，通知使用 `host::notify`。每个版本文件都携带各自的目标版本：`patch` / `minor` / `major` 由该工程当前版本独立推算，`custom` 使用统一输入的目标版本。文案直接为中文，无需额外 `locales/`。
