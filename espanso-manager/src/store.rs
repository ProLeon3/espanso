//! 文件访问边界、乐观并发检查和逐文件历史记录。
use crate::model::{self, Action, Change};
use anyhow::{bail, ensure, Context, Result};
use fs2::FileExt;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tempfile::Builder;
use walkdir::WalkDir;

pub const BACKUPS: &str = ".espanso-backups";
const SIZE_LIMIT: u64 = 8 * 1024 * 1024;

fn check_component(name: &str) -> Result<()> {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    ensure!(
        !name.starts_with('.')
            && !name.ends_with([' ', '.'])
            && !name.is_empty()
            && !name.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
            && !name.chars().any(char::is_control)
            && !matches!(
                stem.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            && !(stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.ends_with(|c: char| c.is_ascii_digit())),
        "文件名无效"
    );
    Ok(())
}

fn check_path(relative: &str) -> Result<()> {
    let mut parts = relative.split('/');
    match parts.next() {
        Some("match") => ensure!(
            parts
                .clone()
                .next()
                .is_some_and(|s| !s.eq_ignore_ascii_case("packages")),
            "扩展包只读"
        ),
        Some("config") => ensure!(parts.clone().count() == 1, "应用设置不能使用子目录"),
        _ => bail!("不支持的配置路径"),
    }
    for part in parts {
        check_component(part)?;
    }
    ensure!(
        matches!(
            Path::new(relative).extension().and_then(|e| e.to_str()),
            Some("yml" | "yaml")
        ),
        "只支持 .yml 和 .yaml 文件"
    );
    Ok(())
}

fn linked(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // NTFS 目录联接也能指向用户配置之外的位置。
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

// 每一级都检查，包括当前不存在的目标和备份目录；不跟随链接。
fn resolve(root: &Path, relative: &str) -> Result<PathBuf> {
    let mut path = root.to_owned();
    for name in relative.split('/') {
        path.push(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) => ensure!(!linked(&meta), "无法管理链接文件或链接目录"),
            Err(e) if e.kind() == ErrorKind::NotFound => break,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(root.join(relative))
}

// 按字节读取。编码损坏的文件也要能计算版本、备份并被恢复操作覆盖。
fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::metadata(path) {
        Ok(meta) => ensure!(
            meta.is_file() && meta.len() <= SIZE_LIMIT,
            "仅支持不超过 8 MiB 的常规文件"
        ),
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    }
    Ok(Some(fs::read(path)?))
}

fn text(raw: &[u8]) -> Result<&str> {
    std::str::from_utf8(raw).context("无法读取 UTF-8 文件")
}

fn revision(raw: &[u8]) -> String {
    format!("{:x}", Sha256::digest(raw))
}

fn backup_name(path: &str, stamp: &str) -> Result<String> {
    ensure!(
        stamp.parse::<u64>().is_ok() && stamp.bytes().all(|c| c.is_ascii_digit()),
        "备份编号无效"
    );
    Ok(format!("{BACKUPS}/{path}.{stamp}.bak"))
}

pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn new(root: &Path) -> Result<Self> {
        Ok(Self {
            root: root.canonicalize().context("找不到配置目录")?,
        })
    }

    fn list(&self, dir: &str) -> Result<Vec<String>> {
        let base = resolve(&self.root, dir)?;
        if !base.exists() {
            return Ok(vec![]);
        }
        let mut paths = vec![];
        let depth = if dir == "config" { 1 } else { usize::MAX };
        for item in WalkDir::new(&base)
            .max_depth(depth)
            .into_iter()
            .filter_entry(|entry| {
                entry.depth() == 0
                    || !(entry.file_name().to_string_lossy().starts_with('.')
                        || dir == "match"
                            && entry.depth() == 1
                            && entry.file_name().eq_ignore_ascii_case("packages"))
            })
        {
            let item = item?;
            if !item.file_type().is_file() {
                continue;
            }
            let relative = item.path().strip_prefix(&base)?;
            if let Some(path) = relative
                .to_str()
                .filter(|p| !p.contains('\\') || cfg!(windows))
            {
                paths.push(path.replace('\\', "/"));
            }
        }
        paths.sort();
        Ok(paths)
    }

    pub fn state(&self) -> Result<Value> {
        let mut files = vec![];
        let mut backups = vec![];
        for dir in ["match", "config"] {
            for name in self.list(dir)? {
                let path = format!("{dir}/{name}");
                if check_path(&path).is_err() {
                    continue;
                }
                let raw = read(&resolve(&self.root, &path)?);
                let mut view = match raw {
                    Ok(Some(ref raw)) => {
                        let mut item = text(raw)
                            .and_then(|raw| model::describe(&path, raw))
                            .unwrap_or_else(|e| json!({"error":format!("{e:#}")}));
                        item["revision"] = json!(revision(raw));
                        item
                    }
                    Ok(None) => continue,
                    Err(err) => json!({"error": format!("{err:#}")}),
                };
                view["path"] = json!(path);
                files.push(view);
            }
        }
        for name in self.list(BACKUPS)? {
            let Some((path, stamp)) = name.strip_suffix(".bak").and_then(|s| s.rsplit_once('.'))
            else {
                continue;
            };
            if check_path(path).is_ok() && backup_name(path, stamp).is_ok() {
                backups.push(json!({"path":path,"backup":stamp}));
            }
        }
        backups.sort_by(|a, b| b["backup"].as_str().cmp(&a["backup"].as_str()));
        Ok(json!({"files":files, "backups":backups}))
    }

    pub fn change(&self, request: Change) -> Result<()> {
        let Change {
            path,
            revision: expected,
            action,
        } = request;
        check_path(&path)?;
        let target = resolve(&self.root, &path)?;
        let history = resolve(&self.root, BACKUPS)?;
        fs::create_dir_all(&history)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(resolve(&self.root, &format!("{BACKUPS}/write.lock"))?)?;
        lock.try_lock_exclusive()
            .context("正在保存另一项修改，请稍后再试")?;
        let old = read(&target)?;
        ensure!(
            expected == old.as_deref().map(revision),
            "文件已被其他窗口修改或同名文件已存在，请刷新后重试"
        );
        if old.is_none() && path.starts_with("match/") {
            ensure!(
                !path.rsplit('/').next().unwrap_or_default().starts_with('_')
                    || matches!(action, Action::Restore { .. }),
                "新文件不能以下划线开头，Espanso 默认会跳过它"
            );
        }
        let new = if let Action::Restore { backup } = action {
            let source = resolve(&self.root, &backup_name(&path, &backup)?)?;
            Some(read(&source)?.context("找不到这份备份")?)
        } else {
            // 只有编辑才要求当前文件可读；恢复备份时允许覆盖已损坏的文件。
            let current = old.as_deref().map(text).transpose()?;
            if let Some(raw) = current {
                model::validate(&path, raw)?;
            }
            model::update(&path, current, action)?.map(String::into_bytes)
        };
        if let Some(raw) = &new {
            ensure!(raw.len() as u64 <= SIZE_LIMIT, "保存后的文件超过 8 MiB");
            model::validate(&path, text(raw)?)?;
        }
        if new == old {
            return Ok(());
        }

        if let Some(raw) = &old {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)?
                .as_nanos()
                .to_string();
            let backup = resolve(&self.root, &backup_name(&path, &stamp)?)?;
            let parent = backup.parent().context("备份路径无效")?;
            fs::create_dir_all(parent)?;
            let mut file = Builder::new().suffix(".tmp").tempfile_in(parent)?;
            file.write_all(raw)?;
            file.as_file().sync_all()?;
            file.persist_noclobber(&backup)
                .context("备份失败，已停止保存")?;
        }

        let unchanged = || -> Result<()> {
            ensure!(
                read(&resolve(&self.root, &path)?)? == old,
                "保存时文件发生变化，请刷新后重试"
            );
            Ok(())
        };
        if let Some(raw) = new {
            // 恢复备份时原目录可能已被删除。路径各级已校验，缺失的目录直接补建。
            let parent = target.parent().context("配置路径无效")?;
            fs::create_dir_all(parent)?;
            // 同目录原子替换，临时文件扩展名不会触发 Espanso 重载。
            let mut file = Builder::new().suffix(".tmp").tempfile_in(parent)?;
            file.write_all(&raw)?;
            if old.is_some() {
                let permissions = fs::metadata(&target)?.permissions();
                ensure!(!permissions.readonly(), "文件为只读");
                file.as_file().set_permissions(permissions)?;
            }
            file.as_file().sync_all()?;
            unchanged()?;
            if old.is_some() {
                file.persist(&target)?;
            } else {
                file.persist_noclobber(&target)?;
            }
        } else {
            unchanged()?;
            fs::remove_file(&target)?;
        }
        Ok(())
    }
}
