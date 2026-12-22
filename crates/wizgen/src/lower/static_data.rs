use std::mem::{align_of, offset_of, size_of};

use cranelift::module::{DataDescription, DataId, FuncId, Module};
use cranelift::object::ObjectModule;
use cranelift::prelude::types;
use wizexec::compiled::layouts::{Layout, Payload, Slot, StaticTable, Table};
use wizexec::compiled::sites::{Name, Site};

pub(super) fn define(
    module: &mut ObjectModule,
    table: Table<'_>,
    closers: &[(u32, FuncId)],
    callbacks: &[(u32, FuncId)],
) -> Result<DataId, String> {
    if size_of::<usize>() != 8 || module.target_config().pointer_type() != types::I64 {
        return Err("native layout data requires a 64-bit target and host".to_owned());
    }

    let mut close_by_layout = vec![None; table.layouts.len()];
    for &(index, function) in closers {
        let Some(slot) = close_by_layout.get_mut(index as usize) else {
            return Err(format!("native closer names unknown layout {index}"));
        };
        if slot.replace(function).is_some() {
            return Err(format!("native layout {index} has multiple closers"));
        }
    }
    let mut callback_by_layout = vec![None; table.layouts.len()];
    for &(index, function) in callbacks {
        let Some(slot) = callback_by_layout.get_mut(index as usize) else {
            return Err(format!("native callback names unknown layout {index}"));
        };
        if slot.replace(function).is_some() {
            return Err(format!("native layout {index} has multiple callbacks"));
        }
    }

    let layout_bytes = byte_count(table.layouts.len(), size_of::<Layout>())?;
    let mut layouts = vec![0; layout_bytes.max(size_of::<Layout>())];
    let mut layout_description = DataDescription::new();
    for (index, row) in table.layouts.iter().enumerate() {
        if row.close.is_some() || row.callback.is_some() {
            return Err(format!(
                "native layout {index} already has a function address"
            ));
        }
        let base = index * size_of::<Layout>();
        write_u32(
            &mut layouts,
            base + offset_of!(Layout, repr),
            row.repr as u32,
        );
        write_u32(&mut layouts, base + offset_of!(Layout, boxed), row.boxed.0);
        write_u32(
            &mut layouts,
            base + offset_of!(Layout, bridge),
            row.bridge.0,
        );
        write_u32(
            &mut layouts,
            base + offset_of!(Layout, kind),
            row.kind as u32,
        );
        write_u32(&mut layouts, base + offset_of!(Layout, first), row.first);
        write_u32(
            &mut layouts,
            base + offset_of!(Layout, variants),
            row.variants,
        );
        write_u32(
            &mut layouts,
            base + offset_of!(Layout, nominal),
            row.nominal,
        );
        write_u32(
            &mut layouts,
            base + offset_of!(Layout, host_release),
            row.host_release,
        );
        if let Some(function) = close_by_layout[index] {
            let offset = u32::try_from(base + offset_of!(Layout, close))
                .map_err(|_| "native layout table exceeds 4 GiB".to_owned())?;
            let reference = module.declare_func_in_data(function, &mut layout_description);
            layout_description.write_function_addr(offset, reference);
        }
        if let Some(function) = callback_by_layout[index] {
            let offset = u32::try_from(base + offset_of!(Layout, callback))
                .map_err(|_| "native layout table exceeds 4 GiB".to_owned())?;
            let reference = module.declare_func_in_data(function, &mut layout_description);
            layout_description.write_function_addr(offset, reference);
        }
    }
    let layouts_id = define_array(module, layout_description, layouts, align_of::<Layout>())?;

    let payload_bytes = byte_count(table.payloads.len(), size_of::<Payload>())?;
    let mut payloads = vec![0; payload_bytes.max(size_of::<Payload>())];
    for (index, row) in table.payloads.iter().enumerate() {
        let base = index * size_of::<Payload>();
        write_u32(&mut payloads, base + offset_of!(Payload, bytes), row.bytes);
        write_u32(&mut payloads, base + offset_of!(Payload, first), row.first);
        write_u32(
            &mut payloads,
            base + offset_of!(Payload, pointers),
            row.pointers,
        );
        write_u32(
            &mut payloads,
            base + offset_of!(Payload, slot_start),
            row.slot_start,
        );
        write_u32(
            &mut payloads,
            base + offset_of!(Payload, slot_count),
            row.slot_count,
        );
        write_name(&mut payloads, base + offset_of!(Payload, name), row.name);
    }
    let payloads_id = define_array(
        module,
        DataDescription::new(),
        payloads,
        align_of::<Payload>(),
    )?;

    let offset_bytes = byte_count(table.offsets.len(), size_of::<u32>())?;
    let mut offsets = vec![0; offset_bytes.max(size_of::<u32>())];
    for (index, &offset) in table.offsets.iter().enumerate() {
        write_u32(&mut offsets, index * size_of::<u32>(), offset);
    }
    let offsets_id = define_array(module, DataDescription::new(), offsets, align_of::<u32>())?;

    let slot_bytes = byte_count(table.slots.len(), size_of::<Slot>())?;
    let mut slots = vec![0; slot_bytes.max(size_of::<Slot>())];
    for (index, slot) in table.slots.iter().enumerate() {
        let base = index * size_of::<Slot>();
        write_u32(&mut slots, base + offset_of!(Slot, layout), slot.layout.0);
        write_u32(&mut slots, base + offset_of!(Slot, offset), slot.offset);
        write_u32(&mut slots, base + offset_of!(Slot, repr), slot.repr as u32);
        write_name(&mut slots, base + offset_of!(Slot, label), slot.label);
    }
    let slots_id = define_array(module, DataDescription::new(), slots, align_of::<Slot>())?;

    let mut names = table.names.as_bytes().to_vec();
    if names.is_empty() {
        names.push(0);
    }
    let names = crate::object::define(module, "wizzy_names", DataDescription::new(), names)?;
    let site_bytes = byte_count(table.sites.len(), size_of::<Site>())?;
    let mut sites = vec![0; site_bytes.max(size_of::<Site>())];
    for (row, site) in sites.chunks_exact_mut(size_of::<Site>()).zip(table.sites) {
        write_name(row, offset_of!(Site, function), site.function);
        write_name(row, offset_of!(Site, location), site.location);
        write_name(row, offset_of!(Site, declaration), site.declaration);
    }
    let sites = crate::object::define(module, "wizzy_sites", DataDescription::new(), sites)?;

    let mut root = vec![0; size_of::<StaticTable>()];
    write_u64(
        &mut root,
        offset_of!(StaticTable, site_count),
        table.sites.len() as u64,
    );
    write_u64(
        &mut root,
        offset_of!(StaticTable, layout_count),
        table.layouts.len() as u64,
    );
    write_u64(
        &mut root,
        offset_of!(StaticTable, payload_count),
        table.payloads.len() as u64,
    );
    write_u64(
        &mut root,
        offset_of!(StaticTable, offset_count),
        table.offsets.len() as u64,
    );
    write_u64(
        &mut root,
        offset_of!(StaticTable, slot_count),
        table.slots.len() as u64,
    );
    write_u64(
        &mut root,
        offset_of!(StaticTable, name_bytes),
        table.names.len() as u64,
    );
    let mut description = DataDescription::new();
    for (offset, data) in [
        (offset_of!(StaticTable, layouts), layouts_id),
        (offset_of!(StaticTable, payloads), payloads_id),
        (offset_of!(StaticTable, offsets), offsets_id),
        (offset_of!(StaticTable, slots), slots_id),
        (offset_of!(StaticTable, names), names),
        (offset_of!(StaticTable, sites), sites),
    ] {
        let reference = module.declare_data_in_data(data, &mut description);
        description.write_data_addr(offset as u32, reference, 0);
    }
    crate::object::define(module, "wizzy_layouts", description, root)
}

fn byte_count(count: usize, stride: usize) -> Result<usize, String> {
    count
        .checked_mul(stride)
        .filter(|&bytes| u32::try_from(bytes).is_ok())
        .ok_or_else(|| "native layout data exceeds 4 GiB".to_owned())
}

fn define_array(
    module: &mut ObjectModule,
    mut description: DataDescription,
    bytes: Vec<u8>,
    align: usize,
) -> Result<DataId, String> {
    description.define(bytes.into_boxed_slice());
    description.set_align(align as u64);
    let data = module
        .declare_anonymous_data(false, false)
        .map_err(|error| error.to_string())?;
    module
        .define_data(data, &description)
        .map_err(|error| error.to_string())?;
    Ok(data)
}

fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + size_of::<u32>()].copy_from_slice(&value.to_le_bytes());
}

fn write_name(bytes: &mut [u8], offset: usize, name: Name) {
    write_u32(bytes, offset + offset_of!(Name, offset), name.offset);
    write_u32(bytes, offset + offset_of!(Name, len), name.len);
}

fn write_u64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + size_of::<u64>()].copy_from_slice(&value.to_le_bytes());
}
