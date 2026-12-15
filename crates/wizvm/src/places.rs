use std::borrow::Cow;

use wizexec::interp::value::{
    Capture, INVALID_VARIANT, MapKey, PlaceError, PlaceStep, SliceRequest, Value, ValueProjection,
    range_slice_bounds,
};
use wizir::code::{Place, Proj, Reg, Root};

use super::{Site, Slot, Trap, Vm, WriteFailure};

impl Vm<'_> {
    pub(super) fn place_failure(
        &self,
        error: PlaceError,
        site: Site,
    ) -> Box<wizexec::interp::Panic> {
        match error {
            PlaceError::Memory(limit) => self.allocation_failure(limit, site),
            other => self.raise_boxed(site.module, site.span, other.to_string()),
        }
    }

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
        match self.resolved_slot(slot) {
            Slot::Direct(value) | Slot::BorrowedWindow(value) => {
                self.resolve_projection(value, prefix, projs, base, site)
            }
            Slot::Cell(cell) => self.resolve_projection(&cell.borrow(), prefix, projs, base, site),
            _ => {
                Err(self.raise_boxed(site.module, site.span, "invalid WIR projection base".into()))
            }
        }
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
            return self.read_checked(base, src, site);
        }
        match self.resolved_slot(base + src as usize) {
            Slot::Direct(value) | Slot::BorrowedWindow(value) => {
                self.project_ref(value, projs, base, site, as_place)
            }
            Slot::Cell(cell) => self.project_ref(&cell.borrow(), projs, base, site, as_place),
            Slot::Int(_) | Slot::Float(_) | Slot::Bool(_) | Slot::Unit | Slot::Uninit => {
                Err(self.raise_boxed(site.module, site.span, "invalid WIR projection base".into()))
            }
            Slot::BorrowedPlace { owner, path } => {
                let value = self.available_borrowed_place(*owner, path).ok_or_else(|| {
                    self.raise_boxed(site.module, site.span, "invalid WIR projection base".into())
                })?;
                self.project_ref(&value, projs, base, site, as_place)
            }
            Slot::Borrowed(_) => unreachable!("resolved slots are not borrowed"),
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
        self.project_value(Cow::Borrowed(value), projs, base, site, as_place)
    }

    pub(super) fn project(
        &self,
        value: Value,
        path: u32,
        base: usize,
        site: Site,
        as_place: bool,
    ) -> Trap<Value> {
        self.project_value(
            Cow::Owned(value),
            &self.program.paths[path as usize],
            base,
            site,
            as_place,
        )
    }

    fn project_value(
        &self,
        mut current: Cow<'_, Value>,
        path: &[Proj],
        base: usize,
        site: Site,
        as_place: bool,
    ) -> Trap<Value> {
        for &projection in path {
            current = match current {
                Cow::Borrowed(value) => {
                    self.project_step(value, projection, base, site, as_place)?
                }
                Cow::Owned(value) => Cow::Owned(
                    self.project_step(&value, projection, base, site, as_place)?
                        .into_owned(),
                ),
            };
        }
        Ok(current.into_owned())
    }

    fn project_step<'value>(
        &self,
        value: &'value Value,
        projection: Proj,
        base: usize,
        site: Site,
        as_place: bool,
    ) -> Trap<Cow<'value, Value>> {
        let Site { module, span } = site;
        match (projection, value) {
            (Proj::Field(index), value) => value.field(index).map(Cow::Borrowed).ok_or_else(|| {
                self.raise_boxed(module, span, "invalid WIR field projection".into())
            }),
            (Proj::Payload(variant, index), value) => value
                .payload(variant, index)
                .map(Cow::Borrowed)
                .ok_or_else(|| self.raise_boxed(module, span, INVALID_VARIANT.into())),
            (Proj::Index(reg), value) => value
                .index_at(self.read_checked_int(base, reg, site)?)
                .ok_or_else(|| self.raise_boxed(module, span, "invalid WIR index base".into()))?
                .map_err(|message| self.raise_boxed(module, span, message)),
            (Proj::Key(reg), Value::Map(map)) => {
                let key = self.projection_key(base, reg, site)?;
                let found = map.get(&key);
                if as_place {
                    found.map(Cow::Borrowed).ok_or_else(|| {
                        self.raise_boxed(module, span, "no value for this key".into())
                    })
                } else {
                    let option = self.program.world.option;
                    let optional = match found {
                        Some(value) => wizexec::interp::heap::PayloadSlot::reserve(|bytes| {
                            self.memory.reserve(self.current_key(), bytes).map(Some)
                        })
                        .map_err(|limit| self.allocation_failure(limit, site))?
                        .variant(option, 0, value.clone()),
                        None => Value::new_enum(option, 1, []),
                    };
                    Ok(Cow::Owned(optional))
                }
            }
            (Proj::Slice(range), Value::List(items)) => {
                let (start, end) = self.slice_bounds(base, range, items.len(), site)?;
                let window = items
                    .try_slice(start, end, |bytes| {
                        self.memory.reserve(self.current_key(), bytes).map(Some)
                    })
                    .map_err(|limit| self.allocation_failure(limit, site))?;
                Ok(Cow::Owned(Value::List(window)))
            }
            (Proj::Slice(range), Value::Bytes(bytes)) => {
                let (start, end) = self.slice_bounds(base, range, bytes.len(), site)?;
                Ok(Cow::Owned(Value::Bytes(bytes.slice(start, end))))
            }
            _ => Err(self.raise_boxed(module, span, "invalid WIR projection base".into())),
        }
    }

    /// Rewrites the value at a place. The value leaves its root first, so what the walk uniquifies
    /// is held nowhere else; the root is put back even on a trap, since a scope above can catch it.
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
        let projs = match self.place_steps(&self.program.paths[path as usize], base, site) {
            Ok(projs) => projs,
            Err(panic) => return Err(WriteFailure { panic, value: new }),
        };
        let mut target = self.take_root(frame, root);
        let mut new = Some(new);
        let done = target.write_place(&projs, &mut new, &self.memory, self.current_key());
        self.write_root(root, target);
        done.map_err(|error| WriteFailure {
            panic: self.place_failure(error, site),
            value: new.expect("a failed place write has not consumed its value"),
        })
    }

    pub(super) fn swap_tuple_reg(
        &mut self,
        base: usize,
        source: Reg,
        path: u32,
        value: Value,
        site: Site,
    ) -> Trap<Value> {
        let mut source_value = self.take_reg(base, source);
        let previous = self.swap_tuple_path(
            &mut source_value,
            &self.program.paths[path as usize],
            value,
            site,
        );
        self.set_reg(base, source, source_value);
        previous
    }

    pub(super) fn place_steps(
        &self,
        projs: &[Proj],
        base: usize,
        site: Site,
    ) -> Trap<Vec<PlaceStep>> {
        projs
            .iter()
            .map(|&projection| self.place_step(projection, base, site))
            .collect()
    }

    fn place_step(&self, projection: Proj, base: usize, site: Site) -> Trap<PlaceStep> {
        match projection {
            Proj::Field(field) => Ok(PlaceStep::Field(field)),
            Proj::Payload(variant, field) => Ok(PlaceStep::Payload(variant, field)),
            Proj::Index(reg) => self.read_checked_int(base, reg, site).map(PlaceStep::Index),
            Proj::Key(reg) => self.projection_key(base, reg, site).map(PlaceStep::Key),
            Proj::Slice(reg) => self
                .projection_range(base, reg, site)
                .map(|(_, range)| PlaceStep::Slice(range)),
        }
    }

    pub(super) fn projection_key(&self, base: usize, reg: Reg, site: Site) -> Trap<MapKey> {
        let reserve = |bytes| self.memory.reserve(self.current_key(), bytes).map(Some);
        let key = match self.resolved_slot(base + reg as usize) {
            Slot::Direct(value) => MapKey::try_of(value, reserve),
            Slot::Cell(cell) => MapKey::try_of(&cell.borrow(), reserve),
            _ => MapKey::try_of(&self.read_checked(base, reg, site)?, reserve),
        };
        key.map_err(|limit| self.allocation_failure(limit, site))?
            .ok_or_else(|| self.raise_boxed(site.module, site.span, "invalid WIR map key".into()))
    }

    fn projection_range(&self, base: usize, reg: Reg, site: Site) -> Trap<(Value, SliceRequest)> {
        let value = self.read_checked(base, reg, site)?;
        let range =
            SliceRequest::from_value(&value, self.program.world.range).ok_or_else(|| {
                self.raise_boxed(
                    site.module,
                    site.span,
                    "invalid WIR value: expected Range".into(),
                )
            })?;
        Ok((value, range))
    }

    pub(super) fn take_projected(
        &self,
        target: &mut Value,
        projs: &[Proj],
        base: usize,
        site: Site,
    ) -> Trap<Value> {
        target
            .take_place(
                &self.place_steps(projs, base, site)?,
                &self.memory,
                self.current_key(),
            )
            .map_err(|error| self.place_failure(error, site))
    }

    pub(super) fn retire_vacancy(&mut self, place: Place, site: Site) -> Trap<()> {
        let frame = self.frames.len() - 1;
        let base = self.frames[frame].base;
        let path = &self.program.paths[place.path as usize];
        let mut root = match place.root {
            Root::Local(slot) => self.take_cleanup_reg(base, slot),
            Root::Capture(_) => self.take_root(frame, place.root),
        };
        let result = self.place_steps(path, base, site).and_then(|steps| {
            root.retire_vacancy(&steps, &self.memory, self.current_key())
                .map_err(|error| self.place_failure(error, site))
        });
        self.write_root(place.root, root);
        result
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
        for &projection in projs {
            let step = self.place_step(projection, base, site)?;
            value
                .extend_projection(&mut resolved, step)
                .map_err(|error| self.place_failure(error, site))?;
        }
        Ok(resolved)
    }

    fn swap_tuple_path(
        &self,
        mut target: &mut Value,
        path: &[Proj],
        value: Value,
        site: Site,
    ) -> Trap<Value> {
        let invalid = || {
            self.raise_boxed(
                site.module,
                site.span,
                "invalid WIR tuple projection".into(),
            )
        };
        for projection in path {
            let (Proj::Field(field), Value::Tuple(parts)) = (projection, &mut *target) else {
                return Err(invalid());
            };
            target = parts
                .try_make_mut(&self.memory, self.current_key())
                .map_err(|limit| self.allocation_failure(limit, site))?
                .get_mut(*field as usize)
                .ok_or_else(invalid)?;
        }
        Ok(std::mem::replace(target, value))
    }

    fn slice_bounds(
        &self,
        base: usize,
        range: Reg,
        len: usize,
        site: Site,
    ) -> Trap<(usize, usize)> {
        let Site { module, span } = site;
        let (range, _) = self.projection_range(base, range, site)?;
        range_slice_bounds(&range, self.program.world.range, len)
            .map_err(|message| self.raise_boxed(module, span, message))
    }
}
