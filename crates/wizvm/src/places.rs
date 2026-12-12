use wizexec::interp::value::{
    Capture, MapKey, PlaceStep, SliceRequest, Value, ValueProjection, WzBytes, range_slice_bounds,
    slice_sequence,
};
use wizir::code::{Place, Proj, Reg, Root};

use super::{Site, Slot, Trap, Vm, WriteFailure};

impl Vm<'_> {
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
        #[cfg(not(target_family = "wasm"))]
        self.materialize_projection_owner(slot);
        match self.resolved_slot(slot) {
            Slot::Direct(value) => self.resolve_projection(value, prefix, projs, base, site),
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
            return Ok(self.read_reg(base, src));
        }
        #[cfg(not(target_family = "wasm"))]
        self.materialize_projection_owner(base + src as usize);
        match self.resolved_slot(base + src as usize) {
            Slot::Direct(value) => self.project_ref(value, projs, base, site, as_place),
            Slot::Cell(cell) => self.project_ref(&cell.borrow(), projs, base, site, as_place),
            Slot::Int(_) | Slot::Float(_) | Slot::Bool(_) | Slot::Unit => {
                Err(self.raise_boxed(site.module, site.span, "invalid WIR projection base".into()))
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
            (Proj::Field(index), value) => {
                let field = value.field(*index).ok_or_else(|| {
                    self.raise_boxed(module, span, "invalid WIR field projection".into())
                })?;
                self.project_ref(field, rest, base, site, as_place)
            }
            (Proj::Index(reg), Value::List(_) | Value::Bytes(_)) => {
                let item = value
                    .index_at(self.read_int(base, *reg))
                    .expect("a checked index base")
                    .map_err(|message| self.raise_boxed(module, span, message))?;
                if rest.is_empty() || matches!(value, Value::Bytes(_)) {
                    Ok(item.into_owned())
                } else {
                    self.project_ref(&item, rest, base, site, as_place)
                }
            }
            (Proj::Key(reg), Value::Map(map)) => {
                let key = self.read_reg(base, *reg);
                let key = MapKey::of(&key).expect("the checker proved this key hashes");
                match (map.get(&key), as_place) {
                    (Some(found), true) => self.project_ref(found, rest, base, site, as_place),
                    (Some(found), false) => {
                        let option =
                            Value::new_enum(self.program.world.option, 0, vec![found.clone()]);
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
                        let option = Value::new_enum(self.program.world.option, 1, []);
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
                let sliced = slice_sequence(value, &range, self.program.world.range)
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
                (Proj::Field(index), value) => value.field(*index).cloned().ok_or_else(|| {
                    self.raise_boxed(module, span, "invalid WIR field projection".into())
                })?,
                (Proj::Index(reg), Value::List(items)) => {
                    let at = self.read_int(base, *reg);
                    let Some(index) = usize::try_from(at)
                        .ok()
                        .filter(|index| *index < items.len())
                    else {
                        return Err(self.raise_boxed(
                            module,
                            span,
                            format!("index {at} is out of bounds (length {})", items.len()),
                        ));
                    };
                    items.get(index).expect("a checked index").into_owned()
                }
                (Proj::Index(reg), Value::Bytes(bytes)) => {
                    self.read_byte(bytes, *reg, base, site)?
                }
                (Proj::Key(reg), Value::Map(map)) => {
                    let key = self.read_reg(base, *reg);
                    let key = MapKey::of(&key).expect("the checker proved this key hashes");
                    match (map.get(&key), as_place) {
                        (Some(found), true) => found.clone(),
                        (Some(found), false) => {
                            Value::new_enum(self.program.world.option, 0, vec![found.clone()])
                        }
                        (None, true) => {
                            return Err(self.raise_boxed(
                                module,
                                span,
                                "no value for this key".to_string(),
                            ));
                        }
                        (None, false) => Value::new_enum(self.program.world.option, 1, []),
                    }
                }
                (Proj::Slice(range), value) => {
                    let range = self.read_reg(base, *range);
                    slice_sequence(value, &range, self.program.world.range)
                        .map_err(|message| self.raise_boxed(module, span, message))?
                }
                (proj, other) => unreachable!("{proj:?} of {other:?} survived checking"),
            };
        }
        Ok(value)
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
        let projs = self.place_steps(&self.program.paths[path as usize], base);
        let mut target = self.take_root(frame, root);
        let mut new = Some(new);
        let done = target.write_place(&projs, &mut new);
        self.write_root(root, target);
        done.map_err(|error| WriteFailure {
            panic: self.raise_boxed(site.module, site.span, error.to_string()),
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

    fn place_steps(&self, projs: &[Proj], base: usize) -> Vec<PlaceStep> {
        projs
            .iter()
            .map(|projection| match *projection {
                Proj::Field(field) => PlaceStep::Field(field),
                Proj::Index(reg) => PlaceStep::Index(self.read_int(base, reg)),
                Proj::Key(reg) => PlaceStep::Key(
                    MapKey::of(&self.read_reg(base, reg))
                        .expect("the checker proved this key hashes"),
                ),
                Proj::Slice(reg) => PlaceStep::Slice(
                    SliceRequest::from_value(&self.read_reg(base, reg), self.program.world.range)
                        .expect("a checked range"),
                ),
            })
            .collect()
    }

    pub(super) fn take_projected(
        &self,
        target: &mut Value,
        projs: &[Proj],
        base: usize,
        site: Site,
    ) -> Trap<Value> {
        target
            .take_place(&self.place_steps(projs, base))
            .map_err(|error| self.raise_boxed(site.module, site.span, error.to_string()))
    }

    pub(super) fn retire_vacancy(&mut self, place: Place, site: Site) -> Trap<()> {
        let frame = self.frames.len() - 1;
        let base = self.frames[frame].base;
        let path = &self.program.paths[place.path as usize];
        let mut root = match place.root {
            Root::Local(slot) => self.take_cleanup_reg(base, slot),
            Root::Capture(_) => self.take_root(frame, place.root),
        };
        let result = self.remove_vacancy(&mut root, path, base, site);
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
        for proj in projs {
            let selected = match proj {
                Proj::Field(field) => ValueProjection::Field(*field as usize),
                Proj::Index(reg) => {
                    let len = value.selected_len(&resolved).expect("checked list base");
                    let at = self.read_int(base, *reg);
                    let Some(index) = usize::try_from(at).ok().filter(|index| *index < len) else {
                        return Err(self.raise_boxed(
                            site.module,
                            site.span,
                            format!("index {at} is out of bounds (length {len})"),
                        ));
                    };
                    ValueProjection::Index(index)
                }
                Proj::Key(reg) => ValueProjection::Key(
                    MapKey::of(&self.read_reg(base, *reg)).expect("checked key"),
                ),
                Proj::Slice(reg) => {
                    let len = value.selected_len(&resolved).expect("checked slice base");
                    let (start, end) = self.slice_bounds(base, *reg, len, site)?;
                    ValueProjection::Slice(start, end)
                }
            };
            resolved.push(selected);
            if !value.has_selected(&resolved) {
                let message = match proj {
                    Proj::Field(_) => "invalid WIR field projection",
                    _ => "no value for this key",
                };
                return Err(self.raise_boxed(site.module, site.span, message.to_string()));
            }
        }
        Ok(resolved)
    }

    #[cfg(not(target_family = "wasm"))]
    fn materialize_projection_owner(&mut self, mut slot: usize) {
        while let Slot::Borrowed(owner) | Slot::BorrowedPlace { owner, .. } = &self.regs[slot] {
            slot = *owner;
        }
        if matches!(self.regs[slot], Slot::Native(_)) {
            let Slot::Native(value) = std::mem::replace(&mut self.regs[slot], Slot::Uninit) else {
                unreachable!("the slot just matched as native")
            };
            self.regs[slot] = Slot::Direct(value.into_value());
        }
    }

    fn read_byte(&self, bytes: &WzBytes, index: Reg, base: usize, site: Site) -> Trap<Value> {
        let at = self.read_int(base, index);
        match usize::try_from(at)
            .ok()
            .filter(|index| *index < bytes.len())
        {
            Some(index) => Ok(Value::byte(bytes.as_slice()[index])),
            None => Err(self.raise_boxed(
                site.module,
                site.span,
                format!("index {at} is out of bounds (length {})", bytes.len()),
            )),
        }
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

    fn slice_bounds(
        &self,
        base: usize,
        range: Reg,
        len: usize,
        site: Site,
    ) -> Trap<(usize, usize)> {
        let Site { module, span } = site;
        let range = self.read_reg(base, range);
        range_slice_bounds(&range, self.program.world.range, len)
            .map_err(|message| self.raise_boxed(module, span, message))
    }

    fn remove_vacancy(&self, root: &mut Value, path: &[Proj], base: usize, site: Site) -> Trap<()> {
        let invalid =
            || self.raise_boxed(site.module, site.span, "invalid list vacancy".to_string());
        let mut resolved = Vec::with_capacity(path.len());
        for projection in path {
            resolved.push(match projection {
                Proj::Field(field) => ValueProjection::Field(*field as usize),
                Proj::Index(index) => ValueProjection::Index(self.read_int(base, *index) as usize),
                Proj::Key(key) => ValueProjection::Key(
                    MapKey::of(&self.read_reg(base, *key)).expect("checked key"),
                ),
                Proj::Slice(range) => {
                    let len = root.selected_len(&resolved).ok_or_else(invalid)?;
                    let (start, end) = self.slice_bounds(base, *range, len, site)?;
                    ValueProjection::Slice(start, end)
                }
            });
        }
        if root.remove_selected_vacancy(&resolved) {
            Ok(())
        } else {
            Err(invalid())
        }
    }
}
