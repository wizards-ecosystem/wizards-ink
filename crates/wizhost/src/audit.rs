use std::path::Path;

use wizexec::authority::audit::{AuditLog, AuditReport};

use crate::console::{WriteFailure, eoutln};
use crate::{Failure, transaction};

pub fn write(path: &Path, report: &AuditReport<impl serde::Serialize>) -> Result<(), Failure> {
    for name in &report.summary.unacknowledged {
        eoutln!(
            "warning[opaque-native]: binding `{name}` ran with full host authority and is not acknowledged under [audit] in wzi.toml"
        )?;
    }
    let mut bytes = serde_json::to_vec_pretty(report).expect("an audit report serializes");
    bytes.push(b'\n');
    Ok(transaction::publish_new(path, &bytes, None)?)
}

/// Writes the report of a run that asked for one; true when it could not be written.
pub fn publish(
    path: Option<&Path>,
    log: Option<AuditLog>,
    manifest: Option<impl serde::Serialize>,
) -> Result<bool, WriteFailure> {
    let (Some(path), Some(log), Some(manifest)) = (path, log, manifest) else {
        return Ok(false);
    };
    match write(path, &log.report(manifest)) {
        Ok(()) => Ok(false),
        Err(Failure::Output(failure)) => Err(failure),
        Err(failure) => {
            eoutln!("error: audit report: {}", failure)?;
            Ok(true)
        }
    }
}
