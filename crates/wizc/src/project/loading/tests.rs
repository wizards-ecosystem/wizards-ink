use super::*;

use crate::compiler_control::materialize::COLLECTION_SHELL_RETIREMENT_WORK;
use crate::compiler_control::{CompilerLimits, CompilerProfile, CompilerUsage};

#[derive(PartialEq, Eq, Debug)]
enum RetirementEvent {
    Charge(CompilerUsage),
    Poll,
}

#[derive(Default)]
struct RetirementTrace {
    events: std::cell::RefCell<Vec<RetirementEvent>>,
}

impl Budget for RetirementTrace {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.events
            .borrow_mut()
            .push(RetirementEvent::Charge(usage));
        Ok(())
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.events.borrow_mut().push(RetirementEvent::Poll);
        Ok(())
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        error
    }

    fn overflow_error(&self) -> CompilerError {
        CompilerError::Invalidated
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        None
    }
}

struct FakeAccess {
    entries: Vec<PathBuf>,
    present: bool,
    visited: std::cell::Cell<usize>,
}

impl SourceAccess for FakeAccess {
    fn visit_source_paths(
        &self,
        request: &CompilerRequest,
        directory: &Path,
        _failure: LoadFailureMode,
        _invalid: InvalidSource,
        visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
    ) -> Result<bool, CompilerError> {
        if !self.present {
            return Ok(false);
        }
        for entry in &self.entries {
            if entry.parent() != Some(directory) {
                continue;
            }
            self.visited.set(self.visited.get() + 1);
            visit(copy_path_with_request(request, entry)?)?;
        }
        Ok(true)
    }

    fn read_source(
        &self,
        _request: &CompilerRequest,
        path: &Path,
        _failure: LoadFailureMode,
    ) -> Result<String, CompilerError> {
        panic!("unexpected disk read for {}", path.display())
    }
}

struct PartialFailureAccess {
    entry: PathBuf,
    entered: std::cell::Cell<usize>,
    visited: std::cell::Cell<usize>,
    entry_work: std::cell::Cell<u64>,
}

impl SourceAccess for PartialFailureAccess {
    fn visit_source_paths(
        &self,
        request: &CompilerRequest,
        directory: &Path,
        failure: LoadFailureMode,
        _invalid: InvalidSource,
        visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
    ) -> Result<bool, CompilerError> {
        self.entered.set(self.entered.get() + 1);
        self.entry_work.set(request.usage().work);
        if self.entry.parent() == Some(directory) {
            let path = copy_path_with_request(request, &self.entry)?;
            self.visited.set(self.visited.get() + 1);
            visit(path)?;
        }
        let error = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "y");
        Err(failure.resolve(
            request.control(),
            LoadError::unreadable_in(request.control(), directory, &error),
        ))
    }

    fn read_source(
        &self,
        _request: &CompilerRequest,
        path: &Path,
        _failure: LoadFailureMode,
    ) -> Result<String, CompilerError> {
        panic!("unexpected disk read for {}", path.display())
    }
}

#[derive(Clone, Copy)]
enum PartialModuleLoad {
    Program,
    Project,
}

fn unreadable(request: &CompilerRequest) -> CompilerError {
    let error = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "y");
    LoadFailureMode::Stop.resolve(
        request.control(),
        LoadError::unreadable_in(request.control(), Path::new("x"), &error),
    )
}

fn request(work: u64, storage: u64) -> CompilerRequest {
    CompilerRequest::new(
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

fn sorted_paths(mut paths: Vec<PathBuf>) -> (Vec<PathBuf>, CompilerUsage) {
    let request = CompilerRequest::new(CompilerProfile::default());
    sort_paths(&request, &mut paths).unwrap();
    let usage = request.usage();
    request.try_publish().unwrap();
    (paths, usage)
}

fn partial_module_load(
    shape: PartialModuleLoad,
    request: &CompilerRequest,
    calls: &std::cell::Cell<usize>,
    second_entry_work: &std::cell::Cell<u64>,
) -> Result<(), CompilerError> {
    let root = PathBuf::from("partial-module-owner");
    let access = FakeAccess {
        entries: Vec::new(),
        present: false,
        visited: std::cell::Cell::new(0),
    };
    let mut analyze = |name: &str, path: &str, source: &str, _origin: ModuleOrigin| {
        calls.set(calls.get() + 1);
        if calls.get() == 2 {
            second_entry_work.set(request.usage().work);
            assert!(request.cancel_handle().cancel());
            return Err(CompilerError::Cancelled);
        }
        analysis::analyze_source(name, path, source.to_owned())
    };
    match shape {
        PartialModuleLoad::Program => {
            let entry = root.join("main.wzi");
            let sources = vec![
                (
                    entry.display().to_string(),
                    "import dep\nfn main() {}\n".to_string(),
                ),
                (
                    root.join("dep.wzi").display().to_string(),
                    "fn value() {}\n".to_string(),
                ),
            ];
            SourceLookup {
                request,
                sources: &sources,
                access: &access,
                failure: LoadFailureMode::Stop,
            }
            .load_program(&entry, &mut analyze)
            .map(drop)
        }
        PartialModuleLoad::Project => {
            let sources = vec![
                (
                    root.join("src/a.wzi").display().to_string(),
                    "fn a() {}\n".to_string(),
                ),
                (
                    root.join("src/b.wzi").display().to_string(),
                    "fn b() {}\n".to_string(),
                ),
            ];
            SourceLookup {
                request,
                sources: &sources,
                access: &access,
                failure: LoadFailureMode::Stop,
            }
            .load_project(&root, &mut analyze)
            .map(drop)
        }
    }
}

#[test]
fn module_collection_finish_has_one_leading_and_one_final_poll() {
    let budget = RetirementTrace::default();
    let modules = Vec::<ModuleData>::new();
    crate::compiler_control::materialize::finish_owned(
        &budget,
        modules,
        Ok::<(), CompilerError>(()),
        |meter, modules| retire_module_data_collection(meter, modules),
    )
    .unwrap();

    assert_eq!(
        &*budget.events.borrow(),
        &[
            RetirementEvent::Poll,
            RetirementEvent::Charge(CompilerUsage {
                work: COLLECTION_SHELL_RETIREMENT_WORK,
                ..CompilerUsage::default()
            }),
            RetirementEvent::Poll,
        ]
    );
}

#[test]
fn program_and_project_modules_precharge_partial_owner_retirement() {
    for shape in [PartialModuleLoad::Program, PartialModuleLoad::Project] {
        let measured = CompilerRequest::new(CompilerProfile::default());
        let calls = std::cell::Cell::new(0);
        let boundary = std::cell::Cell::new(0);
        assert_eq!(
            partial_module_load(shape, &measured, &calls, &boundary),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(calls.get(), 2);
        let boundary = boundary.get();
        assert!(boundary > COLLECTION_SHELL_RETIREMENT_WORK + MODULE_DATA_RETIREMENT_WORK);
        assert_eq!(measured.usage().work, boundary);
        assert_eq!(measured.try_publish(), Err(CompilerError::Cancelled));

        let exact = request(boundary, CompilerLimits::V1.storage);
        let calls = std::cell::Cell::new(0);
        let exact_boundary = std::cell::Cell::new(0);
        assert_eq!(
            partial_module_load(shape, &exact, &calls, &exact_boundary),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(calls.get(), 2);
        assert_eq!(exact_boundary.get(), boundary);
        assert_eq!(exact.usage().work, boundary);
        assert_eq!(exact.try_publish(), Err(CompilerError::Cancelled));

        let one_under = request(boundary - 1, CompilerLimits::V1.storage);
        let calls = std::cell::Cell::new(0);
        let refused_boundary = std::cell::Cell::new(0);
        let error = partial_module_load(shape, &one_under, &calls, &refused_boundary)
            .expect_err("second module owner requires its whole retirement permit");
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(calls.get(), 1);
        assert_eq!(refused_boundary.get(), 0);
        assert_eq!(
            one_under.usage().work,
            boundary - MODULE_DATA_RETIREMENT_WORK
        );
        assert_eq!(one_under.try_publish(), Err(error));

        let no_shell = request(0, CompilerLimits::V1.storage);
        let calls = std::cell::Cell::new(0);
        let boundary = std::cell::Cell::new(0);
        let error = partial_module_load(shape, &no_shell, &calls, &boundary)
            .expect_err("module collection requires its retirement permit");
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(calls.get(), 0);
        assert_eq!(boundary.get(), 0);
        assert_eq!(no_shell.usage(), CompilerUsage::default());
        assert_eq!(no_shell.try_publish(), Err(error));
    }
}

#[test]
fn load_error_text_has_exact_limits_and_sticky_abnormal_exits() {
    let measured = CompilerRequest::new(CompilerProfile::default());
    let baseline = unreadable(&measured);
    assert_eq!(
        baseline,
        CompilerError::Load(LoadError {
            code: "cannot-read",
            path: "x".into(),
            message: "cannot read x: permission denied".into(),
        })
    );
    let usage = measured.usage();
    assert_eq!(
        usage,
        CompilerUsage {
            work: 65,
            storage: 116,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(unreadable(&measured), baseline);
    assert_eq!(measured.usage(), usage);
    assert_eq!(measured.try_publish(), Err(baseline.clone()));

    let exact = request(usage.work, usage.storage);
    assert_eq!(unreadable(&exact), baseline);
    assert_eq!(exact.usage(), usage);

    for limited in [
        request(usage.work - 1, usage.storage),
        request(usage.work, usage.storage - 1),
    ] {
        let error = unreadable(&limited);
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(limited.poll(), Err(error.clone()));
        assert_eq!(limited.try_publish(), Err(error));
    }

    let cancelled = request(usage.work, usage.storage);
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(unreadable(&cancelled), CompilerError::Cancelled);
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn joined_paths_refuse_before_allocating_a_result() {
    let base = Path::new("root");
    let child = Path::new("src");
    let measured = CompilerRequest::new(CompilerProfile::default());
    let baseline = join_path_with_request(&measured, base, child).unwrap();
    assert_eq!(baseline, base.join(child));
    let usage = measured.usage();
    assert_eq!(
        usage,
        CompilerUsage {
            work: 9,
            storage: 72,
            ..CompilerUsage::default()
        }
    );

    let exact = request(usage.work, usage.storage);
    assert_eq!(join_path_with_request(&exact, base, child), Ok(baseline));
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for limited in [
        request(usage.work - 1, usage.storage),
        request(usage.work, usage.storage - 1),
    ] {
        let error = join_path_with_request(&limited, base, child).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(limited.usage(), CompilerUsage::default());
        assert_eq!(limited.poll(), Err(error.clone()));
        assert_eq!(limited.try_publish(), Err(error));
    }

    let cancelled = request(usage.work, usage.storage);
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        join_path_with_request(&cancelled, base, child),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}

#[test]
fn seen_name_reservation_has_exact_limits_and_preserves_the_set_on_refusal() {
    let measured = CompilerRequest::new(CompilerProfile::default());
    let mut measured_set = HashSet::new();
    let mut measured_capacity = 0;
    insert_seen(
        &measured,
        &mut measured_set,
        &mut measured_capacity,
        "x".into(),
    )
    .unwrap();
    assert_eq!(measured_set, HashSet::from(["x".to_string()]));
    assert_eq!(measured_capacity, 4);
    let usage = measured.usage();
    assert_eq!(
        usage,
        CompilerUsage {
            work: 2,
            storage: 96,
            ..CompilerUsage::default()
        }
    );

    let exact = request(usage.work, usage.storage);
    let mut exact_set = HashSet::new();
    let mut exact_capacity = 0;
    insert_seen(&exact, &mut exact_set, &mut exact_capacity, "x".into()).unwrap();
    assert_eq!(exact_set, measured_set);
    assert_eq!(exact_capacity, measured_capacity);
    assert_eq!(exact.usage(), usage);

    for limited in [
        request(usage.work - 1, usage.storage),
        request(usage.work, usage.storage - 1),
    ] {
        let mut values = HashSet::new();
        let mut capacity = 0;
        let error = insert_seen(&limited, &mut values, &mut capacity, "x".into()).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert!(values.is_empty());
        assert_eq!(capacity, 0);
        assert_eq!(limited.poll(), Err(error.clone()));
        assert_eq!(limited.try_publish(), Err(error));
    }

    let cancelled = request(usage.work, usage.storage);
    assert!(cancelled.cancel_handle().cancel());
    let mut values = HashSet::new();
    let mut capacity = 0;
    assert_eq!(
        insert_seen(&cancelled, &mut values, &mut capacity, "x".into()),
        Err(CompilerError::Cancelled)
    );
    assert!(values.is_empty());
    assert_eq!(capacity, 0);
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}

#[test]
fn module_path_scans_and_stem_copy_have_exact_request_limits() {
    let path = Path::new("src/Main.wzi");
    let scans = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        module_stem_text_with_request(&scans, path).unwrap(),
        Some("Main")
    );
    let scan_work = scans.usage().work;
    scans.try_publish().unwrap();

    let no_name_owner = request(scan_work, CompilerLimits::V1.storage);
    let error = module_name_with_request(&no_name_owner, path, LoadFailureMode::Stop).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(no_name_owner.usage().work, scan_work);
    assert_eq!(no_name_owner.usage().storage, 0);
    assert_eq!(no_name_owner.try_publish(), Err(error));

    let no_name_copy = request(scan_work + 1, CompilerLimits::V1.storage);
    let error = module_name_with_request(&no_name_copy, path, LoadFailureMode::Stop).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(no_name_copy.usage().work, scan_work);
    assert_eq!(no_name_copy.usage().storage, 0);
    assert_eq!(no_name_copy.try_publish(), Err(error));

    let measured = CompilerRequest::new(CompilerProfile::default());
    assert!(path_extension_is_with_request(&measured, path, "wzi").unwrap());
    assert!(path_file_stem_is_with_request(&measured, path, "Main").unwrap());
    assert_eq!(
        module_name_with_request(&measured, path, LoadFailureMode::Stop).unwrap(),
        "Main"
    );
    let usage = measured.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);

    let exact = request(usage.work, usage.storage);
    assert!(path_extension_is_with_request(&exact, path, "wzi").unwrap());
    assert!(path_file_stem_is_with_request(&exact, path, "Main").unwrap());
    assert_eq!(
        module_name_with_request(&exact, path, LoadFailureMode::Stop).unwrap(),
        "Main"
    );
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for limited in [
        request(usage.work - 1, usage.storage),
        request(usage.work, usage.storage - 1),
    ] {
        let result = (|| {
            path_extension_is_with_request(&limited, path, "wzi")?;
            path_file_stem_is_with_request(&limited, path, "Main")?;
            module_name_with_request(&limited, path, LoadFailureMode::Stop)
        })();
        let error = result.unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(limited.poll(), Err(error.clone()));
        assert_eq!(limited.try_publish(), Err(error));
    }

    let cancelled = request(usage.work, usage.storage);
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        path_extension_is_with_request(&cancelled, path, "wzi"),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}

#[test]
fn module_lookup_scans_the_directory_before_returning_an_exact_match() {
    let directory = Path::new("root");
    let wanted = directory.join("wanted.wzi");
    let later = directory.join("a-much-longer-ignored-name.wzi");
    let lookup = |entries| {
        let access = FakeAccess {
            entries,
            present: true,
            visited: std::cell::Cell::new(0),
        };
        let request = CompilerRequest::new(CompilerProfile::default());
        let found = SourceLookup {
            request: &request,
            sources: &[],
            access: &access,
            failure: LoadFailureMode::Stop,
        }
        .find_module(directory, "wanted");
        let visited = access.visited.get();
        let usage = request.usage();
        request.try_publish().unwrap();
        (found, visited, usage)
    };

    let forward = lookup(vec![wanted.clone(), later.clone()]);
    let reverse = lookup(vec![later, wanted.clone()]);
    assert_eq!(forward.0, Ok(Some(wanted.clone())));
    assert_eq!(reverse.0, forward.0);
    assert_eq!(forward.1, 2);
    assert_eq!(reverse.1, forward.1);
    assert_eq!(reverse.2, forward.2);

    for entries in [
        vec![
            wanted.clone(),
            directory.join("a-much-longer-ignored-name.wzi"),
        ],
        vec![directory.join("a-much-longer-ignored-name.wzi"), wanted],
    ] {
        let access = FakeAccess {
            entries,
            present: true,
            visited: std::cell::Cell::new(0),
        };
        let limited = request(forward.2.work - 1, CompilerLimits::V1.storage);
        let error = SourceLookup {
            request: &limited,
            sources: &[],
            access: &access,
            failure: LoadFailureMode::Stop,
        }
        .find_module(directory, "wanted")
        .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(limited.poll(), Err(error.clone()));
        assert_eq!(limited.try_publish(), Err(error));
    }
}

#[test]
fn editor_only_modules_survive_missing_directories_in_sorted_order() {
    let root = PathBuf::from("editor-only-project");
    let sources = vec![
        (
            root.join("src/zeta.wzi").display().to_string(),
            String::new(),
        ),
        (
            format!("untitled:{}", root.join("src/ghost.wzi").display()),
            String::new(),
        ),
        (
            root.join("src/alpha.wzi").display().to_string(),
            String::new(),
        ),
        (
            root.join("tests/beta.wzi").display().to_string(),
            String::new(),
        ),
    ];
    let access = FakeAccess {
        entries: Vec::new(),
        present: false,
        visited: std::cell::Cell::new(0),
    };
    let request = CompilerRequest::new(CompilerProfile::default());
    let db = RootDatabase::default();
    let role = analysis::check_path_role_with_request(&request, &root).unwrap();
    let (modules, _) = SourceLookup {
        request: &request,
        sources: &sources,
        access: &access,
        failure: LoadFailureMode::Stop,
    }
    .load_project(&root, &mut |name, path, source, origin| {
        db.with_database(|db| analysis::analyze(&request, db, &role, name, path, source, origin))
    })
    .unwrap();

    assert_eq!(
        modules
            .iter()
            .filter(|module| !module.is_prelude())
            .map(|module| module.name.as_str())
            .collect::<Vec<_>>(),
        ["alpha", "zeta", "beta"]
    );
    assert_eq!(access.visited.get(), 0);
    request.try_publish().unwrap();
}

fn load_entry(
    source: &str,
    import_edges: u64,
    siblings: usize,
) -> (Result<(), CompilerError>, usize, u64) {
    let directory = PathBuf::from("entry-only");
    let entry = directory.join("main.wzi");
    let sources = vec![(entry.display().to_string(), source.to_string())];
    let access = FakeAccess {
        entries: std::iter::once(entry.clone())
            .chain((0..siblings).map(|at| directory.join(format!("sibling{at}.wzi"))))
            .collect(),
        present: true,
        visited: std::cell::Cell::new(0),
    };
    let request = CompilerRequest::new(
        CompilerLimits {
            import_edges,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let db = RootDatabase::default();
    let role = analysis::check_path_role_with_request(&request, &entry).unwrap();
    let loaded = SourceLookup {
        request: &request,
        sources: &sources,
        access: &access,
        failure: LoadFailureMode::Stop,
    }
    .load_program(&entry, &mut |name, path, source, origin| {
        db.with_database(|db| analysis::analyze(&request, db, &role, name, path, source, origin))
    })
    .map(drop);
    (loaded, access.visited.get(), request.usage().work)
}

#[test]
fn a_program_over_import_edges_stops_while_loading() {
    use std::fmt::Write as _;

    let imports = (0..2_000).fold(String::new(), |mut text, index| {
        writeln!(text, "import m{index}").unwrap();
        text
    });
    let source = format!("{imports}fn main() {{}}\n");
    let (loaded, visits, work) = load_entry(&source, CompilerLimits::V1.import_edges, 63);
    loaded.unwrap();
    assert_eq!(visits, 2_001 * 64);
    let (refused, refused_visits, refused_work) = load_entry(&source, 1, 63);
    let error = refused.unwrap_err();
    assert!(matches!(
        error,
        CompilerError::BudgetExceeded {
            field: crate::compiler_control::LimitField::ImportEdges,
            ..
        }
    ));
    assert_eq!(error.code(), "compiler-program-limit");
    assert_eq!(refused_visits, 64);
    assert!(refused_work * 4 < work, "{refused_work} of {work}");
}

#[test]
fn a_missing_import_is_looked_up_once_per_load() {
    let (loaded, listings, _) = load_entry(
        "import ghost\nimport ghost\nfn main() {}\n",
        CompilerLimits::V1.import_edges,
        0,
    );
    loaded.unwrap();
    assert_eq!(listings, 2);
}

#[test]
fn path_sort_ties_use_the_native_spelling() {
    let upper = PathBuf::from("src/A.wzi");
    let lower = PathBuf::from("src/a.wzi");
    let (forward, forward_usage) = sorted_paths(vec![upper.clone(), lower.clone()]);
    let (reverse, reverse_usage) = sorted_paths(vec![lower.clone(), upper.clone()]);
    assert_eq!(forward, [upper, lower]);
    assert_eq!(reverse, forward);
    assert_eq!(reverse_usage, forward_usage);
}

#[cfg(unix)]
#[test]
fn lossy_path_sort_ties_have_one_raw_order_and_bill() {
    use std::os::unix::ffi::OsStringExt;

    let shorter = PathBuf::from(std::ffi::OsString::from_vec(b"src/x\xff.wzi".to_vec()));
    let longer = PathBuf::from(std::ffi::OsString::from_vec(b"src/x\xe2\x82.wzi".to_vec()));
    assert_eq!(shorter.to_string_lossy(), longer.to_string_lossy());

    let (forward, forward_usage) = sorted_paths(vec![shorter.clone(), longer.clone()]);
    let (reverse, reverse_usage) = sorted_paths(vec![longer, shorter]);
    assert_eq!(reverse, forward);
    assert_eq!(reverse_usage, forward_usage);
}

#[test]
fn partial_directory_enumeration_prepays_path_collection_retirement() {
    let root = PathBuf::from("partial-directory-enumeration");
    let entry = root.join("src/main.wzi");
    let access = PartialFailureAccess {
        entry: entry.clone(),
        entered: std::cell::Cell::new(0),
        visited: std::cell::Cell::new(0),
        entry_work: std::cell::Cell::new(0),
    };
    let measured = CompilerRequest::new(CompilerProfile::default());
    let result = SourceLookup {
        request: &measured,
        sources: &[],
        access: &access,
        failure: LoadFailureMode::Recover,
    }
    .load_project(&root, &mut |_, _, _, _| {
        panic!("enumeration failure reached analysis")
    });
    let Err(CompilerError::Load(error)) = result else {
        panic!("directory I/O failure did not remain recoverable")
    };
    assert_eq!(error.code, "cannot-read");
    assert_eq!(access.entered.get(), 1);
    assert_eq!(access.visited.get(), 1);
    assert_eq!(measured.poll(), Ok(()));

    let boundary = access.entry_work.get();
    assert!(boundary > 0);
    let exact = request(boundary, CompilerLimits::V1.storage);
    let exact_access = PartialFailureAccess {
        entry: entry.clone(),
        entered: std::cell::Cell::new(0),
        visited: std::cell::Cell::new(0),
        entry_work: std::cell::Cell::new(0),
    };
    let Err(error) = SourceLookup {
        request: &exact,
        sources: &[],
        access: &exact_access,
        failure: LoadFailureMode::Recover,
    }
    .load_project(&root, &mut |_, _, _, _| {
        panic!("work refusal reached analysis")
    }) else {
        panic!("exact boundary unexpectedly loaded a project")
    };
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(exact_access.entered.get(), 1);
    assert_eq!(exact_access.visited.get(), 0);
    assert_eq!(exact.usage().work, boundary);

    let one_under = request(boundary - 1, CompilerLimits::V1.storage);
    let limited_access = PartialFailureAccess {
        entry,
        entered: std::cell::Cell::new(0),
        visited: std::cell::Cell::new(0),
        entry_work: std::cell::Cell::new(0),
    };
    let Err(error) = SourceLookup {
        request: &one_under,
        sources: &[],
        access: &limited_access,
        failure: LoadFailureMode::Recover,
    }
    .load_project(&root, &mut |_, _, _, _| {
        panic!("work refusal reached analysis")
    }) else {
        panic!("one-under boundary unexpectedly loaded a project")
    };
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(limited_access.entered.get(), 0);
    assert_eq!(limited_access.visited.get(), 0);
    assert_eq!(one_under.usage().work, boundary - 1);
}

#[cfg(unix)]
#[test]
fn a_non_unicode_stem_is_an_invalid_module_path() {
    use std::os::unix::ffi::OsStrExt;

    let request = CompilerRequest::new(CompilerProfile::default());
    let path = Path::new(std::ffi::OsStr::from_bytes(b"src/bad\xff.wzi"));
    let error = module_name_with_request(&request, path, LoadFailureMode::Recover)
        .expect_err("no module identity");
    let CompilerError::Load(load) = error else {
        panic!("a non-Unicode stem is a load error: {error:?}")
    };
    assert_eq!(load.code, "invalid-module-path");
    assert_eq!(
        module_name_with_request(
            &request,
            Path::new("src/good.wzi"),
            LoadFailureMode::Recover
        )
        .expect("a stem"),
        "good"
    );
}

#[cfg(unix)]
#[test]
fn an_imported_fifo_is_refused_without_waiting_for_a_writer() {
    use std::os::unix::ffi::OsStrExt;

    let root = std::env::temp_dir().join(format!("wizzy-imported-fifo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let entry = root.join("main.wzi");
    std::fs::write(
        &entry,
        include_str!(
            "../../../tests/fixtures/embedded/programs/imports/an_imported_fifo_is_refused_without_waiting_for_a_writer-01.wzi"
        ),
    )
    .unwrap();
    let name = std::ffi::CString::new(root.join("pipe.wzi").as_os_str().as_bytes()).unwrap();
    // SAFETY: `name` is retained and NUL terminated for the call.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);

    let (done, finished) = std::sync::mpsc::channel();
    let loading = entry.clone();
    std::thread::spawn(move || {
        done.send(load_program(&loading).err()).unwrap();
    });
    let error = finished
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("opening an imported FIFO waited for a writer");
    let Some(CompilerError::Load(load)) = &error else {
        panic!("an imported FIFO is a load error: {error:?}")
    };
    assert_eq!(load.code, "not-regular-file");
    std::fs::remove_dir_all(root).unwrap();
}
