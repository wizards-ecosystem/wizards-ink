use std::path::Path;

use wizc::authority::audit::AuditLog;
use wizc::authority::{AuditReport, Manifest};

use super::{Failure, output};

pub(super) fn write(path: &Path, report: &AuditReport) -> Result<(), Failure> {
    let mut bytes = serde_json::to_vec_pretty(report).expect("an audit report serializes");
    bytes.push(b'\n');
    output::publish_new(path, &bytes)?.report();
    Ok(())
}

/// Writes the report of a run that asked for one; true when it could not be written.
pub(super) fn publish(
    path: Option<&Path>,
    log: Option<AuditLog>,
    manifest: Option<Manifest>,
) -> bool {
    let (Some(path), Some(log), Some(manifest)) = (path, log, manifest) else {
        return false;
    };
    match write(path, &log.report(manifest)) {
        Ok(()) => false,
        Err(failure) => {
            eprintln!("error: audit report: {}", super::FailureMessage(&failure));
            true
        }
    }
}
