use super::*;
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct InputModule {
    name: String,
    logical_path: String,
    source: String,
}

#[derive(Deserialize)]
struct Case {
    id: String,
    entry: usize,
    modules: Vec<InputModule>,
}

fn entries<K: std::fmt::Debug, V: std::fmt::Debug>(map: &HashMap<K, V>) -> BTreeMap<String, String> {
    map.iter().map(|(key, value)| (format!("{key:?}"), format!("{value:?}"))).collect()
}

fn snapshot(table: &ModuleTables) -> serde_json::Value {
    let ModuleTables {
        diagnostics, name_res, storage_roots, call_res, call_type_args, field_res,
        index_kind, pat_res, iter_slots, bodies, closures, opt_flatten, float_exprs,
        linear_exprs, linear_temps, linear_pats, drops, unwind_drops, bindings,
        holes, expr_tys, pat_tys,
    } = table;
    let bodies: BTreeMap<_, _> = bodies.iter().map(|(key, body)| {
        let BodyInfo { slots, slot_tys, param_bounds, cells } = body;
        let cells: BTreeSet<_> = cells.iter().collect();
        (format!("{key:?}"), format!("{:?}", (slots, slot_tys, param_bounds, cells)))
    }).collect();
    let closures: BTreeMap<_, _> = closures.iter().map(|(key, closure)| {
        let ClosureInfo { escaping, captures, capture_cells } = closure;
        let cells: BTreeSet<_> = capture_cells.iter().collect();
        (format!("{key:?}"), format!("{:?}", (escaping, captures, cells)))
    }).collect();
    let floats: BTreeSet<_> = float_exprs.iter().map(|expr| expr.0).collect();
    json!({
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
fn capture() {
    let inputs = std::fs::read(std::env::var("WIZZY_PATTERN_INPUTS").unwrap()).unwrap();
    let cases: Vec<Case> = serde_json::from_slice(&inputs).unwrap();
    let mut rows = Vec::new();
    let mut unique = HashMap::new();
    let mut tables = Vec::new();
    for case in cases {
        let modules: Vec<_> = case.modules.into_iter().map(|module| {
            crate::project::analyze_source(&module.name, &module.logical_path, module.source)
        }).collect();
        let syntax: Vec<_> = modules.iter().map(|module| module.syntax_diagnostics().to_vec()).collect();
        let checked = crate::project::check_modules(&modules, case.entry);
        let indices: Vec<_> = checked.module_tables().iter().map(|table| {
            let value = snapshot(table);
            let key = serde_json::to_string(&value).unwrap();
            *unique.entry(key).or_insert_with(|| {
                let index = tables.len();
                tables.push(value);
                index
            })
        }).collect();
        rows.push(json!({"id": case.id, "syntaxDiagnostics": syntax, "tables": indices}));
    }
    let result = json!({"cases": rows, "tables": tables});
    std::fs::write(std::env::var("WIZZY_PATTERN_OUTPUT").unwrap(), serde_json::to_vec(&result).unwrap()).unwrap();
}
