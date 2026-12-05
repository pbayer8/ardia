use std::path::Path;
use std::sync::Arc;

use super::PluginService;

pub const BACKGROUND_KEEPS_PLUGINS: &str =
    "This Ardia runs in the background on your own plugins folder, so it doesn't remove plugins.";

pub fn inside(entry: &Path, data_dir: &Path) -> bool {
    let parent = entry.parent().and_then(|p| std::fs::canonicalize(p).ok());
    let root = std::fs::canonicalize(data_dir).ok();
    parent
        .zip(root)
        .is_some_and(|(parent, root)| parent.starts_with(root))
}

pub fn watched_roots(user_root: &Path) -> Vec<String> {
    let mut roots = vec![user_root.to_string_lossy().into_owned()];
    if let Ok(entries) = std::fs::read_dir(user_root) {
        for entry in entries.flatten() {
            let path = entry.path();
            let linked = std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink());
            if let Some(target) = linked.then(|| std::fs::canonicalize(&path).ok()).flatten() {
                let shown = target.to_string_lossy().into_owned();
                if !roots.contains(&shown) {
                    roots.push(shown);
                }
            }
        }
    }
    roots.sort();
    roots
}

impl PluginService {
    pub fn watch_folders(&self) {
        let me = self.me.clone();
        let telemetry = ardia_telemetry::scope::Carried::here();
        let watcher = Arc::new(crate::folder_watch::FolderWatcher::new(Box::new(
            move |_changed| {
                if let Some(service) = me.upgrade() {
                    telemetry.run(|| service.folders_changed());
                }
            },
        )));
        watcher.watch(watched_roots(&self.folders.user_root()));
        let before = {
            let mut state = self.state.lock();
            if state.stopped {
                drop(state);
                watcher.stop();
                return;
            }
            state.folder_watch.replace(watcher)
        };
        drop(before);
    }

    pub fn watching_folders(&self) -> bool {
        let watcher = self.state.lock().folder_watch.clone();
        watcher.is_some_and(|w| w.watching())
    }

    #[cfg(test)]
    pub(crate) fn folder_events(&self) -> u64 {
        self.state.lock().folder_events
    }

    pub fn stop_watching_folders(&self) {
        let watcher = self.state.lock().folder_watch.take();
        if let Some(watcher) = watcher {
            watcher.stop();
        }
    }

    fn folders_changed(&self) {
        if self.state.lock().stopped {
            return;
        }
        #[cfg(test)]
        {
            self.state.lock().folder_events += 1;
        }
        ardia_telemetry::counts::count("plugin_folder_rescans");
        self.rescan();
        let watcher = self.state.lock().folder_watch.clone();
        if let Some(watcher) = watcher {
            watcher.watch(watched_roots(&self.folders.user_root()));
        }
    }
}
