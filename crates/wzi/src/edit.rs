use std::path::Path;

use wizhost::transaction as edit;
pub(super) use wizhost::transaction::CommitChange;

use super::Failure;

impl From<edit::Failure> for Failure {
    fn from(failure: edit::Failure) -> Self {
        Self::Message {
            code: failure.code,
            message: failure.message,
        }
    }
}

pub(super) fn publish(
    path: &Path,
    contents: &[u8],
    expected: Option<&[u8]>,
) -> Result<(), Failure> {
    edit::publish(path, contents, expected).map_err(Into::into)
}

pub(super) fn commit_changes(changes: &[CommitChange]) -> Result<(), Failure> {
    edit::commit_changes(changes).map_err(Into::into)
}
