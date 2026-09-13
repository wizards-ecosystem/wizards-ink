use std::path::Path;

use crate::RootDatabase;
use crate::compiler_control::materialize::{Budget, copy_text};
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use crate::db::{AnalysisPurpose, AnalysisRole, Db, ModuleFile, SourceFile};

use super::{
    ModuleData, PRELUDE, check_modules_inner, file_key_arc_with_request, path_text_with_request,
};

pub(crate) fn check_role_with_request(
    request: &CompilerRequest,
    path: &str,
) -> Result<AnalysisRole, CompilerError> {
    Ok(AnalysisRole {
        root: file_key_arc_with_request(request, path)?,
        purpose: AnalysisPurpose::Check,
    })
}

pub(crate) fn check_path_role_with_request(
    request: &CompilerRequest,
    path: &Path,
) -> Result<AnalysisRole, CompilerError> {
    let path = path_text_with_request(request, path)?;
    check_role_with_request(request, &path)
}

pub fn analyze_source(name: &str, path: &str, source: String) -> Result<ModuleData, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let value =
        analyze_source_with_request(&request, &RootDatabase::default(), name, path, source)?;
    request.try_publish()?;
    Ok(value)
}

pub fn analyze_source_with_request(
    request: &CompilerRequest,
    db: &RootDatabase,
    name: &str,
    path: &str,
    source: String,
) -> Result<ModuleData, CompilerError> {
    request.poll()?;
    let role = check_role_with_request(request, path)?;
    db.with_database(|db| analyze(request, db, &role, name, path, source, false))
}

pub(crate) fn reanalyze_source(
    request: &CompilerRequest,
    db: &RootDatabase,
    role: &AnalysisRole,
    module: &ModuleData,
    name: &str,
    path: &str,
    source: String,
) -> Result<ModuleData, CompilerError> {
    db.with_database(|db| {
        if module.is_prelude() {
            prelude(request, db, role)
        } else {
            analyze(request, db, role, name, path, source, false)
        }
    })
}

pub(crate) fn input(
    request: &CompilerRequest,
    db: &dyn Db,
    name: &str,
    path: &str,
    source: String,
    is_prelude: bool,
) -> Result<ModuleFile, CompilerError> {
    crate::db::operation::require_detached(request)?;
    if is_prelude {
        return prelude_input(request, db);
    }
    request.admit_module(path, &source, name, false)?;
    let control = request.control();
    let (path, name) = copy_input_names(control, path, name)?;
    control.poll()?;
    let file = SourceFile::new(request, db, path, source)?;
    let module = ModuleFile::new(request, db, file, name)?;
    control.poll()?;
    Ok(module)
}

fn copy_input_names(
    meter: &(impl Budget + ?Sized),
    path: &str,
    name: &str,
) -> Result<(String, String), CompilerError> {
    meter.work(2)?;
    let path = copy_text(meter, path)?;
    let name = copy_text(meter, name)?;
    Ok((path, name))
}

pub(super) fn analyze(
    request: &CompilerRequest,
    db: &dyn Db,
    role: &AnalysisRole,
    name: &str,
    path: &str,
    source: String,
    is_prelude: bool,
) -> Result<ModuleData, CompilerError> {
    let input = input(request, db, name, path, source, is_prelude)?;
    analyze_input(request, db, role, input)
}

fn analyze_input(
    request: &CompilerRequest,
    db: &dyn Db,
    role: &AnalysisRole,
    input: ModuleFile,
) -> Result<ModuleData, CompilerError> {
    let value = request.analyze_in(db, input, role)?;
    value.copy_with_meter(request.control())
}

pub(crate) fn prelude(
    request: &CompilerRequest,
    db: &dyn Db,
    role: &AnalysisRole,
) -> Result<ModuleData, CompilerError> {
    let input = prelude_input(request, db)?;
    analyze_input(request, db, role, input)
}

pub(crate) fn prelude_input(
    request: &CompilerRequest,
    db: &dyn Db,
) -> Result<ModuleFile, CompilerError> {
    db.implicit_prelude().get(request, db)
}

pub fn with_prelude(modules: Vec<ModuleData>) -> Result<Vec<ModuleData>, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let value = with_prelude_with_request(&request, &RootDatabase::default(), modules)?;
    request.try_publish()?;
    Ok(value)
}

pub fn with_prelude_with_request(
    request: &CompilerRequest,
    db: &RootDatabase,
    mut modules: Vec<ModuleData>,
) -> Result<Vec<ModuleData>, CompilerError> {
    request.poll()?;
    let role = check_role_with_request(
        request,
        modules.first().map_or(PRELUDE, |module| &module.path),
    )?;
    db.with_database(|db| {
        super::append_prelude_with_analyzer(
            request,
            &mut modules,
            &mut |name, path, source, prelude| {
                analyze(request, db, &role, name, path, source, prelude)
            },
        )
    })?;
    Ok(modules)
}

pub fn check_modules(
    modules: &[ModuleData],
    entry: usize,
) -> Result<crate::check::Checked, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let value = check_modules_with_request(&request, &RootDatabase::default(), modules, entry)?;
    request.try_publish()?;
    Ok(value)
}

pub fn check_modules_with_request(
    request: &CompilerRequest,
    db: &RootDatabase,
    modules: &[ModuleData],
    entry: usize,
) -> Result<crate::check::Checked, CompilerError> {
    request.poll()?;
    let role = check_role_with_request(
        request,
        modules.get(entry).map_or(PRELUDE, |module| &module.path),
    )?;
    check_modules_in(request, db, &role, modules, entry)
}

fn has_prelude_with_request(
    request: &CompilerRequest,
    modules: &[ModuleData],
) -> Result<bool, CompilerError> {
    for module in modules {
        request.control().charge_work(1)?;
        if module.is_prelude() {
            return Ok(true);
        }
    }
    request.poll()?;
    Ok(false)
}

pub(crate) fn check_modules_in(
    request: &CompilerRequest,
    db: &RootDatabase,
    role: &AnalysisRole,
    modules: &[ModuleData],
    entry: usize,
) -> Result<crate::check::Checked, CompilerError> {
    db.with_database(|db| check_modules_in_database(request, db, role, modules, entry))
}

fn check_modules_in_database(
    request: &CompilerRequest,
    db: &dyn Db,
    role: &AnalysisRole,
    modules: &[ModuleData],
    entry: usize,
) -> Result<crate::check::Checked, CompilerError> {
    for module in modules {
        module.validate_analysis(request.control())?;
    }
    for module in modules {
        request.control().charge_work(1)?;
        request.admit_source(&module.path, &module.source)?;
        let input = input(
            request,
            db,
            &module.name,
            &module.path,
            request.control().copy_text(&module.source)?,
            module.is_prelude(),
        )?;
        request.analyze_in(db, input, role)?;
    }
    let fallback = if has_prelude_with_request(request, modules)? {
        None
    } else {
        Some(prelude(request, db, role)?)
    };
    request.admit_modules(modules, entry, fallback.as_ref())?;
    request.control().poll()?;
    let checked = check_modules_inner(request.control(), modules, entry, fallback.as_ref())
        .map_err(|error| request.control().stop_error(error))?;
    checked
        .prepare_publish(request.control(), request.control().poll())
        .map(|ready| ready.publish())
}

#[cfg(test)]
mod request_tests {
    use super::*;
    use crate::compiler_control::{CompilerError, CompilerLimits, CompilerUsage};

    #[test]
    fn input_names_precharge_both_string_owners() {
        let measured = CompilerRequest::new(CompilerProfile::default());
        let names = copy_input_names(measured.control(), "main.wzi", "main").unwrap();
        assert_eq!(names, ("main.wzi".to_string(), "main".to_string()));
        let usage = measured.usage();
        measured.try_publish().unwrap();
        drop(names);

        let exact = CompilerRequest::new(
            CompilerLimits {
                work: usage.work,
                storage: usage.storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let names = copy_input_names(exact.control(), "main.wzi", "main").unwrap();
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();
        drop(names);

        let one_under = CompilerRequest::new(
            CompilerLimits {
                work: 1,
                storage: usage.storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let error = copy_input_names(one_under.control(), "main.wzi", "main").unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.usage(), CompilerUsage::default());
        assert_eq!(one_under.try_publish(), Err(error));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            copy_input_names(cancelled.control(), "main.wzi", "main"),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(cancelled.usage(), CompilerUsage::default());
    }

    #[test]
    fn path_roles_have_exact_request_boundaries_and_sticky_refusal() {
        let path = Path::new("./Main.wzi");
        let baseline = CompilerRequest::new(CompilerProfile::default());
        let expected = check_path_role_with_request(&baseline, path).unwrap();
        assert_eq!(expected.root.as_ref(), super::super::file_key("./Main.wzi"));
        assert_eq!(expected.purpose, AnalysisPurpose::Check);
        let usage = baseline.usage();
        assert!(usage.work > 0);
        assert!(usage.storage > 0);

        let exact = CompilerRequest::new(
            CompilerLimits {
                work: usage.work,
                storage: usage.storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        assert_eq!(
            check_path_role_with_request(&exact, path).unwrap(),
            expected
        );
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        for limits in [
            CompilerLimits {
                work: usage.work - 1,
                ..CompilerLimits::V1
            },
            CompilerLimits {
                storage: usage.storage - 1,
                ..CompilerLimits::V1
            },
        ] {
            let request = CompilerRequest::new(limits.validate().unwrap());
            let error = check_path_role_with_request(&request, path).err().unwrap();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            let stopped = request.usage();
            assert_eq!(
                check_path_role_with_request(&request, path).err(),
                Some(error.clone())
            );
            assert_eq!(request.usage(), stopped);
            assert_eq!(request.try_publish(), Err(error));
        }
    }

    #[test]
    fn prelude_search_has_an_exact_sticky_work_boundary() {
        let user = analyze_source("main", "main.wzi", String::new()).unwrap();
        let modules = with_prelude(vec![user]).unwrap();

        let exact = CompilerRequest::new(
            CompilerLimits {
                work: 2,
                storage: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        assert_eq!(has_prelude_with_request(&exact, &modules), Ok(true));
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work: 2,
                ..CompilerUsage::default()
            }
        );
        exact.try_publish().unwrap();

        let limited = CompilerRequest::new(
            CompilerLimits {
                work: 1,
                storage: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let error = has_prelude_with_request(&limited, &modules).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(limited.usage().work, 1);
        assert_eq!(
            has_prelude_with_request(&limited, &modules),
            Err(error.clone())
        );
        assert_eq!(limited.try_publish(), Err(error));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            has_prelude_with_request(&cancelled, &modules),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(cancelled.usage(), CompilerUsage::default());
    }
}
