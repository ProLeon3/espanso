use crate::path::Paths;

use espanso_engine::process::ConfigPathProvider;

pub struct ConfigPathProviderAdapter<'a> {
    paths: &'a Paths,
}

impl<'a> ConfigPathProviderAdapter<'a> {
    pub fn new(paths: &'a Paths) -> Self {
        Self { paths }
    }
}

impl ConfigPathProvider for ConfigPathProviderAdapter<'_> {
    fn get_config_path(&self) -> &std::path::Path {
        &self.paths.config
    }

    fn open_manager(&self) -> anyhow::Result<()> {
        use espanso_ipc::IPCClient;
        // 配置重载会替换工作进程，由常驻进程持有页面会话。
        crate::ipc::create_ipc_client_to_daemon(&self.paths.runtime)?
            .send_async(crate::ipc::IPCEvent::OpenConfigManager)
    }
}
