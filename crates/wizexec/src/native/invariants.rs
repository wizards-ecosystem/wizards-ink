use wizir::code::Reg;

use crate::interp::value::NativeIntList;

use super::aggregates::NativeIntMap;
use super::state::NativeState;
use super::{SLOT_INT_LIST_OBJECT, SLOT_INT_MAP_OBJECT};

/// Whether every register tagged as the only holder of its list or map storage is its only holder.
pub(super) fn unique_tags_hold(state: &NativeState) -> bool {
    (0..state.register_count()).all(|reg| {
        let tag = state.registers[reg * 2 + 1];
        if tag != SLOT_INT_LIST_OBJECT && tag != SLOT_INT_MAP_OBJECT {
            return true;
        }
        let object = state
            .object_handle(reg as Reg)
            .and_then(|handle| state.objects[handle].as_ref());
        object.is_some_and(|object| match tag {
            SLOT_INT_LIST_OBJECT => object.int_list().is_some_and(NativeIntList::is_unique),
            _ => object.int_map().is_some_and(NativeIntMap::is_unique),
        })
    })
}
