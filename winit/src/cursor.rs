use crate::conversion;
use crate::core::mouse;

use rustc_hash::{FxHashMap, FxHashSet};

/// The native cursors of the [`mouse::Icon`]s shown so far.
///
/// Only the event loop can create a native cursor, so a missing one goes out
/// as a [`Request`] and comes back through [`Cache::insert`].
pub struct Cache {
    cursors: FxHashMap<mouse::icon::Id, winit::window::CustomCursor>,
    pending: FxHashSet<mouse::icon::Id>,
    request: Box<dyn FnMut(Request)>,
}

/// A native cursor for the event loop to create.
#[derive(Debug)]
pub struct Request {
    pub id: mouse::icon::Id,
    pub source: winit::window::CustomCursorSource,
}

impl Cache {
    pub fn new(request: impl FnMut(Request) + 'static) -> Self {
        Self {
            cursors: FxHashMap::default(),
            pending: FxHashSet::default(),
            request: Box::new(request),
        }
    }

    /// Returns the native cursor of the [`mouse::Icon`], or requests it once.
    pub fn get(&mut self, icon: &mouse::Icon) -> Option<winit::window::CustomCursor> {
        if let Some(cursor) = self.cursors.get(&icon.id()) {
            return Some(cursor.clone());
        }

        if self.pending.insert(icon.id()) {
            match conversion::custom_cursor(icon) {
                Ok(source) => (self.request)(Request {
                    id: icon.id(),
                    source,
                }),
                Err(error) => log::warn!("Invalid custom cursor {icon:?}: {error}"),
            }
        }

        None
    }

    pub fn insert(&mut self, id: mouse::icon::Id, cursor: winit::window::CustomCursor) {
        let _ = self.pending.remove(&id);
        let _ = self.cursors.insert(id, cursor);
    }
}
