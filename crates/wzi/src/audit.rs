use std::path::Path;

use wizc::authority::AuditReport;

use super::{Failure, output};

pub(super) fn write(path: &Path, report: &AuditReport) -> Result<(), Failure> {
    let mut bytes = serde_json::to_vec_pretty(report).expect("an audit report serializes");
    bytes.push(b'\n');
    output::publish_new(path, &bytes)?.report();
    Ok(())
}
