//! Tells the user that an agent waits. It is visible on a locked screen too, so it never holds
//! the statement or the name of anything.
//!
//! GNOME lets only the connection that has shown a notification close it, so everything goes
//! through the one that GTK shares in the process.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use gtk::{
    gio::{self, DBusConnection},
    glib::{
        Error,
        variant::{ToVariant, Variant},
    },
};
use query_pass_domain::activity::EntryId;

const TITLE: &str = "An AI agent waits for your answer";
const BODY: &str = "It wants to read from a Prod server. Open query-pass to see the query.";
const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const ANSWER_LIMIT_MS: i32 = 1000;
const CRITICAL: u8 = 2;

/// The open notifications with the numbers that the desktop gave them.
#[derive(Clone, Default)]
pub struct Notifications(Arc<Mutex<HashMap<EntryId, u32>>>);

impl Notifications {
    /// Call it on the main thread. `on_click` runs there when the user clicks a notification.
    pub fn new(on_click: impl Fn() + 'static) -> Self {
        let notifications = Self::default();
        let open = notifications.clone();
        let listening = bus().map(|bus| {
            #[expect(deprecated, reason = "the new form ends together with its handle")]
            bus.signal_subscribe(
                Some(SERVICE),
                Some(SERVICE),
                Some("ActionInvoked"),
                Some(PATH),
                None,
                gio::DBusSignalFlags::NONE,
                move |_, _, _, _, _, parameters| {
                    let number = parameters.try_child_value(0).and_then(|n| n.get::<u32>());
                    if number.is_some_and(|number| open.lock().values().any(|n| *n == number)) {
                        on_click();
                    }
                },
            )
        });
        if let Err(error) = listening {
            tracing::warn!(%error, "clicks on notifications will not be noticed");
        }
        notifications
    }

    pub fn show(&self, id: EntryId) {
        let hints = HashMap::from([("urgency", CRITICAL.to_variant())]);
        let parameters = (
            "query-pass",
            0_u32,
            "",
            TITLE,
            BODY,
            vec!["default", "Open"],
            hints,
            -1_i32,
        );
        let shown = call("Notify", &parameters.to_variant());
        match shown.map(|answer| answer.try_child_value(0).and_then(|n| n.get())) {
            Ok(Some(number)) => {
                self.lock().insert(id, number);
            }
            Ok(None) => tracing::warn!("no notification was shown"),
            Err(error) => tracing::warn!(%error, "no notification was shown"),
        }
    }

    pub fn close(&self, id: EntryId) {
        let number = self.lock().remove(&id);
        let closed = number.map(|number| call("CloseNotification", &(number,).to_variant()));
        // The user may have closed it already.
        if let Some(Err(error)) = closed {
            tracing::debug!(%error, "a notification was not closed");
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<EntryId, u32>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// GTK gives every caller the same connection.
fn bus() -> Result<DBusConnection, Error> {
    gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
}

fn call(method: &str, parameters: &Variant) -> Result<Variant, Error> {
    bus()?.call_sync(
        Some(SERVICE),
        PATH,
        SERVICE,
        method,
        Some(parameters),
        None,
        gio::DBusCallFlags::NONE,
        ANSWER_LIMIT_MS,
        gio::Cancellable::NONE,
    )
}
