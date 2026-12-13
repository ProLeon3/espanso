//! 托盘和命令行共用管理服务。命令行也可在配置出错、主程序无法启动时恢复备份。
use super::{CliModule, CliModuleArgs};
use anyhow::Result;
use espanso_manager::Manager;
use std::path::Path;

pub fn new() -> CliModule {
    CliModule {
        requires_paths: true,
        subcommand: "manager".into(),
        entry: manager_main,
        ..Default::default()
    }
}

pub fn open(config: &Path, manager: &mut Option<Manager>) -> Result<()> {
    if manager.is_none() {
        *manager = Some(Manager::start(config)?);
    }
    if let Some(server) = manager {
        opener::open(server.url())?;
    }
    Ok(())
}

fn manager_main(args: CliModuleArgs) -> i32 {
    let paths = args.paths.expect("missing paths");
    let no_open = args
        .cli_args
        .expect("missing cli args")
        .is_present("no-open");
    if let Err(err) = run(&paths.config, no_open) {
        eprintln!("无法启动配置管理: {err:#}");
        return 1;
    }
    0
}

fn run(config: &Path, no_open: bool) -> Result<()> {
    crate::config::populate_default_config(config)?;
    let manager = Manager::start(config)?;
    if no_open {
        println!("{}", manager.url());
    } else {
        opener::open(manager.url())?;
    }
    println!("配置管理已启动，按 Ctrl+C 结束本次会话。");
    loop {
        std::thread::park();
    }
}
