use cranelift::module::{DataDescription, Module};
use std::collections::{BTreeMap, BTreeSet};
use std::mem::offset_of;
use wizexec::authority::record::LaunchRecord;
use wizexec::compiled::abi::Launch;
use wizexec::compiled::sites::{Name, Site};
use wizir::code::{BodyId, Program};
use wizir::ids::ModuleId;

use super::{Metadata, close_body, lower, static_data};
use crate::Target;
use crate::object::{NativeObject, Runtime, define, define_main, object_module};

pub fn object(
    program: &Program,
    record: &LaunchRecord,
    target: Target,
) -> Result<NativeObject, String> {
    let mut module = object_module(target)?;
    let code = lower(program, &record.launch, &mut module)?;
    let metadata = Metadata::unlinked(&code.layouts, &program.world)?;
    let mut closers = Vec::new();
    for &(index, target) in &metadata.closers {
        closers.push((index, code.functions[&close_body(program, target)?]));
    }
    let layouts = static_data::define(&mut module, metadata.table(), &closers)?;
    let (names, sites) = locations(program, &code.sites)?;
    let mut bytes = vec![0; size_of::<Launch>()];
    let mut description = DataDescription::new();
    let entry = module.declare_func_in_data(code.entry, &mut description);
    description.write_function_addr(offset_of!(Launch, entry) as u32, entry);
    for (at, value) in [
        (offset_of!(Launch, frame), code.frame),
        (offset_of!(Launch, constants), program.consts.len()),
        (offset_of!(Launch, site_count), code.sites.len()),
        (offset_of!(Launch, name_bytes), names.len()),
    ] {
        bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }
    let limit = offset_of!(Launch, depth_limit);
    bytes[limit..limit + 4].copy_from_slice(&record.profile.max_call_depth().to_le_bytes());
    let launch = define(&mut module, "wizzy_launch", description, bytes)?;
    let names = define(&mut module, "wizzy_names", DataDescription::new(), names)?;
    let sites = define(&mut module, "wizzy_sites", DataDescription::new(), sites)?;
    define_main(
        &mut module,
        [layouts, names, sites, launch],
        "wizbin_compiled_main",
    )?;
    let bytes = module.finish().emit().map_err(|error| error.to_string())?;
    Ok(NativeObject {
        bytes,
        target,
        runtime: Runtime::Core,
        opens_native: false,
    })
}

#[derive(Default)]
struct Names {
    text: Vec<u8>,
    index: BTreeMap<String, Name>,
}

impl Names {
    fn intern(&mut self, text: &str) -> Result<Name, String> {
        if let Some(&name) = self.index.get(text) {
            return Ok(name);
        }
        let offset = u32::try_from(self.text.len()).map_err(|_| "native names exceed 4 GiB")?;
        let len = u32::try_from(text.len()).map_err(|_| "native name exceeds 4 GiB")?;
        offset.checked_add(len).ok_or("native names exceed 4 GiB")?;
        self.text.extend_from_slice(text.as_bytes());
        let name = Name { offset, len };
        self.index.insert(text.to_owned(), name);
        Ok(name)
    }
}

fn locations(program: &Program, sites: &[(BodyId, u32)]) -> Result<(Vec<u8>, Vec<u8>), String> {
    let mut positions = BTreeMap::<u32, BTreeSet<usize>>::new();
    for &(id, pc) in sites {
        let body = program.body(id);
        let offsets = positions.entry(body.module.0).or_default();
        offsets.insert(body.span.start as usize);
        offsets.insert(body.spans[pc as usize].start as usize);
    }
    let mut names = Names::default();
    let mut locations = BTreeMap::new();
    for (module, offsets) in positions {
        let (path, source) = program
            .locations
            .module(ModuleId(module))
            .ok_or("no native source location")?;
        let (mut previous, mut line, mut column) = (0, 1usize, 1usize);
        let mut carriage = false;
        for offset in offsets {
            let span = source
                .get(previous..offset)
                .ok_or("invalid native source location")?;
            for ch in span.chars() {
                match ch {
                    '\n' if carriage => (),
                    '\r' | '\n' => {
                        line += 1;
                        column = 1;
                    }
                    _ => column += 1,
                }
                carriage = ch == '\r';
            }
            let name = names.intern(&format!("{path}:{line}:{column}"))?;
            locations.insert((module, offset), name);
            previous = offset;
        }
    }
    let size = sites
        .len()
        .checked_mul(size_of::<Site>())
        .ok_or("native sites exceed address space")?;
    let mut bytes = vec![0; size];
    for (row, &(id, pc)) in bytes.chunks_exact_mut(size_of::<Site>()).zip(sites) {
        let body = program.body(id);
        let location = |offset| locations[&(body.module.0, offset)];
        for (base, name) in [
            (offset_of!(Site, function), names.intern(&body.name)?),
            (
                offset_of!(Site, location),
                location(body.spans[pc as usize].start as usize),
            ),
            (
                offset_of!(Site, declaration),
                location(body.span.start as usize),
            ),
        ] {
            let at = base + offset_of!(Name, offset);
            row[at..at + 4].copy_from_slice(&name.offset.to_le_bytes());
            let at = base + offset_of!(Name, len);
            row[at..at + 4].copy_from_slice(&name.len.to_le_bytes());
        }
    }
    Ok((names.text, bytes))
}
