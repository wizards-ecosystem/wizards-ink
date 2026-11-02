use super::*;

fn prepared_project() -> Project {
    Project {
        root: PathBuf::from("prepared"),
        sources: SourceTotals {
            modules: 1,
            lines: 2,
            bytes: 3,
        },
    }
}

#[test]
fn options_validate_every_surface() {
    let parse = |args: &[&str]| options(args.iter().map(|arg| (*arg).to_string()));
    assert!(parse(&["--input-checkpoint"]).unwrap().input_checkpoint);
    assert!(!parse(&[]).unwrap().input_checkpoint);
    assert_eq!(
        parse(&["100000", "--shape", "holes", "--clients", "2"])
            .unwrap()
            .lines,
        100000
    );
    for args in [
        vec!["--unknown", "1"],
        vec!["--lines", "0"],
        vec!["--clients", "0"],
        vec!["--repeats", "1001"],
        vec!["--shape", "unknown"],
        vec!["--shape"],
        vec!["--clients", "2", "--clients", "3"],
        vec!["1000", "--lines", "2000"],
        vec!["--input-checkpoint", "--input-checkpoint"],
        vec!["--input-checkpoint", "true"],
    ] {
        assert!(parse(&args).is_err(), "{args:?}");
    }
}

#[test]
fn input_checkpoint_requires_complete_flush_and_exact_bounded_acknowledgment() {
    let options = options(Vec::new()).unwrap();
    let project = prepared_project();
    for acknowledgment in [
        b"start\n".as_slice(),
        b"",
        b"start",
        b"start\r\n",
        b"start\nextra",
        b" start\n",
    ] {
        let mut output = Vec::new();
        let mut input = std::io::Cursor::new(acknowledgment);
        let result = input_checkpoint(&project, &options, &mut output, &mut input);
        assert_eq!(result.is_ok(), acknowledgment == b"start\n");
        assert_eq!(output.last(), Some(&b'\n'));
        assert_eq!(
            serde_json::from_slice::<Value>(&output).unwrap(),
            json!([
                "wizzy-scale-input-ready",
                1,
                "prepared",
                "regular",
                10000,
                1,
                2,
                3
            ])
        );
        assert!(input.position() <= 7);
    }
}

#[test]
fn input_checkpoint_io_failure_and_panic_precede_acknowledgment() {
    struct BrokenIo(bool);
    impl std::io::Write for BrokenIo {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            if self.0 {
                Ok(data.len())
            } else {
                Err(std::io::Error::other("write"))
            }
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("flush"))
        }
    }
    impl std::io::Read for BrokenIo {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            if self.0 {
                panic!("input checkpoint stop")
            }
            Err(std::io::Error::other("read"))
        }
    }
    let options = options(Vec::new()).unwrap();
    let project = prepared_project();
    for flushed in [false, true] {
        let mut input = std::io::Cursor::new(b"start\n");
        assert!(input_checkpoint(&project, &options, &mut BrokenIo(flushed), &mut input).is_err());
        assert_eq!(input.position(), 0);
    }
    assert!(input_checkpoint(&project, &options, &mut Vec::new(), &mut BrokenIo(false)).is_err());
    assert!(
        std::panic::catch_unwind(|| input_checkpoint(
            &project,
            &options,
            &mut Vec::new(),
            &mut BrokenIo(true)
        ))
        .is_err()
    );
}

#[test]
fn percentile_samples_preserve_raw_order_and_missing_is_not_zero() {
    let value = distribution(&[9, 1, 7, 3]);
    assert_eq!(value["samples"], json!([9, 1, 7, 3]));
    assert_eq!(value["p50_ns"], 3);
    assert_eq!(value["p95_ns"], 9);
    assert_eq!(distribution(&[])["status"], "missing");
}

#[test]
fn compiler_refusal_has_no_success_latency() {
    assert_eq!(type_answer(Ok(None))["status"], "no-answer");
    assert_eq!(type_answer(Ok(Some("Int".into())))["status"], "completed");
    assert_eq!(failure(&CompilerError::Cancelled)["status"], "refused");
    assert!(
        failure(&CompilerError::Cancelled)
            .get("elapsed_ns")
            .is_none()
    );
}

#[test]
fn measured_edit_and_shared_clients_preserve_failure_boundaries() {
    let request = new_request();
    let source = "fn answer() -> Int { 1 }\nfn main() { let _ = answer() }\n";
    let mut session = Session::from_buffer_with_request(&request, "main.wzi", source).unwrap();
    let edit = edit_sample(
        &mut session,
        "main.wzi",
        "fn answer() -> Int { 2 }\nfn main() { let _ = answer() }\n",
    );
    assert_eq!(edit["outcome"]["errors"], 0);
    assert_eq!(edit["query_counts"]["check"], 1);
    assert_eq!(edit["semantic_query_counts"]["inference_executions"], 1);
    assert!(
        edit["semantic_query_counts"]["inference_reuses"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert_eq!(edit["result_identities"]["status"], "completed");
    assert!(
        edit["result_identities"]["same_immutable_result"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert_eq!(edit["result_identities"]["unmatched_after"], 1);
    for phase in ["inference", "linearity", "effect", "reach", "determinism"] {
        let counts = &edit["semantic_query_counts"];
        assert_eq!(counts[format!("{phase}_executions")], 1);
        assert!(counts[format!("{phase}_reuses")].as_u64().unwrap() > 0);
        let owners = &edit["result_identities"]["phases"][phase];
        assert_eq!(owners["status"], "completed");
        assert!(owners["same_immutable_result"].as_u64().unwrap() > 0);
        assert_eq!(owners["unmatched_after"], 1);
    }
    assert_eq!(
        edit["result_identities"]["phases"]["channel_shape"]["status"],
        "completed"
    );
    assert_eq!(edit["semantic_query_counts"]["channel_shape_executions"], 0);
    assert!(
        edit["semantic_query_counts"]["channel_shape_reuses"]
            .as_u64()
            .unwrap()
            > 0
    );
    let shapes = &edit["result_identities"]["phases"]["channel_shape"];
    assert!(shapes["same_immutable_result"].as_u64().unwrap() > 0);
    assert_eq!(shapes["before"], shapes["same_immutable_result"]);
    assert_eq!(shapes["after"], shapes["same_immutable_result"]);

    let published = session.source("main.wzi").unwrap().unwrap().to_string();
    let revision = session.revision("main.wzi").unwrap();
    for cancelled in [false, true] {
        let mut limits = CompilerProfile::default().limits();
        if !cancelled {
            limits.work = 0;
        }
        let request = CompilerRequest::new(limits.validate().unwrap());
        if cancelled {
            request.cancel_handle().cancel();
        }
        let error = match session.prepare_edit_with_request(&request, "main.wzi", source) {
            Err(error) => error,
            Ok(_) => panic!("stopped candidate must refuse"),
        };
        assert_eq!(
            error.code(),
            if cancelled {
                "compiler-cancelled"
            } else {
                "compiler-budget-exceeded"
            }
        );
        assert_eq!(
            session.source("main.wzi").unwrap(),
            Some(published.as_str())
        );
        assert_eq!(session.revision("main.wzi").unwrap(), revision);
    }
    let clients = concurrent(&session, "main.wzi", 20, 2, 2);
    assert_eq!(clients["samples"].as_array().unwrap().len(), 4);
    for client in [0, 1] {
        assert_eq!(
            clients["samples"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|sample| sample["client"] == client)
                .count(),
            2
        );
    }
    let missing = concurrent(&session, "absent.wzi", 0, 2, 1);
    assert!(
        missing["samples"]
            .as_array()
            .unwrap()
            .iter()
            .all(|sample| sample["outcome"]["status"] == "no-answer")
    );
    let failed = std::thread::spawn(|| -> Vec<Value> { panic!("client control") }).join();
    assert_eq!(
        client_result(7, failed),
        vec![json!({"client":7,"repeat":null,"status":"worker-panic"})]
    );
}

#[test]
fn generated_exported_type_edit_is_well_typed_and_replaces_a_real_shape() {
    let source = format!("{}\nfn main() {{}}\n", library(0));
    let request = new_request();
    let mut session = Session::from_buffer_with_request(&request, "main.wzi", &source).unwrap();
    request.try_publish().unwrap();
    let changed = exported_type_edit(&source);
    assert_ne!(source, changed);
    let edit = edit_sample(&mut session, "main.wzi", &changed);
    assert_eq!(edit["outcome"]["errors"], 0, "{edit}");
    assert_eq!(edit["semantic_query_counts"]["channel_shape_executions"], 1);
    let shapes = &edit["result_identities"]["phases"]["channel_shape"];
    assert_eq!(shapes["unmatched_before"], 1);
    assert_eq!(shapes["unmatched_after"], 1);
    assert!(shapes["same_immutable_result"].as_u64().unwrap() > 0);
    let fresh_request = new_request();
    let fresh = Session::from_buffer_with_request(&fresh_request, "main.wzi", &changed).unwrap();
    fresh_request.try_publish().unwrap();
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
}

#[test]
fn nominal_shape_queries_preserve_published_owners_and_measure_real_edits() {
    let source = "struct Item { value: Int }\nenum Choice { Empty, Full(Item) }\nfn answer() -> Int { 1 }\nfn main() {}\n";
    let request = new_request();
    let mut session = Session::from_buffer_with_request(&request, "main.wzi", source).unwrap();
    request.try_publish().unwrap();
    let (original, _) = shape_identities(&session).unwrap();
    assert_eq!(
        original.iter().filter(|row| row.module == "main").count(),
        2
    );
    assert!(
        original
            .iter()
            .any(|row| row.name == "Item" && row.kind == wizc::check::ShapeKind::Struct)
    );
    assert!(
        original
            .iter()
            .any(|row| row.name == "Choice" && row.kind == wizc::check::ShapeKind::Enum)
    );

    let measured = new_request();
    let rows = session.shape_results_with_request(&measured).unwrap();
    measured.try_publish().unwrap();
    let measured_usage = measured.usage();
    drop(rows);
    for (work, storage, succeeds) in [
        (measured_usage.work, measured_usage.storage, true),
        (measured_usage.work - 1, measured_usage.storage, false),
        (measured_usage.work, measured_usage.storage - 1, false),
    ] {
        let mut limits = CompilerProfile::default().limits();
        limits.work = work;
        limits.storage = storage;
        let request = CompilerRequest::new(limits.validate().unwrap());
        let result = session.shape_results_with_request(&request);
        if succeeds {
            let rows = result.unwrap();
            request.try_publish().unwrap();
            assert_eq!(request.usage(), measured_usage);
            assert_eq!(rows.len(), original.len());
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert!(request.try_publish().is_err());
        }
    }
    let cancelled = new_request();
    cancelled.cancel_handle().cancel();
    assert!(matches!(
        session.shape_results_with_request(&cancelled),
        Err(CompilerError::Cancelled)
    ));
    let withdrawn = new_request();
    let rows = session.shape_results_with_request(&withdrawn).unwrap();
    withdrawn.cancel_handle().cancel();
    assert!(matches!(
        withdrawn.try_publish(),
        Err(CompilerError::Cancelled)
    ));
    drop(rows);
    let (unchanged, _) = shape_identities(&session).unwrap();
    let compared = shape_identity_comparison(&original, &unchanged);
    assert_eq!(compared["before"], compared["same_immutable_result"]);
    assert_eq!(compared["after"], compared["same_immutable_result"]);

    let changed = source.replace("value: Int", "value: Channel<Int>");
    let edit = edit_sample(&mut session, "main.wzi", &changed);
    assert_eq!(edit["outcome"]["errors"], 0);
    let counts = &edit["semantic_query_counts"];
    assert_eq!(counts["channel_shape_executions"], 2);
    assert_eq!(counts["channel_shape_component_solves"], 2);
    assert!(counts["channel_shape_iterations"].as_u64().unwrap() >= 2);
    let owners = &edit["result_identities"]["phases"]["channel_shape"];
    assert_eq!(owners["unmatched_before"], 2);
    assert_eq!(owners["unmatched_after"], 2);
    assert!(owners["same_immutable_result"].as_u64().unwrap() > 0);
    let fresh_request = new_request();
    let fresh = Session::from_buffer_with_request(&fresh_request, "main.wzi", &changed).unwrap();
    fresh_request.try_publish().unwrap();
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.checked.effects().fns, fresh.checked.effects().fns);
}

#[test]
fn phase_owner_matching_is_one_to_one_and_reports_absent_owners() {
    let request = new_request();
    let session = Session::from_buffer_with_request(&request, "main.wzi",
        "let number: Int = 1\nfn pick(x: Int) -> Int { x }\nfn pick(x: String) -> String { x }\nfn main() {\nlet _ = pick(number)\nlet _ = pick(\"a\")\n}\n").unwrap();
    let (rows, _) = identities(&session).unwrap();
    let found = diagnostics(&session).unwrap();
    assert_eq!(found["errors"], 0, "{found}");
    let duplicate = |row: &InferenceResult| InferenceResult {
        module: row.module.clone(),
        name: row.name.clone(),
        kind: row.kind,
        declaration: row.declaration,
        identity: row.identity.clone(),
        linearity_identity: row.linearity_identity.clone(),
        effect_identity: row.effect_identity.clone(),
        reach_identity: row.reach_identity.clone(),
        determinism_identity: row.determinism_identity.clone(),
    };
    let picks: Vec<_> = rows
        .iter()
        .filter(|row| row.module == "main" && row.name == "pick")
        .collect();
    assert_eq!(picks.len(), 2);
    let before = vec![duplicate(picks[0]), duplicate(picks[1])];
    let after = vec![duplicate(picks[0]), duplicate(picks[0])];
    let report = identity_comparison(&before, &after);
    for phase in ["inference", "linearity", "effect", "reach", "determinism"] {
        assert_eq!(
            report["phases"][phase]["same_immutable_result"], 1,
            "{phase}: {report}"
        );
        assert_eq!(report["phases"][phase]["unmatched_before"], 1);
        assert_eq!(report["phases"][phase]["unmatched_after"], 1);
    }
    let constant = rows.iter().find(|row| row.name == "number").unwrap();
    let report = identity_comparison(&[duplicate(constant)], &[duplicate(constant)]);
    assert_eq!(report["phases"]["inference"]["same_immutable_result"], 1);
    assert_eq!(report["phases"]["reach"]["before"], 0);
    assert_eq!(report["phases"]["reach"]["absent_before"], 1);
    assert_eq!(report["phases"]["reach"]["absent_after"], 1);
}

#[test]
fn known_completion_and_rename_sites_return_real_answers() {
    let source = "fn identity(x: Int) -> Int { x }\nfn main() {\n    let value = 1\n    let _ = identity(value)\n}\n";
    let request = new_request();
    let session = Session::from_buffer_with_request(&request, "main.wzi", source).unwrap();
    let offset = source.find("identity(value)").unwrap() + "identity(".len();
    let answer = session.fits("main.wzi", offset as u32).unwrap().unwrap();
    assert_eq!(answer.expected, "Int");
    assert!(
        answer
            .fits
            .iter()
            .any(|fit| fit.text == "value" && fit.ty == "Int")
    );
    let mut config = options(std::iter::empty()).unwrap();
    config.lines = 1;
    let project = write_project(&config).unwrap();
    std::fs::write(project.root.join("src/main.wzi"), source).unwrap();
    let session = Session::open_project(&project.root).unwrap();
    let file = file_ending(&session, "/src/main.wzi").unwrap();
    let changed = session.rename(&file, 3, "measured_identity").unwrap();
    assert_eq!(
        changed
            .edits
            .iter()
            .map(|file| file.edits.len())
            .sum::<usize>(),
        2
    );
    drop(session);
    std::fs::remove_dir_all(&project.root).unwrap();
}

#[test]
fn only_a_direct_run_removes_its_scratch_project() {
    let mut config = options(std::iter::empty()).unwrap();
    config.lines = 1;
    let report = run(&config);
    assert_eq!(report["status"], "measured", "{report}");
    assert!(!Path::new(report["root"].as_str().unwrap()).exists());

    let kept = write_project(&config).unwrap();
    config.input_checkpoint = true;
    retire_project(&kept, &config);
    assert!(kept.root.join("src/main.wzi").exists());
    std::fs::remove_dir_all(&kept.root).unwrap();
}

#[test]
fn a_failed_write_leaves_no_partial_project() {
    let mut config = options(std::iter::empty()).unwrap();
    config.shape = Shape::Selfhost;
    let scratch = std::env::temp_dir().join(format!("wizzy-scale-partial-{}", std::process::id()));
    std::fs::create_dir_all(scratch.join("stale")).unwrap();
    config.repository = scratch.join("absent");
    assert!(write_project_at(&config, scratch.clone()).is_err());
    assert!(!scratch.exists());
}
