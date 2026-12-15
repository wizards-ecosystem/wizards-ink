use wizexec::authority::audit::audited;
use wizexec::authority::{Allowance, AuditLog, Launch, LaunchRefusal, NativeReach};
use wizexec::execution::ExecutionProfile;
use wizexec::interp::{ExecutionError, LoadedModule, Panic};
use wizexec::runtime::{ProductionDriver, RuntimeDriver};
use wizir::code::Program;
use wizir::run_world::owner_of;

use crate::Vm;
use crate::coverage::Report;

#[derive(Debug)]
pub struct TestOutcome {
    /// Every test, in the order they were written.
    pub tests: Vec<TestRun>,
}

impl TestOutcome {
    pub fn passed(&self) -> usize {
        self.tests
            .iter()
            .filter(|test| test.failure.is_none())
            .count()
    }

    pub fn failed(&self) -> usize {
        self.tests
            .iter()
            .filter(|test| test.failure.is_some())
            .count()
    }
}

/// One test block, and what running it produced.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TestRun {
    pub name: String,
    /// What this test printed.
    pub output: String,
    /// The rendered panic, when it failed.
    pub failure: Option<String>,
    pub failure_detail: Option<Panic>,
}

#[derive(Debug)]
pub struct Tests<'program> {
    program: &'program Program,
    selected: Vec<usize>,
    total: usize,
}

impl<'program> Tests<'program> {
    pub fn select(program: &'program Program, filter: Option<&str>) -> Self {
        let mut selected = Vec::new();
        let mut total = 0;
        for (index, &id) in program.tests.iter().enumerate() {
            let body = program.body(id);
            if owner_of(program.world.module(body.module)).is_empty() {
                total += 1;
                if filter.is_none_or(|text| body.name.contains(text)) {
                    selected.push(index);
                }
            }
        }
        Self {
            program,
            selected,
            total,
        }
    }

    pub fn program(&self) -> &'program Program {
        self.program
    }

    pub fn indices(&self) -> &[usize] {
        &self.selected
    }

    pub fn total(&self) -> usize {
        self.total
    }

    pub fn admit(&self, allowance: &Allowance) -> Result<Vec<NativeReach>, LaunchRefusal> {
        Launch::admit_tests(self.program, &self.selected, allowance)
    }

    pub fn run(
        &self,
        seed: u64,
        profile: ExecutionProfile,
        allowance: &Allowance,
        audit: Option<&mut AuditLog>,
    ) -> Result<TestOutcome, ExecutionError> {
        self.run_each(seed, allowance, audit, |driver, index, launch| {
            let mut vm = Vm::start(self.program, driver, profile)?;
            Ok(vm
                .call_test_launched(index, launch)
                .err()
                .map(|failure| *failure))
        })
    }

    pub fn run_with_coverage(
        &self,
        units: &[impl LoadedModule],
        seed: u64,
        profile: ExecutionProfile,
        allowance: &Allowance,
        audit: Option<&mut AuditLog>,
    ) -> Result<(TestOutcome, Report), String> {
        let mut coverage = Report::empty(self.program, units);
        let outcome = self.run_each(seed, allowance, audit, |driver, index, launch| {
            let mut vm =
                Vm::start(self.program, driver, profile).map_err(|error| error.to_string())?;
            vm.enable_coverage()?;
            let failure = vm
                .call_test_launched(index, launch)
                .err()
                .map(|failure| *failure);
            coverage.merge(vm.take_coverage(units).expect("enabled coverage"));
            Ok::<_, String>(failure)
        })?;
        Ok((outcome, coverage))
    }

    fn run_each<E>(
        &self,
        seed: u64,
        allowance: &Allowance,
        mut audit: Option<&mut AuditLog>,
        mut run: impl FnMut(&mut dyn RuntimeDriver, usize, &Launch) -> Result<Option<Panic>, E>,
    ) -> Result<TestOutcome, E> {
        let mut tests = Vec::with_capacity(self.selected.len());
        for &index in &self.selected {
            let body = self.program.body(self.program.tests[index]);
            let launch = Launch::derive_test(self.program, index, allowance);
            if let Some(log) = audit.as_deref_mut() {
                log.block(&body.name);
                log.minted(&launch, body.module);
            }
            let mut captured = Vec::new();
            let mut stderr = Vec::new();
            let result = {
                let mut driver =
                    ProductionDriver::new(Vec::new(), seed, &mut captured, &mut stderr);
                let result = audited(&mut driver, audit.as_deref_mut(), |driver| {
                    run(driver, index, &launch)
                });
                let _ = driver.finish();
                result
            };
            let failure_detail = result?;
            let failure = failure_detail.as_ref().map(|failure| {
                wizexec::interp::report::render_with(failure, &self.program.locations)
            });
            tests.push(TestRun {
                name: body.name.clone(),
                output: String::from_utf8_lossy(&captured).into_owned(),
                failure,
                failure_detail,
            });
        }
        Ok(TestOutcome { tests })
    }
}
