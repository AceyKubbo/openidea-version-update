//! 工程版本升级：识别当前工程中的版本文件，并一键批量升级。
//!
//! 核心逻辑移植自 oh-my-gitty 的 `src-tauri/src/version.rs`，
//! 把 std::fs 换成 IDE 宿主提供的项目文件读写能力（project.read / project.write）。

use openidea_plugin::{
    Error, Invocation, NotificationLevel, PickItem, Plugin, host, register_plugin,
};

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

/// 按每个文件各自的目标版本预览变更（只读），用于确认弹窗。
/// `targets` 的每项为 (路径, 格式, 目标版本)。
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

fn parse_kind(format: &str) -> Kind {
    match format {
        "toml" => Kind::Toml,
        "yaml" => Kind::Yaml,
        _ => Kind::Json,
    }
}

#[derive(Default)]
pub struct Main;

impl Plugin for Main {
    fn run_command(
        &mut self,
        id: &str,
        _ctx: &Invocation,
        _arg: Option<&str>,
    ) -> Result<Option<String>, Error> {
        match id {
            "bump-version" => self.bump_version(),
            "show-versions" => self.show_versions(),
            _ => Err(format!("未知命令: {id}").into()),
        }
    }
}

impl Main {
    fn project(&self) -> Result<host::Project, Error> {
        host::invoking_project().ok_or_else(|| Error::from("当前没有打开的项目"))
    }

    /// 列出识别到的版本文件（只读）。每个包管理文件视为一个独立工程，分别展示其版本。
    fn show_versions(&self) -> Result<Option<String>, Error> {
        let project = self.project()?;
        let fs = HostFs { project: &project };
        let files = detect_version_files(&fs);
        if files.is_empty() {
            host::notify(
                NotificationLevel::Warning,
                "工程版本升级",
                "未检测到可识别的版本文件。",
            );
            return Ok(Some("未检测到可识别的版本文件".into()));
        }
        let mut lines = Vec::with_capacity(files.len() + 1);
        lines.push(format!(
            "检测到 {} 个工程（包管理文件），可分别升级：",
            files.len()
        ));
        for (i, f) in files.iter().enumerate() {
            lines.push(format!(
                "{}. {} ({})  当前版本 {}",
                i + 1,
                f.path,
                f.format,
                f.version
            ));
        }
        let body = lines.join("\n");
        host::notify(NotificationLevel::Info, "工程版本升级", &body);
        Ok(Some(body))
    }

    /// 每个包管理文件视为一个独立工程：先勾选要升级的工程，再按各自版本升级。
    fn bump_version(&self) -> Result<Option<String>, Error> {
        let project = self.project()?;
        let fs = HostFs { project: &project };
        let files = detect_version_files(&fs);
        if files.is_empty() {
            host::notify(
                NotificationLevel::Warning,
                "工程版本升级",
                "未检测到可识别的版本文件。",
            );
            return Err("未检测到可识别的版本文件".into());
        }

        // 1. 让用户勾选要升级的工程（每个包管理文件 = 一个工程）。
        let project_items: Vec<PickItem> = files
            .iter()
            .map(|f| {
                PickItem::new(&f.path, &f.path)
                    .description(&format!("当前版本 {} · {}", f.version, f.format))
            })
            .collect();
        let Some(selected) = host::pick_many("选择要升级的工程（包管理文件）", &project_items)?
        else {
            return Ok(None);
        };
        if selected.is_empty() {
            return Ok(None);
        }
        let chosen: Vec<&VersionFile> = files
            .iter()
            .filter(|f| selected.iter().any(|s| s == &f.path))
            .collect();
        if chosen.is_empty() {
            return Ok(None);
        }

        // 2. 选择升级级别。patch/minor/major 时每个工程按自身版本计算；
        //    custom 时所有选中工程统一设为手动输入的目标版本。
        let sample = chosen[0];
        let (major, minor, patch, suffix) =
            parse_version(&sample.version).ok_or("版本号格式无法识别")?;
        let preview = |level: &str| {
            apply_level(major, minor, patch, &suffix, level)
                .unwrap_or_else(|_| sample.version.clone())
        };
        let level_items = [
            PickItem::new("patch", "修订版本 (Patch)").description(&format!(
                "示例 {} → {}；每个工程按自身版本 +patch",
                sample.version,
                preview("patch")
            )),
            PickItem::new("minor", "次版本 (Minor)").description(&format!(
                "示例 {} → {}；每个工程按自身版本 +minor",
                sample.version,
                preview("minor")
            )),
            PickItem::new("major", "主版本 (Major)").description(&format!(
                "示例 {} → {}；每个工程按自身版本 +major",
                sample.version,
                preview("major")
            )),
            PickItem::new("custom", "自定义版本号 (Custom)")
                .description("所有选中工程统一设为手动输入的目标版本"),
        ];
        let Some(level) = host::pick("选择升级级别", &level_items)? else {
            return Ok(None);
        };

        // 3. 计算每个选中工程各自的目标版本。
        let targets: Vec<(&str, &str, String)> = if level == "custom" {
            let Some(input) = host::input("输入目标版本号（如 2.0.0）", Some(&sample.version))?
            else {
                return Ok(None);
            };
            let trimmed = input.trim();
            if parse_version(trimmed).is_none() {
                return Err("目标版本号格式无法识别，请使用 x.y 或 x.y.z".into());
            }
            chosen
                .iter()
                .map(|f| (f.path.as_str(), f.format, trimmed.to_string()))
                .collect()
        } else {
            let mut out = Vec::with_capacity(chosen.len());
            for f in &chosen {
                let (a, b, c, s) = parse_version(&f.version).ok_or("版本号格式无法识别")?;
                out.push((f.path.as_str(), f.format, apply_level(a, b, c, &s, &level)?));
            }
            out
        };
        let target_refs: Vec<(&str, &str, &str)> = targets
            .iter()
            .map(|(path, format, target)| (*path, *format, target.as_str()))
            .collect();

        // 4. 预览每个工程的变更并确认。
        let changes_preview = build_changes(&fs, &target_refs);
        if changes_preview.is_empty() {
            return Err("没有可升级的版本文件".into());
        }
        let body = format!(
            "即将升级 {} 个工程（包管理文件）：\n{}",
            changes_preview.len(),
            format_changes(&changes_preview)
        );
        if !host::confirm("确认升级版本", &body)? {
            return Ok(None);
        }

        // 5. 只写入选中的工程。
        let changes = apply_targets(&fs, &target_refs)?;
        let summary = format!(
            "版本已升级（更新 {} 个工程/文件）：\n{}",
            changes.len(),
            format_changes(&changes)
        );
        host::notify(NotificationLevel::Info, "工程版本升级", &summary);
        Ok(Some(summary))
    }
}

register_plugin!(Main);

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
    fn bump_command_picks_level_and_updates_project() {
        let host = openidea_plugin::mock::MockHost::install();
        host.add_file("package.json", "{\n  \"version\": \"1.4.0\"\n}\n");
        host.add_file("Cargo.toml", "[package]\nversion = \"1.4.0\"\n");
        host.answer_next_prompt(Some(&["package.json", "Cargo.toml"])); // pick_many 勾选工程
        host.answer_next_prompt(Some(&["minor"])); // pick 选择次版本
        host.answer_next_prompt(Some(&[])); // confirm 任意 Some 视为确认

        let mut plugin = Main;
        let out = plugin
            .run_command("bump-version", &host.invocation(), None)
            .unwrap()
            .unwrap();
        assert!(out.contains("1.4.0 → 1.5.0"), "summary = {out}");
        assert!(out.contains("更新 2 个工程/文件"), "summary = {out}");
        assert!(
            out.contains("package.json: 1.4.0 → 1.5.0"),
            "summary = {out}"
        );
        assert!(out.contains("Cargo.toml: 1.4.0 → 1.5.0"), "summary = {out}");

        let project = host::invoking_project().unwrap();
        assert_eq!(
            project.read_file("package.json").unwrap(),
            "{\n  \"version\": \"1.5.0\"\n}\n"
        );
    }

    #[test]
    fn bump_command_accepts_custom_version() {
        let host = openidea_plugin::mock::MockHost::install();
        host.add_file("package.json", "{\n  \"version\": \"1.4.0\"\n}\n");
        host.add_file("Cargo.toml", "[package]\nversion = \"1.4.0\"\n");
        host.answer_next_prompt(Some(&["package.json", "Cargo.toml"])); // pick_many 勾选工程
        host.answer_next_prompt(Some(&["custom"])); // pick 自定义版本号
        host.answer_next_prompt(Some(&["2.1.0-beta.1"])); // input 目标版本
        host.answer_next_prompt(Some(&[])); // confirm

        let mut plugin = Main;
        let out = plugin
            .run_command("bump-version", &host.invocation(), None)
            .unwrap()
            .unwrap();
        assert!(out.contains("1.4.0 → 2.1.0-beta.1"), "summary = {out}");
        assert!(
            out.contains("package.json: 1.4.0 → 2.1.0-beta.1"),
            "summary = {out}"
        );
        assert!(
            out.contains("Cargo.toml: 1.4.0 → 2.1.0-beta.1"),
            "summary = {out}"
        );

        let project = host::invoking_project().unwrap();
        assert_eq!(
            project.read_file("package.json").unwrap(),
            "{\n  \"version\": \"2.1.0-beta.1\"\n}\n"
        );
        assert_eq!(
            project.read_file("Cargo.toml").unwrap(),
            "[package]\nversion = \"2.1.0-beta.1\"\n"
        );
    }

    #[test]
    fn bump_command_rejects_invalid_custom_version() {
        let host = openidea_plugin::mock::MockHost::install();
        host.add_file("package.json", "{\"version\": \"1.4.0\"}");
        host.answer_next_prompt(Some(&["package.json"])); // pick_many 勾选工程
        host.answer_next_prompt(Some(&["custom"]));
        host.answer_next_prompt(Some(&["v2"]));

        let mut plugin = Main;
        let err = plugin
            .run_command("bump-version", &host.invocation(), None)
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

    #[test]
    fn show_versions_lists_each_project_without_primary() {
        let host = openidea_plugin::mock::MockHost::install();
        host.add_file("package.json", "{\"version\": \"9.8.7\"}");
        host.add_file("Cargo.toml", "[package]\nversion = \"0.9.0\"\n");
        let mut plugin = Main;
        let out = plugin
            .run_command("show-versions", &host.invocation(), None)
            .unwrap()
            .unwrap();
        assert!(out.contains("检测到 2 个工程"), "out = {out}");
        assert!(out.contains("package.json"), "out = {out}");
        assert!(out.contains("9.8.7"), "out = {out}");
        assert!(out.contains("Cargo.toml"), "out = {out}");
        assert!(out.contains("0.9.0"), "out = {out}");
        assert!(!out.contains('★'), "不应再有单一主版本标记，out = {out}");
    }

    #[test]
    fn bump_command_updates_each_project_by_its_own_version() {
        let host = openidea_plugin::mock::MockHost::install();
        host.add_file("package.json", "{\"version\": \"1.4.0\"}");
        host.add_file("Cargo.toml", "[package]\nversion = \"0.9.0\"\n");
        host.answer_next_prompt(Some(&["package.json", "Cargo.toml"])); // pick_many 勾选两个工程
        host.answer_next_prompt(Some(&["minor"])); // pick 次版本
        host.answer_next_prompt(Some(&[])); // confirm

        let mut plugin = Main;
        let out = plugin
            .run_command("bump-version", &host.invocation(), None)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("package.json: 1.4.0 → 1.5.0"),
            "summary = {out}"
        );
        assert!(
            out.contains("Cargo.toml: 0.9.0 → 0.10.0"),
            "summary = {out}"
        );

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
    fn bump_command_only_updates_selected_projects() {
        let host = openidea_plugin::mock::MockHost::install();
        host.add_file("package.json", "{\"version\": \"1.4.0\"}");
        host.add_file("Cargo.toml", "[package]\nversion = \"0.9.0\"\n");
        host.answer_next_prompt(Some(&["package.json"])); // 只勾选前端工程
        host.answer_next_prompt(Some(&["patch"]));
        host.answer_next_prompt(Some(&[])); // confirm

        let mut plugin = Main;
        let out = plugin
            .run_command("bump-version", &host.invocation(), None)
            .unwrap()
            .unwrap();
        assert!(out.contains("更新 1 个工程/文件"), "summary = {out}");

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
    fn bump_command_cancel_selection_writes_nothing() {
        let host = openidea_plugin::mock::MockHost::install();
        host.add_file("package.json", "{\"version\": \"1.4.0\"}");
        host.answer_next_prompt(None); // pick_many 取消

        let mut plugin = Main;
        let out = plugin.run_command("bump-version", &host.invocation(), None).unwrap();
        assert!(out.is_none(), "取消应返回 None");
        assert_eq!(
            host::invoking_project()
                .unwrap()
                .read_file("package.json")
                .unwrap(),
            "{\"version\": \"1.4.0\"}"
        );
    }
}
