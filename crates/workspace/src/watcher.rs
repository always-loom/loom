//! Menandai indeks untuk dipindai ulang setelah perubahan filesystem.
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

pub(crate) struct Invalidation {
    _watcher: RecommendedWatcher,
    dirty: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
}

impl Invalidation {
    pub(crate) fn watch(root: &Path) -> notify::Result<Self> {
        let dirty = Arc::new(AtomicBool::new(true));
        let flag = dirty.clone();
        let failed = Arc::new(AtomicBool::new(false));
        let failed_flag = failed.clone();
        let mut watcher = notify::recommended_watcher(move |result: notify::Result<Event>| {
            if result.is_err() {
                failed_flag.store(true, Ordering::Release);
            }
            if !matches!(result, Ok(event) if matches!(event.kind, EventKind::Access(_))) {
                flag.store(true, Ordering::Release);
            }
        })?;
        watcher.watch(root, RecursiveMode::Recursive)?;
        Ok(Self {
            _watcher: watcher,
            dirty,
            failed,
        })
    }

    pub(crate) fn changed(&self) -> bool {
        self.failed.load(Ordering::Acquire) || self.dirty.swap(false, Ordering::AcqRel)
    }
}
