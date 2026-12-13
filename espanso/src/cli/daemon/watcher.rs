/*
 * This file is part of espanso.
 *
 * Copyright (C) 2019-2021 Federico Terzi
 *
 * espanso is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * espanso is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with espanso.  If not, see <https://www.gnu.org/licenses/>.
 */

use std::{path::Path, time::Duration};

use notify::{DebouncedEvent, RecommendedWatcher, RecursiveMode, Watcher};

use anyhow::Result;
use crossbeam::{channel::Sender, select};
use log::{error, info, warn};

const WATCHER_NOTIFY_DELAY_MS: u64 = 500;
const WATCHER_DEBOUNCE_DURATION_MS: u64 = 1000;

pub fn initialize_and_spawn(config_dir: &Path, watcher_notify: Sender<()>) -> Result<()> {
    let config_dir = config_dir.to_path_buf();

    let (debounce_tx, debounce_rx) = crossbeam::channel::unbounded();

    std::thread::Builder::new()
        .name("watcher".to_string())
        .spawn(move || {
            watcher_main(&config_dir, debounce_tx);
        })?;

    std::thread::Builder::new()
        .name("watcher-debouncer".to_string())
        .spawn(move || {
            debouncer_main(debounce_rx, &watcher_notify);
        })?;

    Ok(())
}

fn watch(
    config_dir: &Path,
) -> Result<(
    RecommendedWatcher,
    std::sync::mpsc::Receiver<DebouncedEvent>,
)> {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut watcher: RecommendedWatcher =
        Watcher::new(tx, Duration::from_millis(WATCHER_NOTIFY_DELAY_MS))?;
    watcher.watch(config_dir, RecursiveMode::Recursive)?;
    Ok((watcher, rx))
}

fn should_reload(event: &DebouncedEvent) -> bool {
    let path = match event {
        DebouncedEvent::Create(path)
        | DebouncedEvent::Write(path)
        | DebouncedEvent::Remove(path)
        | DebouncedEvent::Rename(_, path) => path,
        _ => return false,
    };
    // 创建备份目录也会收到文件系统事件，只有最终的配置文件需要重载。
    if path
        .components()
        .any(|part| part.as_os_str() == espanso_manager::BACKUPS)
    {
        return false;
    }
    match path.extension() {
        None => true,
        Some(ext) => {
            (ext.eq_ignore_ascii_case("yml") || ext.eq_ignore_ascii_case("yaml"))
                && !is_file_hidden(path)
        }
    }
}

fn watcher_main(config_dir: &Path, debounce_tx: Sender<()>) {
    let (_watcher, rx) = watch(config_dir).expect("unable to start file watcher");
    info!("watching for changes in path: {}", config_dir.display());
    for event in rx {
        if should_reload(&event) && debounce_tx.send(()).is_err() {
            error!("unable to send watcher file changed event to debouncer");
            return;
        }
    }
    warn!("configuration watcher disconnected");
}

fn debouncer_main(debounce_rx: crossbeam::channel::Receiver<()>, watcher_notify: &Sender<()>) {
    let mut has_received_event = false;

    loop {
        select! {
          recv(debounce_rx) -> _ => {
            has_received_event = true;
          },
          default(Duration::from_millis(WATCHER_DEBOUNCE_DURATION_MS)) => {
            if has_received_event {
              if let Err(error) = watcher_notify.send(()) {
                error!("unable to send watcher file changed event: {error}");
              }
            }

            has_received_event = false;
          },
        }
    }
}

fn is_file_hidden(path: &Path) -> bool {
    let starts_with_dot = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .starts_with('.');

    starts_with_dot || has_hidden_attribute(path)
}

#[cfg(windows)]
fn has_hidden_attribute(path: &Path) -> bool {
    use std::os::windows::prelude::*;
    let metadata = std::fs::metadata(path);
    if metadata.is_err() {
        return false;
    }
    let attributes = metadata.unwrap().file_attributes();

    (attributes & 0x2) > 0
}

#[cfg(not(windows))]
fn has_hidden_attribute(_: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_save_reaches_config_watcher() {
        // 使用实际系统的文件事件，覆盖管理器同目录替换已有 YAML 的写入方式。
        let root = tempdir::TempDir::new("espanso-watch").unwrap();
        let target = root.path().join("base.yml");
        let pending = root.path().join(".pending.tmp");
        std::fs::write(&target, "matches: []").unwrap();
        let (_watcher, rx) = watch(root.path()).unwrap();
        std::fs::write(&pending, "matches: [] # changed").unwrap();
        std::fs::rename(pending, &target).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        loop {
            let event = rx
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .unwrap();
            if should_reload(&event) {
                break;
            }
        }
        let backup = root.path().join(espanso_manager::BACKUPS).join("match");
        assert!(!should_reload(&DebouncedEvent::Create(backup)));
    }
}
