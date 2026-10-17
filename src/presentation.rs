//! UI-neutral scheduling boundary. Workers can wake a view without depending on egui.
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone)]
pub(crate) struct Repaint(Arc<dyn Fn(Duration) + Send + Sync>);

impl Repaint {
    pub(crate) fn new(callback: impl Fn(Duration) + Send + Sync + 'static) -> Self {
        Self(Arc::new(callback))
    }
    pub(crate) fn request_repaint(&self) {
        (self.0)(Duration::ZERO);
    }
    pub(crate) fn request_repaint_after(&self, delay: Duration) {
        (self.0)(delay);
    }
}

#[cfg(test)]
impl Default for Repaint {
    fn default() -> Self {
        Self::new(|_| {})
    }
}
