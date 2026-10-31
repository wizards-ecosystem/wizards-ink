//! Uses of a database. A use is one bounded piece of work by a one-shot
//! caller: every request that binds to the database during it gets a root
//! private to the use, and the use's guard releases those roots however the
//! use ends. A use opened inside another joins it, so the helpers a caller runs
//! inside one use share its roots and what they computed.

use std::cell::RefCell;
use std::sync::Arc;

use crate::compiler_control::CompilerError;

use super::super::accounting::ArenaStore;
use super::super::operation::{Bindings, Bound, Request};

/// The bindings of a database's open use; none outside a use.
#[derive(Default)]
pub(crate) struct Uses {
    current: RefCell<Option<Bindings>>,
}

impl Uses {
    pub(crate) fn open(&self) -> Use<'_> {
        let mut current = self.current.borrow_mut();
        let opened = current.is_none();
        if opened {
            *current = Some(Bindings::default());
        }
        Use { uses: self, opened }
    }

    /// `request`'s binding to `store` in the open use, made on its first bind
    /// there; `None` outside any use.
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

/// A use, opened or joined. Dropping the one that opened the bindings releases
/// its requests' roots and ledgers; dropping a joined one leaves them.
#[must_use]
pub(crate) struct Use<'uses> {
    uses: &'uses Uses,
    opened: bool,
}

impl Drop for Use<'_> {
    fn drop(&mut self) {
        if self.opened {
            let ended = self.uses.current.take();
            drop(ended);
        }
    }
}
