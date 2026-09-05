use std::fs::File;
use std::io::{BufWriter, Write};

use serde::Deserialize;
use serde_json::json;
use wizc::api::Session;
use wizc::project;

#[derive(Deserialize)]
struct Position {
    label: String,
    offset: u32,
}

#[derive(Deserialize)]
struct Case {
    id: String,
    source: String,
    positions: Vec<Position>,
}

fn main() {
    let arguments: Vec<_> = std::env::args().collect();
    assert_eq!(arguments.len(), 3, "input manifest and output path");
    let cases: Vec<Case> = serde_json::from_reader(File::open(&arguments[1]).unwrap()).unwrap();
    let mut output = BufWriter::new(File::create(&arguments[2]).unwrap());
    let mut written = 0;
    let mut synthetic = 0;
    let mut cases_with_holes = 0;
    for case in &cases {
        let session = Session::from_modules(
            vec![project::analyze_source("main", "main.wzi", case.source.clone())],
            0,
        );
        if case.id.starts_with("generated/") {
            assert!(!session.checked.has_errors(), "generated query fixture: {}", case.id);
        }
        let holes = session.holes();
        written += holes.len();
        cases_with_holes += usize::from(!holes.is_empty());
        let mut queries = Vec::new();
        for hole in &holes {
            let offset = hole.at.span.start;
            queries.push(json!({
                "origin": "written", "file": hole.at.file, "offset": offset,
                "fits": session.fits(&hole.at.file, offset),
                "context": session.context_for(&hole.at.file, offset),
            }));
        }
        for position in &case.positions {
            let fits = session.fits("main.wzi", position.offset);
            synthetic += usize::from(fits.is_some());
            queries.push(json!({
                "origin": "cursor", "label": position.label, "file": "main.wzi", "offset": position.offset,
                "fits": fits, "context": session.context_for("main.wzi", position.offset),
            }));
        }
        serde_json::to_writer(&mut output, &json!({
            "id": case.id, "holes": holes, "queries": queries, "diagnostics": session.diagnostics(),
        }))
        .unwrap();
        writeln!(output).unwrap();
    }
    output.flush().unwrap();
    eprintln!("{} cases, {cases_with_holes} with holes, {written} written holes, {synthetic} answered cursor positions", cases.len());
}
