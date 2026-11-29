//! Typed publish/subscribe bus. Any `'static + Send + Sync` type can be an event.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

type Handler = Arc<dyn Fn(&dyn Any) + Send + Sync>;

/// Handle returned by [`EventBus::subscribe`]; pass it to [`EventBus::unsubscribe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Subscription(TypeId, u64);

#[derive(Default, Clone)]
pub struct EventBus {
    inner: Arc<Mutex<Inner>>,
}

#[derive(Default)]
struct Inner {
    next_id: u64,
    handlers: HashMap<TypeId, Vec<(u64, Handler)>>,
}

impl EventBus {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn subscribe<E: Any>(&self, handler: impl Fn(&E) + Send + Sync + 'static) -> Subscription {
        let mut inner = self.inner.lock().unwrap();
        inner.next_id += 1;
        let id = inner.next_id;
        let wrapped: Handler = Arc::new(move |event: &dyn Any| {
            if let Some(e) = event.downcast_ref::<E>() {
                handler(e);
            }
        });
        inner
            .handlers
            .entry(TypeId::of::<E>())
            .or_default()
            .push((id, wrapped));
        Subscription(TypeId::of::<E>(), id)
    }

    pub fn unsubscribe(&self, sub: Subscription) {
        if let Some(list) = self.inner.lock().unwrap().handlers.get_mut(&sub.0) {
            list.retain(|(id, _)| *id != sub.1);
        }
    }

    /// Delivers `event` to every subscriber. Handlers run outside the lock, so they may
    /// publish or subscribe themselves. A panicking handler does not stop the others.
    pub fn publish<E: Any>(&self, event: E) {
        let handlers: Vec<Handler> = self
            .inner
            .lock()
            .unwrap()
            .handlers
            .get(&TypeId::of::<E>())
            .map(|list| list.iter().map(|(_, h)| h.clone()).collect())
            .unwrap_or_default();
        for handler in handlers {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler(&event)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Ping(usize);

    #[test]
    fn delivers_events_and_survives_a_panicking_handler() {
        let bus = EventBus::new();
        let hits = Arc::new(AtomicUsize::new(0));
        bus.subscribe::<Ping>(|_| panic!("boom"));
        let h = hits.clone();
        bus.subscribe::<Ping>(move |p| {
            h.fetch_add(p.0, Ordering::SeqCst);
        });
        bus.publish(Ping(2));
        bus.publish(7u8); // different type: not delivered
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn unsubscribe_stops_delivery() {
        let bus = EventBus::new();
        let hits = Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        let sub = bus.subscribe::<Ping>(move |_| {
            h.fetch_add(1, Ordering::SeqCst);
        });
        bus.unsubscribe(sub);
        bus.publish(Ping(1));
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }
}
