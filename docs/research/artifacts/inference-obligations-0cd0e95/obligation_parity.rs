use super::*;
use std::collections::BTreeMap;

fn entries<K: std::fmt::Debug, V: std::fmt::Debug>(map: &HashMap<K, V>) -> BTreeMap<String, String> {
    map.iter().map(|(k, v)| (format!("{k:?}"), format!("{v:?}"))).collect()
}

fn snapshot(t: &ModuleTables) -> serde_json::Value {
    let ModuleTables {
        diagnostics, name_res, storage_roots, call_res, call_type_args, field_res,
        index_kind, pat_res, iter_slots, bodies, closures, opt_flatten, float_exprs,
        linear_exprs, linear_temps, linear_pats, drops, unwind_drops, bindings,
        holes, expr_tys, pat_tys,
    } = t;
    let bodies: BTreeMap<_, _> = bodies.iter().map(|(key, body)| {
        let cells: BTreeSet<_> = body.cells.iter().collect();
        (format!("{key:?}"), format!("{:?}", (body.slots, &body.slot_tys, cells)))
    }).collect();
    let closures: BTreeMap<_, _> = closures.iter().map(|(key, closure)| {
        let cells: BTreeSet<_> = closure.capture_cells.iter().collect();
        (format!("{key:?}"), format!("{:?}", (closure.escaping, &closure.captures, cells)))
    }).collect();
    let floats: BTreeSet<_> = float_exprs.iter().map(|expr| expr.0).collect();
    serde_json::json!({
        "diagnostics": diagnostics,
        "name_res": entries(name_res), "storage_roots": entries(storage_roots),
        "call_res": entries(call_res), "call_type_args": entries(call_type_args),
        "field_res": entries(field_res), "index_kind": entries(index_kind),
        "pat_res": entries(pat_res), "iter_slots": entries(iter_slots),
        "bodies": bodies, "closures": closures, "opt_flatten": entries(opt_flatten),
        "float_exprs": floats, "linear_exprs": entries(linear_exprs),
        "linear_temps": entries(linear_temps), "linear_pats": entries(linear_pats),
        "drops": entries(drops), "unwind_drops": entries(unwind_drops),
        "bindings": format!("{bindings:?}"), "holes": format!("{holes:?}"),
        "expr_tys": entries(expr_tys), "pat_tys": entries(pat_tys),
    })
}

#[test]
#[ignore]
fn capture_obligation_parity() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut pending = vec![root.join("tests/fixtures/embedded/programs")];
    let mut files = Vec::new();
    while let Some(path) = pending.pop() {
        for entry in std::fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|extension| extension == "wzi") {
                files.push(path);
            }
        }
    }
    files.sort();
    let mut rows = BTreeMap::new();
    for path in files {
        let source = std::fs::read_to_string(&path).unwrap();
        let analyzed = crate::project::analyze_source("main", "main.wzi", source);
        let checked = crate::check::check_program(&[("main".to_owned(), &analyzed.lowered.module)], 0);
        rows.insert(path.strip_prefix(root).unwrap().to_string_lossy().into_owned(), snapshot(&checked.module_tables[0]));
    }
    let target = std::env::var("WIZZY_OBLIGATION_PARITY_OUT").unwrap();
    std::fs::write(target, serde_json::to_vec(&rows).unwrap()).unwrap();
    eprintln!("captured {} complete ModuleTables snapshots", rows.len());
}
