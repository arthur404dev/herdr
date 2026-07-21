#[derive(Clone, Default)]
pub struct EventHub {
    inner: std::sync::Arc<EventHubInner>,
}

#[derive(Default)]
struct EventHubInner {
    state: std::sync::Mutex<EventHubState>,
    tcp_listener_subscribers: std::sync::atomic::AtomicUsize,
    app_event_tx: std::sync::Mutex<Option<tokio::sync::mpsc::Sender<crate::events::AppEvent>>>,
}

pub(crate) struct TcpListenerDemand {
    inner: std::sync::Arc<EventHubInner>,
}

impl Drop for TcpListenerDemand {
    fn drop(&mut self) {
        self.inner
            .tcp_listener_subscribers
            .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        self.inner.wake_listener_reconciler();
    }
}

impl EventHubInner {
    fn wake_listener_reconciler(&self) {
        if let Ok(sender) = self.app_event_tx.lock() {
            if let Some(sender) = sender.as_ref() {
                let _ = sender.try_send(crate::events::AppEvent::PaneTcpListenerDemandChanged);
            }
        }
    }
}

#[derive(Default)]
struct EventHubState {
    next_sequence: u64,
    events: Vec<(u64, crate::api::schema::EventEnvelope)>,
}

impl EventHub {
    const MAX_EVENTS: usize = 512;

    pub fn push(&self, event: crate::api::schema::EventEnvelope) {
        let Ok(mut state) = self.inner.state.lock() else {
            return;
        };
        state.next_sequence += 1;
        let sequence = state.next_sequence;
        state.events.push((sequence, event));
        let overflow = state.events.len().saturating_sub(Self::MAX_EVENTS);
        if overflow > 0 {
            state.events.drain(0..overflow);
        }
    }

    pub fn events_after(&self, sequence: u64) -> Vec<(u64, crate::api::schema::EventEnvelope)> {
        let Ok(state) = self.inner.state.lock() else {
            return Vec::new();
        };
        state
            .events
            .iter()
            .filter(|(event_sequence, _)| *event_sequence > sequence)
            .cloned()
            .collect()
    }

    pub fn current_sequence(&self) -> u64 {
        let Ok(state) = self.inner.state.lock() else {
            return 0;
        };
        state.next_sequence
    }

    pub(crate) fn set_app_event_sender(
        &self,
        sender: tokio::sync::mpsc::Sender<crate::events::AppEvent>,
    ) {
        if let Ok(mut app_event_tx) = self.inner.app_event_tx.lock() {
            *app_event_tx = Some(sender);
        }
    }

    pub(crate) fn acquire_tcp_listener_demand(&self) -> TcpListenerDemand {
        self.inner
            .tcp_listener_subscribers
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.inner.wake_listener_reconciler();
        TcpListenerDemand {
            inner: self.inner.clone(),
        }
    }

    pub(crate) fn tcp_listener_demanded(&self) -> bool {
        self.inner
            .tcp_listener_subscribers
            .load(std::sync::atomic::Ordering::Relaxed)
            > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::schema::{EventData, EventEnvelope, EventKind};

    #[test]
    fn tcp_listener_demand_tracks_lease_lifetime() {
        let hub = EventHub::default();
        assert!(!hub.tcp_listener_demanded());
        let demand = hub.acquire_tcp_listener_demand();
        assert!(hub.tcp_listener_demanded());
        drop(demand);
        assert!(!hub.tcp_listener_demanded());
    }

    #[test]
    fn events_after_preserves_push_order_and_monotonic_sequences() {
        let hub = EventHub::default();
        let event = |revision| EventEnvelope {
            event: EventKind::PaneOutputChanged,
            data: EventData::PaneOutputChanged {
                pane_id: "w1:p1".into(),
                workspace_id: "w1".into(),
                revision,
            },
        };

        hub.push(event(10));
        hub.push(event(20));
        hub.push(event(30));

        assert_eq!(hub.current_sequence(), 3);
        assert_eq!(hub.events_after(1), vec![(2, event(20)), (3, event(30))]);
    }
}
