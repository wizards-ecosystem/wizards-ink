use std::path::Path;

use crate::transaction as edit;
pub(super) use crate::transaction::CommitChange;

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

pub(super) fn publish_new(
    path: &Path,
    contents: &[u8],
    permissions: Option<std::fs::Permissions>,
) -> Result<(), Failure> {
    edit::publish_new(path, contents, permissions).map_err(Into::into)
}

pub(super) fn commit_changes(changes: &[CommitChange]) -> Result<(), Failure> {
    edit::commit_changes(changes).map_err(Into::into)
}
