//! Sampled helper-local frame addresses in an instrumented build, not a stack high-water bound.

pub mod document;
pub mod inputs;

use std::cell::RefCell;
use std::collections::BTreeMap;

pub const METRIC: &str = "max_observed_frame_address_displacement_bytes";
pub const LIMITATIONS: &str = "Displacements of a non-inlined helper's local marker from a same-thread baseline. Includes instrumentation and compiler layout effects; excludes unsampled transient peaks and uninstrumented dependencies. Not a stack pointer, allocated capacity, high-water mark, or upper bound. black_box and inline(never) are best-effort compiler hints.";

thread_local! {
    #[cfg_attr(all(windows, target_env = "gnu"), expect(clippy::missing_const_for_thread_local, reason = "the initializer is already const; GNU Windows TLS expansion triggers this lint"))]
    static ACTIVE: RefCell<Vec<Active>> = const { RefCell::new(Vec::new()) };
}

#[derive(Debug, serde::Serialize)]
pub struct Site {
    pub samples: u64,
    pub max_observed_frame_address_displacement_bytes: usize,
    pub min_signed_displacement_bytes: i128,
    pub max_signed_displacement_bytes: i128,
}

#[derive(Debug, serde::Serialize)]
pub struct Report {
    pub label: String,
    pub os: &'static str,
    pub arch: &'static str,
    pub debug_assertions: bool,
    pub max_observed_frame_address_displacement_bytes: usize,
    pub sites: BTreeMap<&'static str, Site>,
}

pub fn require_default_stack_environment()
-> Result<(), Box<dyn std::error::Error + Send + Sync + 'static>> {
    if std::env::var_os("RUST_MIN_STACK").is_some() {
        return Err("ordinary-stack measurements require RUST_MIN_STACK to be absent".into());
    }
    Ok(())
}

struct Active {
    baseline: usize,
    report: Report,
}

struct Guard(bool);

impl Drop for Guard {
    fn drop(&mut self) {
        if self.0 {
            ACTIVE.with_borrow_mut(|active| {
                active.pop();
            });
        }
    }
}

/// A named checkpoint, recorded only in the innermost measurement on this thread.
pub fn sample(site: &'static str) {
    let address = marker_address();
    ACTIVE.with_borrow_mut(|active| {
        let Some(active) = active.last_mut() else {
            return;
        };
        let displacement = address as i128 - active.baseline as i128;
        let magnitude = address.abs_diff(active.baseline);
        let value = active.report.sites.entry(site).or_insert(Site {
            samples: 0,
            max_observed_frame_address_displacement_bytes: 0,
            min_signed_displacement_bytes: displacement,
            max_signed_displacement_bytes: displacement,
        });
        value.samples += 1;
        value.max_observed_frame_address_displacement_bytes = value
            .max_observed_frame_address_displacement_bytes
            .max(magnitude);
        value.min_signed_displacement_bytes = value.min_signed_displacement_bytes.min(displacement);
        value.max_signed_displacement_bytes = value.max_signed_displacement_bytes.max(displacement);
        active.report.max_observed_frame_address_displacement_bytes = active
            .report
            .max_observed_frame_address_displacement_bytes
            .max(magnitude);
    });
}

/// A measurement of synchronous ordinary calls, without changing their thread or stack.
/// Nested measurements are isolated; unwinding restores the preceding measurement.
pub fn measure<T>(label: impl Into<String>, run: impl FnOnce() -> T) -> (T, Report) {
    let baseline = marker_address();
    ACTIVE.with_borrow_mut(|active| {
        active.push(Active {
            baseline,
            report: Report {
                label: label.into(),
                os: std::env::consts::OS,
                arch: std::env::consts::ARCH,
                debug_assertions: cfg!(debug_assertions),
                max_observed_frame_address_displacement_bytes: 0,
                sites: BTreeMap::new(),
            },
        });
    });
    let mut guard = Guard(true);
    calibrate();
    let result = run();
    let report = ACTIVE.with_borrow_mut(|active| active.pop().expect("active measurement").report);
    guard.0 = false;
    (result, report)
}

#[inline(never)]
fn marker_address() -> usize {
    let mut marker = 0_u8;
    std::ptr::from_mut(std::hint::black_box(&mut marker)).addr()
}

#[inline(never)]
fn calibrate() {
    let mut live = [0_u8; 256];
    std::hint::black_box(&mut live);
    sample("calibration.baseline");
    calibration_inner();
    std::hint::black_box(&mut live);
}

#[inline(never)]
fn calibration_inner() {
    let mut live = [0_u8; 256];
    std::hint::black_box(&mut live);
    sample("calibration.nested");
    std::hint::black_box(&mut live);
}

#[cfg(test)]
mod tests;
