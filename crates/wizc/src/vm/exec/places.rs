use crate::interp::value::{
    Capture, Heap, MapKey, Value, ValueProjection, WzBytes, WzList, range_slice_bounds, slice_list,
};
use crate::vm::code::{Place, Proj, Reg, Root};

use super::{Site, Slot, Trap, Vm, WriteFailure};

impl Vm<'_> {
    // ---- projection ----

    pub(super) fn validate_place(
        &mut self,
        frame: usize,
        root: Root,
        path: u32,
        site: Site,
    ) -> Trap<()> {
        let base = self.frames[frame].base;
        let projs = &self.program.paths[path as usize];
        let resolved = match root {
            Root::Local(reg) => {
                self.resolve_projection_slot(base + reg as usize, &[], projs, base, site)
            }
            Root::Capture(index) => match &self.frames[frame].captures[index as usize] {
                Capture::Cell(cell) => {
                    self.resolve_projection(&cell.borrow(), &[], projs, base, site)
                }
                Capture::Snapshot(value) => self.resolve_projection(value, &[], projs, base, site),
            },
        };
        resolved.map(|_| ())
    }

    #[cfg(not(target_family = "wasm"))]
    fn materialize_projection_owner(&mut self, mut slot: usize) {
        while let Slot::Borrowed(owner) | Slot::BorrowedPlace { owner, .. } = &self.regs[slot] {
            slot = *owner;
        }
        if matches!(self.regs[slot], Slot::Native(_)) {
            let Slot::Native(value) = std::mem::replace(&mut self.regs[slot], Slot::Uninit) else {
                unreachable!()
            };
            self.regs[slot] = Slot::Direct(value.into_value());
        }
    }

    pub(super) fn resolve_projection_slot(
        &mut self,
        slot: usize,
        prefix: &[ValueProjection],
        projs: &[Proj],
        base: usize,
        site: Site,
    ) -> Trap<Vec<ValueProjection>> {
        if let Slot::BorrowedPlace { owner, path } = self.resolved_slot(slot) {
            let owner = *owner;
            let mut combined = path.clone();
            combined.extend_from_slice(prefix);
            return self.resolve_projection_slot(owner, &combined, projs, base, site);
        }
        if prefix.is_empty() && projs.is_empty() {
            return Ok(Vec::new());
        }
        #[cfg(not(target_family = "wasm"))]
        self.materialize_projection_owner(slot);
        match self.resolved_slot(slot) {
            Slot::Direct(value) => self.resolve_projection(value, prefix, projs, base, site),
            Slot::Cell(cell) => self.resolve_projection(&cell.borrow(), prefix, projs, base, site),
            _ => unreachable!("checked projection base"),
        }
    }

    fn resolve_projection(
        &self,
        value: &Value,
        prefix: &[ValueProjection],
        projs: &[Proj],
        base: usize,
        site: Site,
    ) -> Trap<Vec<ValueProjection>> {
        let mut resolved = prefix.to_vec();
        for proj in projs {
            let selected = match proj {
                Proj::Field(field) => ValueProjection::Field(*field as usize),
                Proj::Index(reg) => {
                    let len = value
                        .selected_list_len(&resolved)
                        .expect("checked list base");
                    let at = self.read_int(base, *reg);
                    let index = usize::try_from(at)
                        .ok()
                        .filter(|index| *index < len)
                        .ok_or_else(|| {
                            self.raise_boxed(
                                site.module,
                                site.span,
                                format!("index {at} is out of bounds (length {len})"),
                            )
                        })?;
                    ValueProjection::Index(index)
                }
                Proj::Key(reg) => ValueProjection::Key(
                    MapKey::of(&self.read_reg(base, *reg)).expect("checked key"),
                ),
                Proj::Slice(reg) => {
                    let len = value
                        .selected_list_len(&resolved)
                        .expect("checked slice base");
                    let (start, end) = self.slice_bounds(base, *reg, len, site)?;
                    ValueProjection::Slice(start, end)
                }
            };
            resolved.push(selected);
            if !value.has_selected(&resolved) {
                return Err(self.raise_boxed(
                    site.module,
                    site.span,
                    "no value for this key".to_string(),
                ));
            }
        }
        Ok(resolved)
    }

    pub(super) fn project_slot(
        &mut self,
        src: Reg,
        path: u32,
        base: usize,
        site: Site,
        as_place: bool,
    ) -> Trap<Value> {
        let projs = &self.program.paths[path as usize];
        if projs.is_empty() {
            return Ok(self.read_reg(base, src));
        }
        #[cfg(not(target_family = "wasm"))]
        self.materialize_projection_owner(base + src as usize);
        match self.resolved_slot(base + src as usize) {
            Slot::Direct(value) => self.project_ref(value, projs, base, site, as_place),
            Slot::Cell(cell) => self.project_ref(&cell.borrow(), projs, base, site, as_place),
            Slot::Int(_) | Slot::Float(_) | Slot::Bool(_) | Slot::Unit => {
                unreachable!("a projected value survived checking as a scalar")
            }
            Slot::BorrowedPlace { owner, path } => self.project_ref(
                &self.read_borrowed_place(*owner, path),
                projs,
                base,
                site,
                as_place,
            ),
            Slot::Borrowed(_) => unreachable!("resolved slots are not borrowed"),
            #[cfg(not(target_family = "wasm"))]
            Slot::Native(_) => unreachable!("projection owners are materialized"),
            Slot::Uninit => unreachable!("a projected register is initialized"),
        }
    }

    pub(super) fn project_ref(
        &self,
        value: &Value,
        projs: &[Proj],
        base: usize,
        site: Site,
        as_place: bool,
    ) -> Trap<Value> {
        let Some((proj, rest)) = projs.split_first() else {
            return Ok(value.clone());
        };
        let Site { module, span } = site;
        match (proj, value) {
            (Proj::Field(index), Value::Struct { fields, .. }) => {
                self.project_ref(&fields[*index as usize], rest, base, site, as_place)
            }
            (Proj::Field(index), Value::Tuple(items)) => {
                self.project_ref(&items[*index as usize], rest, base, site, as_place)
            }
            (Proj::Field(index), Value::List(items)) => {
                self.project_ref(&items[*index as usize], rest, base, site, as_place)
            }
            (Proj::Field(index), Value::Enum { payload, .. }) => {
                self.project_ref(&payload[*index as usize], rest, base, site, as_place)
            }
            (Proj::Index(reg), Value::List(items)) => {
                let at = self.read_int(base, *reg);
                match usize::try_from(at).ok().filter(|i| *i < items.len()) {
                    Some(index) => self.project_ref(&items[index], rest, base, site, as_place),
                    None => Err(self.raise_boxed(
                        module,
                        span,
                        format!("index {at} is out of bounds (length {})", items.len()),
                    )),
                }
            }
            (Proj::Index(reg), Value::Bytes(bytes)) => self.read_byte(bytes, *reg, base, site),
            (Proj::Key(reg), Value::Map(map)) => {
                let key = self.read_reg(base, *reg);
                let key = MapKey::of(&key).expect("the checker proved this key hashes");
                match (map.get(&key), as_place) {
                    (Some(found), true) => self.project_ref(found, rest, base, site, as_place),
                    (Some(found), false) => {
                        let option = Value::Enum {
                            id: self.checked.world.option,
                            variant: 0,
                            payload: Heap::new(vec![found.clone()]),
                        };
                        if rest.is_empty() {
                            Ok(option)
                        } else {
                            self.project_ref(&option, rest, base, site, as_place)
                        }
                    }
                    (None, true) => {
                        Err(self.raise_boxed(module, span, "no value for this key".to_string()))
                    }
                    (None, false) => {
                        let option = Value::Enum {
                            id: self.checked.world.option,
                            variant: 1,
                            payload: Heap::new(Vec::new()),
                        };
                        if rest.is_empty() {
                            Ok(option)
                        } else {
                            self.project_ref(&option, rest, base, site, as_place)
                        }
                    }
                }
            }
            (Proj::Slice(range), value) => {
                let range = self.read_reg(base, *range);
                let sliced = slice_list(value, &range, self.checked.world.range)
                    .map_err(|message| self.raise_boxed(module, span, message))?;
                if rest.is_empty() {
                    Ok(sliced)
                } else {
                    self.project_ref(&sliced, rest, base, site, as_place)
                }
            }
            (proj, other) => unreachable!("{proj:?} of {other:?} survived checking"),
        }
    }

    pub(super) fn project(
        &mut self,
        mut value: Value,
        path: u32,
        base: usize,
        site: Site,
        as_place: bool,
    ) -> Trap<Value> {
        let Site { module, span } = site;
        let projs = self.program.paths[path as usize].clone();
        for proj in &projs {
            value = match (proj, &value) {
                (
                    Proj::Field(index),
                    Value::Struct { fields, .. }
                    | Value::Tuple(fields)
                    | Value::Enum {
                        payload: fields, ..
                    },
                ) => fields[*index as usize].clone(),
                (Proj::Index(reg), Value::List(items)) => {
                    let at = self.read_int(base, *reg);
                    match usize::try_from(at).ok().filter(|i| *i < items.len()) {
                        Some(index) => items[index].clone(),
                        None => {
                            return Err(self.raise_boxed(
                                module,
                                span,
                                format!("index {at} is out of bounds (length {})", items.len()),
                            ));
                        }
                    }
                }
                (Proj::Index(reg), Value::Bytes(bytes)) => {
                    self.read_byte(bytes, *reg, base, site)?
                }
                (Proj::Key(reg), Value::Map(map)) => {
                    let key = self.read_reg(base, *reg);
                    let key = MapKey::of(&key).expect("the checker proved this key hashes");
                    match (map.get(&key), as_place) {
                        (Some(found), true) => found.clone(),
                        (Some(found), false) => Value::Enum {
                            id: self.checked.world.option,
                            variant: 0,
                            payload: Heap::new(vec![found.clone()]),
                        },
                        (None, true) => {
                            return Err(self.raise_boxed(
                                module,
                                span,
                                "no value for this key".to_string(),
                            ));
                        }
                        (None, false) => Value::Enum {
                            id: self.checked.world.option,
                            variant: 1,
                            payload: Heap::new(Vec::new()),
                        },
                    }
                }
                (Proj::Slice(range), value) => {
                    let range = self.read_reg(base, *range);
                    slice_list(value, &range, self.checked.world.range)
                        .map_err(|message| self.raise_boxed(module, span, message))?
                }
                (proj, other) => unreachable!("{proj:?} of {other:?} survived checking"),
            };
        }
        Ok(value)
    }

    fn read_byte(&self, bytes: &WzBytes, index: Reg, base: usize, site: Site) -> Trap<Value> {
        let at = self.read_int(base, index);
        match usize::try_from(at).ok().filter(|i| *i < bytes.len()) {
            Some(index) => Ok(Value::byte(bytes.as_slice()[index])),
            None => Err(self.raise_boxed(
                site.module,
                site.span,
                format!("index {at} is out of bounds (length {})", bytes.len()),
            )),
        }
    }

    /// Writes `new` through the rest of a path into `bytes`, whose visible
    /// window is `window`. A byte is the last step of any path.
    fn write_bytes(
        &self,
        bytes: &mut WzBytes,
        window: (usize, usize),
        projs: &[Proj],
        new: &mut Option<Value>,
        base: usize,
        site: Site,
    ) -> Trap<()> {
        let (start, end) = window;
        match projs {
            [] => {
                let Some(Value::Bytes(segment)) = new.take() else {
                    unreachable!("slice assignment type survived checking")
                };
                bytes.replace_range(start..end, segment.as_slice());
                Ok(())
            }
            [Proj::Index(reg)] => {
                let at = self.read_int(base, *reg);
                let len = end - start;
                let Some(index) = usize::try_from(at).ok().filter(|i| *i < len) else {
                    return Err(self.raise_boxed(
                        site.module,
                        site.span,
                        format!("index {at} is out of bounds (length {len})"),
                    ));
                };
                let byte = new.take().expect("a write has a value").as_byte();
                bytes.as_mut_slice()[start + index] = byte;
                Ok(())
            }
            [Proj::Slice(range), rest @ ..] => {
                let (a, b) = self.slice_bounds(base, *range, end - start, site)?;
                self.write_bytes(bytes, (start + a, start + b), rest, new, base, site)
            }
            _ => unreachable!("a byte has no place below it"),
        }
    }

    fn slice_bounds(
        &self,
        base: usize,
        range: Reg,
        len: usize,
        site: Site,
    ) -> Trap<(usize, usize)> {
        let Site { module, span } = site;
        let range = self.read_reg(base, range);
        range_slice_bounds(&range, self.checked.world.range, len)
            .map_err(|message| self.raise_boxed(module, span, message))
    }

    /// Rewrites the value at a place.
    ///
    /// The value comes out of its root first, so what the walk uniquifies is
    /// held nowhere else and each hop costs nothing: writing through a place
    /// is the same ownership threading a `&` argument gets. The root is put
    /// back even when the walk traps, because a trap can be caught by a scope
    /// above and the place still has to hold a value.
    pub(super) fn write_place(
        &mut self,
        frame: usize,
        root: Root,
        path: u32,
        new: Value,
        base: usize,
        site: Site,
    ) -> Result<(), WriteFailure> {
        if self.program.paths[path as usize].is_empty() {
            self.write_root(root, new);
            return Ok(());
        }
        let mut target = self.take_root(frame, root);
        let projs = self.program.paths[path as usize].clone();
        let mut new = Some(new);
        let done = self.write_projected(&mut target, &projs, &mut new, base, site);
        self.write_root(root, target);
        done.map_err(|panic| WriteFailure {
            panic,
            value: new.expect("a failed place write has not consumed its value"),
        })
    }

    pub(super) fn swap_tuple_reg(
        &mut self,
        base: usize,
        source: Reg,
        path: u32,
        value: Value,
    ) -> Value {
        let mut source_value = self.take_reg(base, source);
        let path = self.program.paths[path as usize].clone();
        let previous = Self::swap_tuple_path(&mut source_value, &path, value);
        self.set_reg(base, source, source_value);
        previous
    }

    fn swap_tuple_path(target: &mut Value, path: &[Proj], value: Value) -> Value {
        let Some((first, rest)) = path.split_first() else {
            return std::mem::replace(target, value);
        };
        let Proj::Field(field) = first else {
            unreachable!("a tuple assignment source path contains only fields")
        };
        let Value::Tuple(parts) = target else {
            unreachable!("a tuple assignment source holds its checked tuple")
        };
        Self::swap_tuple_path(&mut parts.make_mut()[*field as usize], rest, value)
    }

    /// Moves the value at a path out of `target`, leaving a hole behind.
    ///
    /// Every hop on the way is uniquified exactly once (the design's
    /// uniquify-chain) so a nested `&a.b[i].c` costs one clone per shared
    /// hop rather than a copy-out and copy-in of every level.
    pub(super) fn take_rvalue_projected(
        &mut self,
        value: &mut Value,
        projs: &[Proj],
        base: usize,
        site: Site,
    ) -> Trap<Value> {
        if let [Proj::Key(reg)] = projs {
            let key = MapKey::of(&self.read_reg(base, *reg)).expect("a checked map key");
            if let Value::Map(map) = value {
                let selected = if map.get(&key).is_some() {
                    Some(
                        map.make_mut()
                            .insert(key, Value::Unit)
                            .expect("an existing map key"),
                    )
                } else {
                    None
                };
                return Ok(Value::Enum {
                    id: self.checked.world.option,
                    variant: u32::from(selected.is_none()),
                    payload: Heap::from_values(selected.into_iter()),
                });
            }
        }
        self.take_projected(value, projs, base, site)
    }

    pub(super) fn take_projected(
        &mut self,
        target: &mut Value,
        projs: &[Proj],
        base: usize,
        site: Site,
    ) -> Trap<Value> {
        let Site { module, span } = site;
        let Some((first, rest)) = projs.split_first() else {
            return Ok(std::mem::replace(target, Value::unit()));
        };
        match (first, target) {
            (
                Proj::Field(index),
                Value::Struct { fields, .. }
                | Value::Tuple(fields)
                | Value::Enum {
                    payload: fields, ..
                },
            ) => {
                let fields = fields.make_mut();
                self.take_projected(&mut fields[*index as usize], rest, base, site)
            }
            (Proj::Index(reg), Value::List(items)) => {
                let at = self.read_int(base, *reg);
                let len = items.len();
                match usize::try_from(at).ok().filter(|i| *i < len) {
                    Some(index) => {
                        let items = items.as_mut_slice();
                        self.take_projected(&mut items[index], rest, base, site)
                    }
                    None => Err(self.raise_boxed(
                        module,
                        span,
                        format!("index {at} is out of bounds (length {len})"),
                    )),
                }
            }
            (Proj::Key(reg), Value::Map(map)) => {
                let key = self.read_reg(base, *reg);
                let key = MapKey::of(&key).expect("the checker proved this key hashes");
                let map = map.make_mut();
                match map.get_mut(&key) {
                    Some(slot) => {
                        if rest.is_empty() {
                            return Ok(std::mem::replace(slot, Value::unit()));
                        }
                        let mut inner = std::mem::replace(slot, Value::unit());
                        let taken = self.take_projected(&mut inner, rest, base, site);
                        if let Some(slot) = map.get_mut(&key) {
                            *slot = inner;
                        }
                        taken
                    }
                    None => {
                        Err(self.raise_boxed(module, span, "no value for this key".to_string()))
                    }
                }
            }
            (Proj::Index(_) | Proj::Slice(_), bytes @ Value::Bytes(_)) => {
                self.project_ref(bytes, projs, base, site, true)
            }
            // A slice is a value window; writeback replaces the selected range.
            (Proj::Slice(range), Value::List(items)) => {
                let len = items.len();
                let (a, b) = self.slice_bounds(base, *range, len, site)?;
                if rest.is_empty() {
                    let selected = items.as_mut_slice()[a..b]
                        .iter_mut()
                        .map(|value| std::mem::replace(value, Value::unit()))
                        .collect();
                    return Ok(Value::List(WzList::new(selected)));
                }
                let selected = items.as_mut_slice()[a..b]
                    .iter_mut()
                    .map(|value| std::mem::replace(value, Value::unit()))
                    .collect();
                let mut inner = Value::List(WzList::new(selected));
                let taken = self.take_projected(&mut inner, rest, base, site);
                let Value::List(segment) = inner else {
                    unreachable!()
                };
                items.replace_range(a..b, segment);
                taken
            }
            (proj, value) => unreachable!("{proj:?} through {value:?} survived checking"),
        }
    }

    pub(super) fn retire_vacancy(&mut self, place: Place, site: Site) -> Trap<()> {
        use crate::interp::value::ValueProjection;
        let frame = self.frames.len() - 1;
        let base = self.frames[frame].base;
        let path = &self.program.paths[place.path as usize];
        let mut root = match place.root {
            Root::Local(slot) => self.take_cleanup_reg(base, slot),
            Root::Capture(_) => self.take_root(frame, place.root),
        };
        let result = (|| {
            let mut resolved = Vec::with_capacity(path.len());
            for projection in path {
                resolved.push(match projection {
                    Proj::Field(field) => ValueProjection::Field(*field as usize),
                    Proj::Index(index) => {
                        ValueProjection::Index(self.read_int(base, *index) as usize)
                    }
                    Proj::Key(key) => ValueProjection::Key(
                        MapKey::of(&self.read_reg(base, *key)).expect("checked key"),
                    ),
                    Proj::Slice(range) => {
                        let len = root.selected_list_len(&resolved).ok_or_else(|| {
                            self.raise_boxed(
                                site.module,
                                site.span,
                                "invalid list vacancy".to_string(),
                            )
                        })?;
                        let (start, end) = self.slice_bounds(base, *range, len, site)?;
                        ValueProjection::Slice(start, end)
                    }
                });
            }
            if root.remove_selected_vacancy(&resolved) {
                Ok(())
            } else {
                Err(self.raise_boxed(site.module, site.span, "invalid list vacancy".to_string()))
            }
        })();
        self.write_root(place.root, root);
        result
    }

    fn write_projected(
        &mut self,
        target: &mut Value,
        projs: &[Proj],
        new: &mut Option<Value>,
        base: usize,
        site: Site,
    ) -> Trap<()> {
        let Site { module, span } = site;
        let Some((first, rest)) = projs.split_first() else {
            *target = new.take().expect("a write has a value");
            return Ok(());
        };
        match (first, target) {
            (
                Proj::Field(index),
                Value::Struct { fields, .. }
                | Value::Tuple(fields)
                | Value::Enum {
                    payload: fields, ..
                },
            ) => {
                let fields = fields.make_mut();
                self.write_projected(&mut fields[*index as usize], rest, new, base, site)
            }
            (Proj::Index(reg), Value::List(items)) => {
                let at = self.read_int(base, *reg);
                let len = items.len();
                match usize::try_from(at).ok().filter(|i| *i < len) {
                    Some(index) => {
                        let items = items.as_mut_slice();
                        self.write_projected(&mut items[index], rest, new, base, site)
                    }
                    None => Err(self.raise_boxed(
                        module,
                        span,
                        format!("index {at} is out of bounds (length {len})"),
                    )),
                }
            }
            (Proj::Key(reg), Value::Map(map)) => {
                let key = self.read_reg(base, *reg);
                let key = MapKey::of(&key).expect("the checker proved this key hashes");
                let map = map.make_mut();
                if rest.is_empty() {
                    let _ = map.insert(key, new.take().expect("a write has a value"));
                    return Ok(());
                }
                match map.get(&key) {
                    Some(existing) => {
                        let mut inner = existing.clone();
                        self.write_projected(&mut inner, rest, new, base, site)?;
                        let _ = map.insert(key, inner);
                        Ok(())
                    }
                    None => {
                        Err(self.raise_boxed(module, span, "no value for this key".to_string()))
                    }
                }
            }
            (Proj::Index(_) | Proj::Slice(_), Value::Bytes(bytes)) => {
                let len = bytes.len();
                self.write_bytes(bytes, (0, len), projs, new, base, site)
            }
            (Proj::Slice(range), Value::List(items)) => {
                let len = items.len();
                let (a, b) = self.slice_bounds(base, *range, len, site)?;
                if rest.is_empty() {
                    let Value::List(segment) = new.take().expect("a write has a value") else {
                        unreachable!("slice assignment type survived checking")
                    };
                    items.replace_range(a..b, segment);
                    return Ok(());
                }
                let mut inner = Value::List(items.slice(a, b));
                self.write_projected(&mut inner, rest, new, base, site)?;
                let Value::List(segment) = inner else {
                    unreachable!()
                };
                items.replace_range(a..b, segment);
                Ok(())
            }
            (proj, other) => unreachable!("{proj:?} of {other:?} survived checking"),
        }
    }
}
