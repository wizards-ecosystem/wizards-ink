use cranelift::module::{DataDescription, Module};
use std::collections::{BTreeMap, BTreeSet};
use std::mem::offset_of;
use wizexec::authority::record::{ForeignPolicy, LaunchRecord, VerifiedLaunch};
use wizexec::compiled::abi::Launch;
use wizexec::compiled::sites::{Name, Site};
use wizir::code::{BodyId, Program};
use wizir::ids::ModuleId;

use super::{Metadata, lower, static_data};
use crate::Target;
use crate::object::{NativeObject, Runtime, define, define_main, object_module};

pub fn object(
    program: &Program,
    record: &LaunchRecord,
    target: Target,
) -> Result<NativeObject, String> {
    let policy = if target == Target::LinuxMusl {
        ForeignPolicy::ComponentsOnly
    } else {
        ForeignPolicy::BindingsAndComponents
    };
    let opens_native = program
        .bindings
        .iter()
        .any(|site| record.launch.opens(site.module.0, site.item));
    let verified =
        VerifiedLaunch::new(program, &record.launch).map_err(|error| error.to_string())?;
    let record = verified
        .encode(record.profile, policy)
        .map_err(|error| format!("cannot build an executable: {error}"))?;
    let mut module = object_module(target)?;
    let code = lower(verified, &mut module)?;
    let mut metadata = Metadata::unlinked(&code.layouts, &program.world)?;
    let mut closers = Vec::new();
    for &(index, target) in &metadata.closers {
        closers.push((index, code.closers[&target]));
    }
    let mut callbacks = Vec::new();
    for &(index, ty) in &metadata.callbacks {
        let function = code
            .callbacks
            .get(&ty)
            .copied()
            .ok_or_else(|| format!("native callback type {} has no thunk", ty.0))?;
        callbacks.push((index, function));
    }
    let sites = locations(program, &code.sites, &mut metadata)?;
    let names = define(
        &mut module,
        "wizzy_names",
        DataDescription::new(),
        metadata.names().as_bytes().to_vec(),
    )?;
    let layouts = static_data::define(&mut module, metadata.table(), &closers, &callbacks, names)?;
    let mut bytes = vec![0; size_of::<Launch>()];
    let mut description = DataDescription::new();
    let entry = module.declare_func_in_data(code.entry, &mut description);
    description.write_function_addr(offset_of!(Launch, entry) as u32, entry);
    for (at, value) in [
        (offset_of!(Launch, frame), code.frame),
        (offset_of!(Launch, constants), program.consts.len()),
        (offset_of!(Launch, site_count), code.sites.len()),
        (offset_of!(Launch, record_bytes), record.len()),
    ] {
        bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }
    bytes.extend_from_slice(&record);
    let launch = define(&mut module, "wizzy_launch", description, bytes)?;
    let sites = define(
        &mut module,
        "wizzy_sites",
        DataDescription::new(),
        serialize_sites(&sites)?,
    )?;
    let runtime = if program.components.is_empty() {
        Runtime::Core
    } else {
        Runtime::Component
    };
    let entry = if runtime == Runtime::Component {
        "wizbin_compiled_component_main"
    } else {
        "wizbin_compiled_main"
    };
    define_main(&mut module, [layouts, names, sites, launch], entry)?;
    let bytes = module.finish().emit().map_err(|error| error.to_string())?;
    Ok(NativeObject {
        bytes,
        target,
        runtime,
        opens_native,
    })
}

pub(super) fn locations(
    program: &Program,
    sites: &[(BodyId, u32)],
    metadata: &mut Metadata,
) -> Result<Vec<Site>, String> {
    let mut positions = BTreeMap::<u32, BTreeSet<usize>>::new();
    for &(id, pc) in sites {
        let body = program.body(id);
        let offsets = positions.entry(body.module.0).or_default();
        offsets.insert(body.span.start as usize);
        offsets.insert(body.spans[pc as usize].start as usize);
    }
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
            let name = metadata.intern_name(&format!("{path}:{line}:{column}"))?;
            locations.insert((module, offset), name);
            previous = offset;
        }
    }
    let mut result = Vec::new();
    result
        .try_reserve_exact(sites.len())
        .map_err(|_| "native sites exceed address space")?;
    for &(id, pc) in sites {
        let body = program.body(id);
        let location = |offset| locations[&(body.module.0, offset)];
        result.push(Site {
            function: metadata.intern_name(&body.name)?,
            location: location(body.spans[pc as usize].start as usize),
            declaration: location(body.span.start as usize),
        });
    }
    Ok(result)
}

fn serialize_sites(sites: &[Site]) -> Result<Vec<u8>, String> {
    let size = sites
        .len()
        .checked_mul(size_of::<Site>())
        .ok_or("native sites exceed address space")?;
    let mut bytes = vec![0; size];
    for (row, site) in bytes.chunks_exact_mut(size_of::<Site>()).zip(sites) {
        for (base, name) in [
            (offset_of!(Site, function), site.function),
            (offset_of!(Site, location), site.location),
            (offset_of!(Site, declaration), site.declaration),
        ] {
            let at = base + offset_of!(Name, offset);
            row[at..at + 4].copy_from_slice(&name.offset.to_le_bytes());
            let at = base + offset_of!(Name, len);
            row[at..at + 4].copy_from_slice(&name.len.to_le_bytes());
        }
    }
    Ok(bytes)
}
