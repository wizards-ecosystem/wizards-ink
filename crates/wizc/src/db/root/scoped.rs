//! Uses of a database: each request bound during one gets a private root released at its end.
//! A use opened inside another joins it, so its helpers share roots and results.

use std::cell::RefCell;
use std::sync::Arc;

use crate::compiler_control::CompilerError;
use crate::db::accounting::ArenaStore;
use crate::db::operation::{Bindings, Bound, Request};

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

    /// `request`'s binding to `store` in the open use, made on first bind; `None` outside a use.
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

/// A use, opened or joined; dropping the opening one releases its roots and ledgers.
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
