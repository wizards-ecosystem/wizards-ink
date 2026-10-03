//! Uses of a database. A use is one bounded piece of work by a one-shot
//! caller: every request that binds to the database during it gets a root
//! private to the use, and the use's guard releases those roots however the
//! use ends.

use std::cell::RefCell;
use std::sync::Arc;

use crate::compiler_control::CompilerError;

use super::super::accounting::ArenaStore;
use super::super::operation::{Bindings, Bound, Request};

/// The bindings of a database's innermost open use; none outside a use.
#[derive(Default)]
pub(crate) struct Uses {
    current: RefCell<Option<Bindings>>,
}

/// An open use. Dropping it releases its requests' roots and ledgers and
/// restores the use it was opened inside.
#[must_use]
pub(crate) struct Use<'a> {
    uses: &'a Uses,
    outer: Option<Bindings>,
}

impl Uses {
    pub(crate) fn open(&self) -> Use<'_> {
        let outer = self.current.replace(Some(Bindings::default()));
        Use { uses: self, outer }
    }

    /// `request`'s binding to `store` in the innermost open use, made on its
    /// first bind there; `None` outside any use.
    pub(in crate::db) fn bind(
        &self,
        request: &Request,
        store: &Arc<ArenaStore>,
    ) -> Result<Option<Bound>, CompilerError> {
        let mut current = self.current.borrow_mut();
        let Some(bindings) = current.as_mut() else {
            return Ok(None);
        };
        bindings.bind(request, store).map(Some)
    }
}

impl Drop for Use<'_> {
    fn drop(&mut self) {
        let ended = self.uses.current.replace(self.outer.take());
        drop(ended);
    }
}
