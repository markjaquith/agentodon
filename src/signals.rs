use anyhow::Result;
use signal_hook::{
    consts::{SIGHUP, SIGINT, SIGTERM},
    low_level::unregister,
};
use std::sync::{Arc, atomic::AtomicBool};

/// RAII registration: the caller owns both cancellation and signal cleanup.
pub struct Signals {
    pub stopped: Arc<AtomicBool>,
    ids: Vec<signal_hook::SigId>,
}
impl Signals {
    pub fn new() -> Result<Self> {
        let stopped = Arc::new(AtomicBool::new(false));
        let mut result = Self {
            stopped,
            ids: Vec::new(),
        };
        for signal in [SIGTERM, SIGINT, SIGHUP] {
            result
                .ids
                .push(signal_hook::flag::register(signal, result.stopped.clone())?);
        }
        Ok(result)
    }
}
impl Drop for Signals {
    fn drop(&mut self) {
        for id in self.ids.drain(..) {
            unregister(id);
        }
    }
}
