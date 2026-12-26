use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use tokio::sync::broadcast;

#[derive(Clone)]
pub enum MirrorEvent {
    Frame(Arc<Vec<u8>>),
    Stopped,
}

pub struct MirrorState {
    active: AtomicBool,
    latest: RwLock<Option<Arc<Vec<u8>>>>,
    tx: broadcast::Sender<MirrorEvent>,
}

impl MirrorState {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(4);
        Self {
            active: AtomicBool::new(false),
            latest: RwLock::new(None),
            tx,
        }
    }

    /// Returns `true` if a new mirror session just started (transition false -> true).
    pub fn push_frame(&self, bytes: Vec<u8>) -> bool {
        let arc = Arc::new(bytes);
        if let Ok(mut g) = self.latest.write() {
            *g = Some(Arc::clone(&arc));
        }
        let was_active = self.active.swap(true, Ordering::AcqRel);
        let _ = self.tx.send(MirrorEvent::Frame(arc));
        !was_active
    }

    pub fn stop(&self) {
        let was_active = self.active.swap(false, Ordering::AcqRel);
        if let Ok(mut g) = self.latest.write() {
            *g = None;
        }
        if was_active {
            let _ = self.tx.send(MirrorEvent::Stopped);
        }
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub fn latest_frame(&self) -> Option<Arc<Vec<u8>>> {
        self.latest.read().ok().and_then(|g| g.clone())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<MirrorEvent> {
        self.tx.subscribe()
    }
}
