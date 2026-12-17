//! 工程版本升级：识别当前工程中的版本文件，并一键批量升级。
//!
//! 核心逻辑移植自 oh-my-gitty 的 `src-tauri/src/version.rs`，
//! 把 std::fs 换成 IDE 宿主提供的项目文件读写能力（project.read / project.write）。

use std::collections::BTreeSet;

use openidea_plugin::{
    Error, Invocation, NotificationLevel, Plugin, host, register_plugin,
    views::{Body, Button, TreeItem, View, ViewEvent, Viewport, Views},
};

/// 工具窗口 id，需在 plugin.toml 的 `[[contributes.views]]` 中声明。
const VIEW_ID: &str = "versions";

#[derive(Clone, Copy, Debug)]
enum Kind {
    Json,
    Toml,
    Yaml,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Json => "json",
            Kind::Toml => "toml",
            Kind::Yaml => "yaml",
        }
    }
}

#[derive(Clone, Debug)]
struct VersionFile {
    path: String,
    format: &'static str,
    version: String,
}

#[derive(Clone, Debug)]
struct FileChange {
    path: String,
    old: String,
    new: String,
}

/// 把变更明细格式化为逐行文本，供确认弹窗和结果通知共用。
fn format_changes(changes: &[FileChange]) -> String {
    changes
        .iter()
        .map(|c| format!("{}: {} → {}", c.path, c.old, c.new))
        .collect::<Vec<_>>()
        .join("\n")
}

const CANDIDATES: &[(&str, Kind)] = &[
    ("package.json", Kind::Json),
    ("Cargo.toml", Kind::Toml),
    ("src-tauri/Cargo.toml", Kind::Toml),
    ("pyproject.toml", Kind::Toml),
    ("pubspec.yaml", Kind::Yaml),
    ("tauri.conf.json", Kind::Json),
    ("src-tauri/tauri.conf.json", Kind::Json),
    ("manifest.json", Kind::Json),
];

/// 解析 `major.minor[.patch][suffix]`。至少要两段数字；suffix 原样保留。
fn parse_version(v: &str) -> Option<(u64, u64, u64, String)> {
    let mut nums = [0u64; 3];
    let mut count = 0;
    let mut i = 0;
    let b = v.as_bytes();
    while i < b.len() {
        if b[i].is_ascii_digit() {
            let start = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if count >= 3 {
                return None;
            }
            nums[count] = v[start..i].parse().ok()?;
            count += 1;
        } else if b[i] == b'.' && count >= 1 {
            i += 1;
            if i >= b.len() || !b[i].is_ascii_digit() {
                return None;
            }
        } else {
            break;
        }
    }
    if count < 2 {
        return None;
    }
    Some((nums[0], nums[1], nums[2], v[i..].to_string()))
}

/// 在内容中定位版本值，返回 (start, end, 原始值)。
/// 只替换版本号字面量，不动周围的排版。
fn find_version_span(content: &str, kind: Kind) -> Option<(usize, usize, String)> {
    match kind {
        Kind::Json => {
            // 只匹配独立的 "version" 键，不会误命中 "manifest_version"
            let key = "\"version\"";
            let mut from = 0;
            while let Some(pos) = content[from..].find(key) {
                let idx = from + pos;
                let mut p = idx + key.len();
                let b = content.as_bytes();
                while p < b.len() && b[p].is_ascii_whitespace() {
                    p += 1;
                }
                if p < b.len() && b[p] == b':' {
                    p += 1;
                    while p < b.len() && b[p].is_ascii_whitespace() {
                        p += 1;
                    }
                    if p < b.len() && b[p] == b'"' {
                        let start = p + 1;
                        if let Some(end_rel) = content[start..].find('"') {
                            let end = start + end_rel;
                            let v = &content[start..end];
                            if parse_version(v).is_some() {
                                return Some((start, end, v.to_string()));
                            }
                        }
                    }
                }
                from = idx + 1;
            }
            None
        }
        Kind::Toml => {
            let mut line_start = 0;
            for line in content.split_inclusive('\n') {
                let trimmed = line.trim();
                let abs = line_start + (line.len() - line.trim_start().len());
                if !trimmed.starts_with('#') && !trimmed.starts_with('[') {
                    if let Some(rest) = trimmed.strip_prefix("version") {
                        // "version" 后必须是空白或 '='，避免误命中 versioning / rust-version
                        if rest.starts_with(char::is_whitespace) || rest.starts_with('=') {
                            let b = content.as_bytes();
                            let mut p = abs + "version".len();
                            while p < b.len() && b[p].is_ascii_whitespace() {
                                p += 1;
                            }
                            if p < b.len() && b[p] == b'=' {
                                p += 1;
                                while p < b.len() && b[p].is_ascii_whitespace() {
                                    p += 1;
                                }
                                if p < b.len() && b[p] == b'"' {
                                    let start = p + 1;
                                    if let Some(end_rel) = content[start..].find('"') {
                                        let end = start + end_rel;
                                        let v = &content[start..end];
                                        if parse_version(v).is_some() {
                                            return Some((start, end, v.to_string()));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                line_start += line.len();
            }
            None
        }
        Kind::Yaml => {
            let mut line_start = 0;
            for line in content.split_inclusive('\n') {
                let trimmed = line.trim();
                let abs = line_start + (line.len() - line.trim_start().len());
                if !trimmed.starts_with('#') {
                    if let Some(rest) = trimmed.strip_prefix("version:") {
                        // 只接受空白或引号作为值起点，避免误命中 version_code
                        if rest.starts_with(char::is_whitespace)
                            || rest.starts_with('"')
                            || rest.starts_with('\'')
                        {
                            let b = content.as_bytes();
                            let mut p = abs + "version:".len();
                            while p < b.len() && b[p].is_ascii_whitespace() {
                                p += 1;
                            }
                            let quoted = p < b.len() && (b[p] == b'"' || b[p] == b'\'');
                            let quote = if quoted { b[p] } else { 0 };
                            if quoted {
                                p += 1;
                            }
                            let start = p;
                            let mut end = start;
                            while end < b.len() {
                                let c = b[end];
                                if c == b'\n' || c == b'\r' {
                                    break;
                                }
                                if quoted && c == quote {
                                    break;
                                }
                                end += 1;
                            }
                            if !quoted {
                                while end > start && b[end - 1].is_ascii_whitespace() {
                                    end -= 1;
                                }
                            }
                            let v = &content[start..end];
                            if parse_version(v).is_some() {
                                return Some((start, end, v.to_string()));
                            }
                        }
                    }
                }
                line_start += line.len();
            }
            None
        }
    }
}

/// 抽象项目文件读写，便于在单测中用内存文件系统替换宿主。
trait Fs {
    fn read(&self, path: &str) -> Result<String, Error>;
    fn write(&self, path: &str, text: &str) -> Result<(), Error>;
}

struct HostFs<'a> {
    project: &'a host::Project,
}

impl Fs for HostFs<'_> {
    fn read(&self, path: &str) -> Result<String, Error> {
        self.project.read_file(path)
    }

    fn write(&self, path: &str, text: &str) -> Result<(), Error> {
        self.project.write_file(path, text)
    }
}

fn detect_version_files<F: Fs>(fs: &F) -> Vec<VersionFile> {
    let mut files = Vec::new();
    for (path, kind) in CANDIDATES {
        let Ok(content) = fs.read(path) else {
            continue;
        };
        if let Some((_, _, raw)) = find_version_span(&content, *kind) {
            files.push(VersionFile {
                path: (*path).to_string(),
                format: kind.as_str(),
                version: raw,
            });
        }
    }
    files
}

/// 按级别计算新版本号（单一事实来源，供预览与真正写入共用）。
fn apply_level(
    major: u64,
    minor: u64,
    patch: u64,
    suffix: &str,
    level: &str,
) -> Result<String, Error> {
    let overflow = || Error::from("版本号数值溢出");
    let (a, b, c) = match level {
        "major" => (major.checked_add(1).ok_or_else(overflow)?, 0, 0),
        "minor" => (major, minor.checked_add(1).ok_or_else(overflow)?, 0),
        "patch" => (major, minor, patch.checked_add(1).ok_or_else(overflow)?),
        _ => return Err("未知的升级级别".into()),
    };
    Ok(format!("{a}.{b}.{c}{suffix}"))
}

/// 按每个文件各自的目标版本预览变更（只读）。`targets` 的每项为 (路径, 格式, 目标版本)。
#[cfg(test)]
fn build_changes<F: Fs>(fs: &F, targets: &[(&str, &str, &str)]) -> Vec<FileChange> {
    targets
        .iter()
        .filter_map(|(path, format, target)| {
            let content = fs.read(path).ok()?;
            let (_, _, old) = find_version_span(&content, parse_kind(format))?;
            Some(FileChange {
                path: (*path).to_string(),
                old,
                new: (*target).to_string(),
            })
        })
        .collect()
}

/// 按每个文件各自的目标版本写入，返回逐文件变更明细。
fn apply_targets<F: Fs>(fs: &F, targets: &[(&str, &str, &str)]) -> Result<Vec<FileChange>, Error> {
    let mut changes = Vec::new();
    for (path, format, target) in targets {
        let content = fs
            .read(path)
            .map_err(|e| Error::from(format!("读取 {} 失败：{}", path, e)))?;
        let Some((start, end, old)) = find_version_span(&content, parse_kind(format)) else {
            continue;
        };
        let mut next = String::with_capacity(content.len() + 4);
        next.push_str(&content[..start]);
        next.push_str(target);
        next.push_str(&content[end..]);
        fs.write(path, &next)
            .map_err(|e| Error::from(format!("写入 {} 失败：{}", path, e)))?;
        changes.push(FileChange {
            path: (*path).to_string(),
            old,
            new: (*target).to_string(),
        });
    }
    Ok(changes)
}

/// 升级成功后，为变更文件在其所属的 git 仓库创建 `v<版本号>` 标签。
///
/// 逐个文件用 `vcs_repository_at` 定位它所在目录对应的（可能是嵌套的）git 仓库，
/// 再在该仓库执行 `git -C <repo root> tag v<新版本>`。同一仓库同一版本只打一次，
/// 避免自定义版本应用到同仓库多个文件时重复建标签。没有仓库、受限模式或 git 失败
/// 都只记录到结果文本，不中断版本文件的升级。
fn tag_upgraded_files(project: &host::Project, changes: &[FileChange]) -> String {
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut tagged: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let mut failed: Vec<String> = Vec::new();

    for change in changes {
        let tag = format!("v{}", change.new);
        let repo = match project.vcs_repository_at(&change.path) {
            Ok(Some(repo)) => repo,
            Ok(None) => {
                skipped.push(format!("{}：所在目录不在 git 仓库中", change.path));
                continue;
            }
            Err(e) => {
                skipped.push(format!("{}：无法定位 git 仓库（{e}）", change.path));
                continue;
            }
        };
        if !seen.insert((repo.root.clone(), tag.clone())) {
            continue;
        }
        let args = vec![
            "-C".to_string(),
            repo.root.clone(),
            "tag".to_string(),
            tag.clone(),
        ];
        match project.run_process("git", &args, None) {
            Ok(out) if out.status.unwrap_or(-1) == 0 => {
                tagged.push(format!("{}：{tag}", change.path));
            }
            Ok(out) => {
                let msg = if out.stderr.trim().is_empty() {
                    out.stdout.trim()
                } else {
                    out.stderr.trim()
                };
                let why = if msg.is_empty() {
                    "git 返回失败".to_string()
                } else {
                    msg.to_string()
                };
                failed.push(format!("{}：{tag}（{why}）", change.path));
            }
            Err(e) => failed.push(format!("{}：{tag}（{e}）", change.path)),
        }
    }

    let mut parts = Vec::new();
    if !tagged.is_empty() {
        parts.push(format!("已打标签：\n{}", tagged.join("\n")));
    }
    if !skipped.is_empty() {
        parts.push(format!("未打标签：\n{}", skipped.join("\n")));
    }
    if !failed.is_empty() {
        parts.push(format!("打标签失败：\n{}", failed.join("\n")));
    }
    parts.join("\n\n")
}

/// 升级通知正文：先列逐文件版本变更，再附 git 标签结果。
fn upgrade_report(changes: &[FileChange], tags: &str) -> String {
    let mut body = format!("版本已升级：\n{}", format_changes(changes));
    if !tags.is_empty() {
        body.push_str("\n\nGit 标签：\n");
        body.push_str(tags);
    }
    body
}

fn parse_kind(format: &str) -> Kind {
    match format {
        "toml" => Kind::Toml,
        "yaml" => Kind::Yaml,
        _ => Kind::Json,
    }
}

/// 折叠树中一个目录节点的 key。根目录下的文件归入 `dir:.`。
fn dir_key(path: &str) -> String {
    match path.rsplit_once(['/', '\\']) {
        Some((dir, _)) => format!("dir:{dir}"),
        None => "dir:.".to_string(),
    }
}

fn dir_label(key: &str) -> &str {
    let dir = key.strip_prefix("dir:").unwrap_or(key);
    if dir == "." {
        "工程根目录"
    } else {
        dir
    }
}

#[derive(Default)]
pub struct Main {
    /// 折叠树中展开的目录 key。
    expanded: BTreeSet<String>,
    /// 勾选的工程 key（包管理文件路径）。
    selected: BTreeSet<String>,
    /// 是否已在本次会话按检测到的文件初始化过勾选/展开状态。
    initialized: bool,
}

impl Plugin for Main {
    fn run_command(
        &mut self,
        id: &str,
        ctx: &Invocation,
        _arg: Option<&str>,
    ) -> Result<Option<String>, Error> {
        match id {
            // 两个入口都直接打开版本面板：可折叠目录 + 点选工程 + 点按钮即升级，
            // 不再需要「选择 → 再确认」的多步弹窗。
            "bump-version" | "show-versions" => {
                ctx.project().ok_or_else(|| Error::from("当前没有打开的项目"))?;
                host::reveal_view(VIEW_ID)?;
                Ok(None)
            }
            _ => Err(format!("未知命令: {id}").into()),
        }
    }
}

impl Main {
    fn files(&self, ctx: &Invocation) -> Result<(host::Project, Vec<VersionFile>), Error> {
        let project = ctx.project().ok_or_else(|| Error::from("当前没有打开的项目"))?;
        let files = {
            let fs = HostFs { project: &project };
            detect_version_files(&fs)
        };
        Ok((project, files))
    }

    /// 把当前勾选的工程按各自版本升级 `level`；custom 由调用方另行处理。
    fn upgrade_selected<F: Fs>(
        &self,
        fs: &F,
        files: &[VersionFile],
        level: &str,
    ) -> Result<Vec<FileChange>, Error> {
        let mut owned = Vec::new();
        for f in files.iter().filter(|f| self.selected.contains(&f.path)) {
            let (a, b, c, s) = parse_version(&f.version).ok_or("版本号格式无法识别")?;
            owned.push((f.path.clone(), f.format.to_string(), apply_level(a, b, c, &s, level)?));
        }
        let refs: Vec<(&str, &str, &str)> = owned
            .iter()
            .map(|(p, f, t)| (p.as_str(), f.as_str(), t.as_str()))
            .collect();
        apply_targets(fs, &refs)
    }
}

impl Views for Main {
    fn render(
        &mut self,
        view: &str,
        _viewport: Option<Viewport>,
        ctx: &Invocation,
    ) -> Result<View, Error> {
        if view != VIEW_ID {
            return Err(Error::NotFound(view.into()));
        }
        let (_project, files) = self.files(ctx)?;

        // 首次渲染时默认全选、全展开：打开文件就能看到所有工程，直接点升级按钮即可。
        if !self.initialized {
            self.expanded = files.iter().map(|f| dir_key(&f.path)).collect();
            self.selected = files.iter().map(|f| f.path.clone()).collect();
            self.initialized = true;
        }

        if files.is_empty() {
            return Ok(View::message("未检测到可识别的版本文件（package.json / Cargo.toml / pyproject.toml 等）"));
        }

        // 按目录分组，保持 CANDIDATES 的既有顺序。
        let mut dirs: Vec<String> = Vec::new();
        for f in &files {
            let key = dir_key(&f.path);
            if !dirs.contains(&key) {
                dirs.push(key);
            }
        }
        let dir_count = dirs.len();
        let mut items = Vec::new();
        for key in dirs {
            let children: Vec<&VersionFile> =
                files.iter().filter(|f| dir_key(&f.path) == key).collect();
            let open = self.expanded.contains(&key);
            let checked = children
                .iter()
                .filter(|f| self.selected.contains(&f.path))
                .count();
            items.push(
                TreeItem::new(&key, dir_label(&key))
                    .icon("folder")
                    .detail(&format!(
                        "已勾选 {}/{} · {} 个工程",
                        checked,
                        children.len(),
                        children.len()
                    ))
                    .expandable(open),
            );
            if open {
                for f in children {
                    let on = self.selected.contains(&f.path);
                    let name = f.path.rsplit(['/', '\\']).next().unwrap_or(&f.path);
                    items.push(
                        TreeItem::new(&f.path, name)
                            .parent(&key)
                            .icon(if on { "check" } else { "text" })
                            .detail(&format!(
                                "v{} · {} · {}",
                                f.version,
                                f.format.to_uppercase(),
                                if on { "已勾选" } else { "未勾选" }
                            )),
                    );
                }
            }
        }

        let chosen = files
            .iter()
            .filter(|f| self.selected.contains(&f.path))
            .count();
        Ok(View::new(Body::Tree(items))
            .button(Button::new("select-all", "全选").icon("check").enabled(chosen < files.len()))
            .button(Button::new("clear", "清空").icon("remove").enabled(chosen > 0))
            .button(Button::new("expand-all", "展开全部").icon("folder").enabled(self.expanded.len() < dir_count))
            .button(Button::new("collapse-all", "折叠全部").icon("collapse-all").enabled(!self.expanded.is_empty()))
            .button(Button::new("patch", "修订 +1").icon("plus").enabled(chosen > 0))
            .button(Button::new("minor", "次版本 +1").icon("plus").enabled(chosen > 0))
            .button(Button::new("major", "主版本 +1").icon("plus").enabled(chosen > 0))
            .button(Button::new("custom", "自定义…").icon("settings").enabled(chosen > 0))
            .status(&format!(
                "已勾选 {chosen}/{} 个工程 · {} 个目录 · 点版本按钮直接升级，无需二次确认",
                files.len(),
                dir_count
            )))
    }

    fn handle(&mut self, view: &str, event: ViewEvent, ctx: &Invocation) -> Result<(), Error> {
        if view != VIEW_ID {
            return Ok(());
        }
        let (project, files) = self.files(ctx)?;
        let fs = HostFs { project: &project };

        match event {
            ViewEvent::Expand(key) => {
                self.expanded.insert(key);
            }
            ViewEvent::Collapse(key) => {
                self.expanded.remove(&key);
            }
            ViewEvent::Select(key) | ViewEvent::Activate(key) => {
                if files.iter().any(|f| f.path == key) {
                    // 点文件条目：切换单个工程的勾选。
                    if !self.selected.remove(&key) {
                        self.selected.insert(key);
                    }
                } else if key.starts_with("dir:") {
                    // 点目录条目：切换该目录下全部工程。
                    let paths: Vec<String> = files
                        .iter()
                        .filter(|f| dir_key(&f.path) == key)
                        .map(|f| f.path.clone())
                        .collect();
                    let all_on = paths.iter().all(|p| self.selected.contains(p));
                    for p in paths {
                        if all_on {
                            self.selected.remove(&p);
                        } else {
                            self.selected.insert(p);
                        }
                    }
                }
            }
            ViewEvent::Button(b) => match b.as_str() {
                "select-all" => {
                    self.selected = files.iter().map(|f| f.path.clone()).collect();
                }
                "clear" => self.selected.clear(),
                "expand-all" => {
                    self.expanded = files.iter().map(|f| dir_key(&f.path)).collect();
                }
                "collapse-all" => self.expanded.clear(),
                "patch" | "minor" | "major" => {
                    let changes = self.upgrade_selected(&fs, &files, &b)?;
                    if !changes.is_empty() {
                        let tags = tag_upgraded_files(&project, &changes);
                        host::notify(
                            NotificationLevel::Info,
                            "工程版本升级",
                            &upgrade_report(&changes, &tags),
                        );
                    }
                }
                "custom" => {
                    let Some(input) = host::input("输入目标版本号（如 2.0.0）", None)? else {
                        return Ok(());
                    };
                    let target = input.trim();
                    if parse_version(target).is_none() {
                        return Err("目标版本号格式无法识别，请使用 x.y 或 x.y.z".into());
                    }
                    let owned: Vec<(String, String, String)> = files
                        .iter()
                        .filter(|f| self.selected.contains(&f.path))
                        .map(|f| (f.path.clone(), f.format.to_string(), target.to_string()))
                        .collect();
                    let refs: Vec<(&str, &str, &str)> = owned
                        .iter()
                        .map(|(p, f, t)| (p.as_str(), f.as_str(), t.as_str()))
                        .collect();
                    let changes = apply_targets(&fs, &refs)?;
                    if !changes.is_empty() {
                        let tags = tag_upgraded_files(&project, &changes);
                        host::notify(
                            NotificationLevel::Info,
                            "工程版本升级",
                            &upgrade_report(&changes, &tags),
                        );
                    }
                }
                _ => {}
            },
            _ => {}
        }
        host::refresh_view(view);
        Ok(())
    }
}

register_plugin!(Main, views);

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use super::*;

    struct MemFs {
        files: RefCell<HashMap<String, String>>,
    }

    impl MemFs {
        fn new(files: &[(&str, &str)]) -> Self {
            Self {
                files: RefCell::new(
                    files
                        .iter()
                        .map(|(p, c)| ((*p).to_string(), (*c).to_string()))
                        .collect(),
                ),
            }
        }

        fn get(&self, path: &str) -> String {
            self.files.borrow().get(path).cloned().unwrap_or_default()
        }
    }

    impl Fs for MemFs {
        fn read(&self, path: &str) -> Result<String, Error> {
            self.files
                .borrow()
                .get(path)
                .cloned()
                .ok_or_else(|| Error::from(format!("not found: {path}")))
        }

        fn write(&self, path: &str, text: &str) -> Result<(), Error> {
            self.files
                .borrow_mut()
                .insert(path.to_string(), text.to_string());
            Ok(())
        }
    }

    #[test]
    fn parse_version_handles_suffix() {
        assert_eq!(
            parse_version("1.2.3+42"),
            Some((1, 2, 3, "+42".to_string()))
        );
        assert_eq!(
            parse_version("0.9-beta.1"),
            Some((0, 9, 0, "-beta.1".to_string()))
        );
        assert_eq!(parse_version("1"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
    }

    #[test]
    fn find_json_version_avoids_manifest_version() {
        let s = "{\"manifest_version\": 2,\n  \"version\": \"1.4.0\"\n}\n";
        let (a, b, raw) = find_version_span(s, Kind::Json).unwrap();
        assert_eq!(raw, "1.4.0");
        assert_eq!(&s[a..b], "1.4.0");
    }

    #[test]
    fn find_toml_and_yaml_spans() {
        let toml = "[package]\nname = \"x\"\nversion = \"2.3.4\" # comment\n";
        let (a, b, raw) = find_version_span(toml, Kind::Toml).unwrap();
        assert_eq!(raw, "2.3.4");
        assert_eq!(&toml[a..b], "2.3.4");

        let yaml = "name: x\nversion: 3.4.5\nversion_code: 9\n";
        let (a, b, raw) = find_version_span(yaml, Kind::Yaml).unwrap();
        assert_eq!(raw, "3.4.5");
        assert_eq!(&yaml[a..b], "3.4.5");
    }

    #[test]
    fn apply_targets_preserves_formatting_and_updates_all() {
        let fs = MemFs::new(&[
            ("package.json", "{\n  \"version\": \"1.4.0\"\n}\n"),
            ("Cargo.toml", "[package]\nversion = \"1.4.0\"\n"),
            ("pyproject.toml", "[project]\nversion = \"1.4.0\"\n"),
        ]);
        let targets = [
            ("package.json", "json", "1.5.0"),
            ("Cargo.toml", "toml", "1.5.0"),
            ("pyproject.toml", "toml", "1.5.0"),
        ];
        let changes = apply_targets(&fs, &targets).unwrap();
        assert_eq!(changes.len(), 3);
        assert_eq!(fs.get("package.json"), "{\n  \"version\": \"1.5.0\"\n}\n");
        assert_eq!(fs.get("Cargo.toml"), "[package]\nversion = \"1.5.0\"\n");
        assert_eq!(fs.get("pyproject.toml"), "[project]\nversion = \"1.5.0\"\n");
    }

    #[test]
    fn build_changes_lists_each_file_old_and_new() {
        let fs = MemFs::new(&[
            ("package.json", "{\"version\": \"1.4.0\"}"),
            ("Cargo.toml", "[package]\nversion = \"0.9.0\"\n"),
        ]);
        let targets = [
            ("package.json", "json", "2.0.0"),
            ("Cargo.toml", "toml", "1.0.0"),
        ];
        let changes = build_changes(&fs, &targets);
        assert_eq!(
            format_changes(&changes),
            "package.json: 1.4.0 → 2.0.0\nCargo.toml: 0.9.0 → 1.0.0"
        );
    }

    #[test]
    fn commands_open_versions_view_without_prompts() {
        let host = openidea_plugin::mock::MockHost::install();
        host.add_file("package.json", "{\"version\": \"1.4.0\"}");
        let mut plugin = Main::default();

        let out = plugin
            .run_command("bump-version", &host.invocation(), None)
            .unwrap();
        assert!(out.is_none(), "打开面板不应返回结果文本");
        let out = plugin
            .run_command("show-versions", &host.invocation(), None)
            .unwrap();
        assert!(out.is_none());
        assert_eq!(host.revealed_views(), ["versions", "versions"]);
        assert_eq!(
            host::invoking_project()
                .unwrap()
                .read_file("package.json")
                .unwrap(),
            "{\"version\": \"1.4.0\"}"
        );
    }

    #[test]
    fn render_groups_files_by_directory_and_checks_all() {
        let host = openidea_plugin::mock::MockHost::install();
        host.add_file("package.json", "{\"version\": \"9.8.7\"}");
        host.add_file("Cargo.toml", "[package]\nversion = \"0.9.0\"\n");
        host.add_file("src-tauri/Cargo.toml", "[package]\nversion = \"1.2.3\"\n");
        let mut plugin = Main::default();

        let view = plugin
            .render(VIEW_ID, None, &host.invocation())
            .unwrap();
        let Body::Tree(items) = &view.body else {
            panic!("expected tree body");
        };
        let keys: Vec<&str> = items.iter().map(|i| i.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "dir:.",
                "package.json",
                "Cargo.toml",
                "dir:src-tauri",
                "src-tauri/Cargo.toml"
            ]
        );
        assert_eq!(items[0].label, "工程根目录");
        assert_eq!(items[0].detail.as_deref(), Some("已勾选 2/2 · 2 个工程"));
        assert!(items[0].expanded);
        assert_eq!(items[1].label, "package.json");
        assert_eq!(items[3].label, "src-tauri");
        assert_eq!(items[4].label, "Cargo.toml");
        assert_eq!(items[4].parent.as_deref(), Some("dir:src-tauri"));
        assert!(items[1].detail.as_deref().unwrap().contains("v9.8.7"));
        assert!(items[1].detail.as_deref().unwrap().contains("JSON"));
        assert!(items[1].detail.as_deref().unwrap().contains("已勾选"));
        assert!(
            view.status
                .as_deref()
                .unwrap()
                .contains("已勾选 3/3 个工程"),
            "status = {:?}",
            view.status
        );
        assert_eq!(view.toolbar.len(), 8);
        assert!(view.toolbar.iter().any(|b| b.id == "expand-all"));
        assert!(view.toolbar.iter().any(|b| b.id == "collapse-all"));
        assert!(view.toolbar.iter().any(|b| b.id == "patch"));
        assert!(view.toolbar.iter().any(|b| b.id == "custom"));
    }

    #[test]
    fn render_empty_project_shows_message() {
        let host = openidea_plugin::mock::MockHost::install();
        let mut plugin = Main::default();
        let view = plugin
            .render(VIEW_ID, None, &host.invocation())
            .unwrap();
        match &view.body {
            Body::Message(text) => assert!(text.contains("未检测到")),
            other => panic!("expected message body, got {other:?}"),
        }
    }

    #[test]
    fn collapse_and_expand_directory_hides_and_shows_children() {
        let host = openidea_plugin::mock::MockHost::install();
        host.add_file("package.json", "{\"version\": \"1.4.0\"}");
        host.add_file("src-tauri/Cargo.toml", "[package]\nversion = \"1.2.3\"\n");
        let mut plugin = Main::default();
        let invocation = host.invocation();
        plugin.render(VIEW_ID, None, &invocation).unwrap();

        plugin
            .handle(VIEW_ID, ViewEvent::Collapse("dir:.".into()), &invocation)
            .unwrap();
        let view = plugin.render(VIEW_ID, None, &invocation).unwrap();
        let Body::Tree(items) = &view.body else {
            panic!("expected tree body");
        };
        assert!(!items.iter().any(|i| i.key == "package.json"));
        assert!(items.iter().any(|i| i.key == "src-tauri/Cargo.toml"));

        plugin
            .handle(VIEW_ID, ViewEvent::Expand("dir:.".into()), &invocation)
            .unwrap();
        let view = plugin.render(VIEW_ID, None, &invocation).unwrap();
        let Body::Tree(items) = &view.body else {
            panic!("expected tree body");
        };
        assert!(items.iter().any(|i| i.key == "package.json"));
        assert_eq!(host.refreshed_views(), ["versions", "versions"]);
    }

    #[test]
    fn expand_all_and_collapse_all_buttons_control_every_directory() {
        let host = openidea_plugin::mock::MockHost::install();
        host.add_file("package.json", "{\"version\": \"1.4.0\"}");
        host.add_file("src-tauri/Cargo.toml", "[package]\nversion = \"1.2.3\"\n");
        host.add_file("src-tauri/tauri.conf.json", "{\"version\": \"1.2.3\"}");
        let mut plugin = Main::default();
        let invocation = host.invocation();
        plugin.render(VIEW_ID, None, &invocation).unwrap();

        plugin
            .handle(VIEW_ID, ViewEvent::Button("collapse-all".into()), &invocation)
            .unwrap();
        let view = plugin.render(VIEW_ID, None, &invocation).unwrap();
        let Body::Tree(items) = &view.body else {
            panic!("expected tree body");
        };
        assert!(!items.iter().any(|i| i.key == "package.json"));
        assert!(!items.iter().any(|i| i.key == "src-tauri/Cargo.toml"));

        plugin
            .handle(VIEW_ID, ViewEvent::Button("expand-all".into()), &invocation)
            .unwrap();
        let view = plugin.render(VIEW_ID, None, &invocation).unwrap();
        let Body::Tree(items) = &view.body else {
            panic!("expected tree body");
        };
        assert!(items.iter().any(|i| i.key == "package.json"));
        assert!(items.iter().any(|i| i.key == "src-tauri/Cargo.toml"));
        assert!(items.iter().any(|i| i.key == "src-tauri/tauri.conf.json"));
    }

    #[test]
    fn selecting_a_file_toggles_only_that_project_and_upgrade_respects_it() {
        let host = openidea_plugin::mock::MockHost::install();
        host.add_file("package.json", "{\"version\": \"1.4.0\"}");
        host.add_file("Cargo.toml", "[package]\nversion = \"0.9.0\"\n");
        let mut plugin = Main::default();
        let invocation = host.invocation();

        plugin.render(VIEW_ID, None, &invocation).unwrap();
        plugin
            .handle(VIEW_ID, ViewEvent::Select("Cargo.toml".into()), &invocation)
            .unwrap();
        let view = plugin.render(VIEW_ID, None, &invocation).unwrap();
        assert!(
            view.status.as_deref().unwrap().contains("已勾选 1/2 个工程"),
            "status = {:?}",
            view.status
        );

        // 点升级按钮直接写入，无需任何 confirm / pick 回答。
        plugin
            .handle(VIEW_ID, ViewEvent::Button("patch".into()), &invocation)
            .unwrap();
        let project = host::invoking_project().unwrap();
        assert_eq!(
            project.read_file("package.json").unwrap(),
            "{\"version\": \"1.4.1\"}"
        );
        assert_eq!(
            project.read_file("Cargo.toml").unwrap(),
            "[package]\nversion = \"0.9.0\"\n",
            "未勾选的工程不应被改写"
        );
    }

    #[test]
    fn upgrade_each_project_by_its_own_version() {
        let host = openidea_plugin::mock::MockHost::install();
        host.add_file("package.json", "{\"version\": \"1.4.0\"}");
        host.add_file("Cargo.toml", "[package]\nversion = \"0.9.0\"\n");
        let mut plugin = Main::default();
        let invocation = host.invocation();
        plugin.render(VIEW_ID, None, &invocation).unwrap();

        plugin
            .handle(VIEW_ID, ViewEvent::Button("minor".into()), &invocation)
            .unwrap();
        let project = host::invoking_project().unwrap();
        assert_eq!(
            project.read_file("package.json").unwrap(),
            "{\"version\": \"1.5.0\"}"
        );
        assert_eq!(
            project.read_file("Cargo.toml").unwrap(),
            "[package]\nversion = \"0.10.0\"\n"
        );
    }

    #[test]
    fn select_all_and_clear_buttons_change_selection() {
        let host = openidea_plugin::mock::MockHost::install();
        host.add_file("package.json", "{\"version\": \"1.4.0\"}");
        host.add_file("Cargo.toml", "[package]\nversion = \"0.9.0\"\n");
        let mut plugin = Main::default();
        let invocation = host.invocation();
        plugin.render(VIEW_ID, None, &invocation).unwrap();

        plugin
            .handle(VIEW_ID, ViewEvent::Button("clear".into()), &invocation)
            .unwrap();
        let view = plugin.render(VIEW_ID, None, &invocation).unwrap();
        assert!(
            view.status.as_deref().unwrap().contains("已勾选 0/2 个工程"),
            "status = {:?}",
            view.status
        );

        plugin
            .handle(VIEW_ID, ViewEvent::Button("select-all".into()), &invocation)
            .unwrap();
        let view = plugin.render(VIEW_ID, None, &invocation).unwrap();
        assert!(
            view.status.as_deref().unwrap().contains("已勾选 2/2 个工程"),
            "status = {:?}",
            view.status
        );
    }

    #[test]
    fn clicking_directory_toggles_all_its_children() {
        let host = openidea_plugin::mock::MockHost::install();
        host.add_file("package.json", "{\"version\": \"1.4.0\"}");
        host.add_file("src-tauri/Cargo.toml", "[package]\nversion = \"1.2.3\"\n");
        host.add_file("src-tauri/tauri.conf.json", "{\"version\": \"1.2.3\"}");
        let mut plugin = Main::default();
        let invocation = host.invocation();
        plugin.render(VIEW_ID, None, &invocation).unwrap();

        plugin
            .handle(
                VIEW_ID,
                ViewEvent::Select("dir:src-tauri".into()),
                &invocation,
            )
            .unwrap();
        let view = plugin.render(VIEW_ID, None, &invocation).unwrap();
        assert!(
            view.status.as_deref().unwrap().contains("已勾选 1/3 个工程"),
            "status = {:?}",
            view.status
        );

        plugin
            .handle(VIEW_ID, ViewEvent::Button("patch".into()), &invocation)
            .unwrap();
        let project = host::invoking_project().unwrap();
        assert_eq!(
            project.read_file("package.json").unwrap(),
            "{\"version\": \"1.4.1\"}"
        );
        assert_eq!(
            project.read_file("src-tauri/Cargo.toml").unwrap(),
            "[package]\nversion = \"1.2.3\"\n"
        );
    }

    #[test]
    fn custom_version_button_sets_selected_projects() {
        let host = openidea_plugin::mock::MockHost::install();
        host.add_file("package.json", "{\"version\": \"1.4.0\"}");
        host.add_file("Cargo.toml", "[package]\nversion = \"0.9.0\"\n");
        host.answer_next_prompt(Some(&["2.1.0-beta.1"]));
        let mut plugin = Main::default();
        let invocation = host.invocation();
        plugin.render(VIEW_ID, None, &invocation).unwrap();

        plugin
            .handle(VIEW_ID, ViewEvent::Button("custom".into()), &invocation)
            .unwrap();
        let project = host::invoking_project().unwrap();
        assert_eq!(
            project.read_file("package.json").unwrap(),
            "{\"version\": \"2.1.0-beta.1\"}"
        );
        assert_eq!(
            project.read_file("Cargo.toml").unwrap(),
            "[package]\nversion = \"2.1.0-beta.1\"\n"
        );
    }

    #[test]
    fn custom_version_button_rejects_invalid_version() {
        let host = openidea_plugin::mock::MockHost::install();
        host.add_file("package.json", "{\"version\": \"1.4.0\"}");
        host.answer_next_prompt(Some(&["v2"]));
        let mut plugin = Main::default();
        let invocation = host.invocation();
        plugin.render(VIEW_ID, None, &invocation).unwrap();

        let err = plugin
            .handle(VIEW_ID, ViewEvent::Button("custom".into()), &invocation)
            .unwrap_err();
        assert!(err.to_string().contains("目标版本号格式无法识别"), "{err}");
        assert_eq!(
            host::invoking_project()
                .unwrap()
                .read_file("package.json")
                .unwrap(),
            "{\"version\": \"1.4.0\"}"
        );
    }

    fn tagged_host() -> openidea_plugin::mock::MockHost {
        let host = openidea_plugin::mock::MockHost::install().with_capabilities(&[
            "project.read",
            "project.write",
            "vcs.read",
            "process:git",
        ]);
        host.add_file("package.json", "{\"version\": \"1.4.0\"}");
        host.add_file("src-tauri/Cargo.toml", "[package]\nversion = \"1.2.3\"\n");
        host.set_vcs_repositories(vec![
            openidea_plugin::RepositoryInfo {
                root: "/project".into(),
                ..Default::default()
            },
            openidea_plugin::RepositoryInfo {
                root: "/project/src-tauri".into(),
                relative_path: "src-tauri".into(),
                ..Default::default()
            },
        ]);
        host.on_process("git", |_, _| {
            Ok(openidea_plugin::ProcessOutput {
                status: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            })
        });
        host
    }

    fn change(path: &str, old: &str, new: &str) -> FileChange {
        FileChange {
            path: path.into(),
            old: old.into(),
            new: new.into(),
        }
    }

    #[test]
    fn tags_each_changed_file_in_its_own_repository() {
        let host = tagged_host();
        let project = host::invoking_project().unwrap();
        let report = tag_upgraded_files(
            &project,
            &[
                change("package.json", "1.4.0", "1.5.0"),
                change("src-tauri/Cargo.toml", "1.2.3", "1.3.0"),
            ],
        );
        assert!(report.contains("已打标签"), "{report}");
        let runs = host.process_runs();
        assert_eq!(runs.len(), 2, "runs = {runs:?}");
        assert!(runs.iter().all(|r| r.program == "git"));
        assert_eq!(runs[0].args, ["-C", "/project", "tag", "v1.5.0"]);
        assert_eq!(
            runs[1].args,
            ["-C", "/project/src-tauri", "tag", "v1.3.0"]
        );
    }

    #[test]
    fn tags_deduplicate_the_same_repo_and_version() {
        let host = openidea_plugin::mock::MockHost::install()
            .with_capabilities(&["vcs.read", "process:git"]);
        host.add_file("package.json", "{\"version\": \"2.0.0\"}");
        host.add_file("Cargo.toml", "[package]\nversion = \"2.0.0\"\n");
        host.set_vcs_repositories(vec![openidea_plugin::RepositoryInfo {
            root: "/project".into(),
            ..Default::default()
        }]);
        host.on_process("git", |_, _| {
            Ok(openidea_plugin::ProcessOutput {
                status: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            })
        });
        let report = tag_upgraded_files(
            &host::invoking_project().unwrap(),
            &[
                change("package.json", "1.4.0", "2.0.0"),
                change("Cargo.toml", "0.9.0", "2.0.0"),
            ],
        );
        assert!(report.contains("v2.0.0"), "{report}");
        assert_eq!(host.process_runs().len(), 1, "one tag per repo and version");
    }

    #[test]
    fn missing_capability_skips_tagging_without_failure() {
        let host =
            openidea_plugin::mock::MockHost::install().with_capabilities(&["vcs.read"]);
        host.add_file("package.json", "{\"version\": \"1.4.0\"}");
        let report = tag_upgraded_files(
            &host::invoking_project().unwrap(),
            &[change("package.json", "1.4.0", "1.5.0")],
        );
        assert!(report.contains("未打标签"), "{report}");
        assert!(host.process_runs().is_empty());
    }

    #[test]
    fn git_failure_is_reported_without_blocking_other_tags() {
        let host = tagged_host();
        host.on_process("git", |args, _| {
            if args.iter().any(|a| a == "v1.3.0") {
                Ok(openidea_plugin::ProcessOutput {
                    status: Some(128),
                    stdout: "fatal: tag already exists".into(),
                    stderr: String::new(),
                })
            } else {
                Ok(openidea_plugin::ProcessOutput {
                    status: Some(0),
                    stdout: String::new(),
                    stderr: String::new(),
                })
            }
        });
        let report = tag_upgraded_files(
            &host::invoking_project().unwrap(),
            &[
                change("package.json", "1.4.0", "1.5.0"),
                change("src-tauri/Cargo.toml", "1.2.3", "1.3.0"),
            ],
        );
        assert!(report.contains("已打标签"), "{report}");
        assert!(report.contains("打标签失败"), "{report}");
        assert!(report.contains("tag already exists"), "{report}");
        assert_eq!(host.process_runs().len(), 2);
    }

    #[test]
    fn upgrade_button_creates_tags_for_selected_projects() {
        let host = tagged_host();
        let mut plugin = Main::default();
        let invocation = host.invocation();
        plugin.render(VIEW_ID, None, &invocation).unwrap();
        plugin
            .handle(VIEW_ID, ViewEvent::Button("patch".into()), &invocation)
            .unwrap();
        let runs = host.process_runs();
        assert_eq!(runs.len(), 2, "runs = {runs:?}");
        assert!(runs[0].args.iter().any(|a| a == "v1.4.1"));
        assert!(runs[1].args.iter().any(|a| a == "v1.2.4"));
    }
}
