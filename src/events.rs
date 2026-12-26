use crate::model::{HealthStatus, LogClearResult, LogEntry};
use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

pub type HealthMap = HashMap<String, HashMap<String, HealthStatus>>;

#[derive(Debug, Clone)]
pub enum AppEvent {
    EnvironmentSwitched {
        project: String,
        environment: String,
        from: String,
        applied: bool,
    },
    ProxyRestarted,
    ConfigChanged,
    HealthUpdated(HealthMap),
    HealthChanged {
        project: String,
        environment: String,
        status: HealthStatus,
    },
    LogCreated(LogEntry),
    LogsCleared(LogClearResult),
    CaddyStatusChanged,
    SwitchHistoryChanged,
    TraySwitchRequested {
        project: String,
        environment: String,
        from: String,
        addr: String,
        protected: bool,
    },
    TraySwitchFailed {
        project: String,
        environment: String,
        message: String,
    },
    DevTaskChanged {
        project_id: String,
        task_id: String,
    },
    DevLogsChanged,
    DevWorkspaceChanged,
    /// Periodic pulse that asks the window to refresh engine and route status.
    Tick,
}

pub const TICK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);

/// Fan-out from background services to the window. Events are queued on a
/// channel and wake CPUI so that `App::update` can drain them on the UI thread.
#[derive(Clone, Default)]
pub struct EventHub {
    inner: Arc<Hub>,
}

#[derive(Default)]
struct Hub {
    sender: Mutex<Option<Sender<AppEvent>>>,
    waker: Mutex<Option<cpui::Waker>>,
}

impl EventHub {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn subscribe(&self) -> Receiver<AppEvent> {
        let (sender, receiver) = mpsc::channel();
        *self.inner.sender.lock().unwrap() = Some(sender);
        receiver
    }

    pub fn set_waker(&self, waker: cpui::Waker) {
        *self.inner.waker.lock().unwrap() = Some(waker);
    }

    pub fn emit(&self, event: AppEvent) {
        if let Some(sender) = self.inner.sender.lock().unwrap().as_ref() {
            let _ = sender.send(event);
        }
        let waker = self.inner.waker.lock().unwrap().clone();
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_delivered_in_order() {
        let hub = EventHub::new();
        let receiver = hub.subscribe();
        hub.emit(AppEvent::ConfigChanged);
        hub.emit(AppEvent::CaddyStatusChanged);
        assert!(matches!(receiver.try_recv(), Ok(AppEvent::ConfigChanged)));
        assert!(matches!(
            receiver.try_recv(),
            Ok(AppEvent::CaddyStatusChanged)
        ));
        assert!(receiver.try_recv().is_err());
    }
}
