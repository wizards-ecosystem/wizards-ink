use std::collections::BTreeMap;

use wizc::runtime::{HostOccurrence, HostRequest};
use wizc::vm::fault_matrix::{CaseFacts, SimulationWorld};

use super::model::{Io, Model, Request};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Scenario {
    Cold,
    Warm,
    Changed,
    Collision,
    Missing,
    Mixed,
    Panic,
    Cancellation,
    BoundedDepth,
    BoundedCleanup,
    PanicAfterPublication,
    UploadCancellation,
    UploadInFlight,
    Wrong,
}

impl Scenario {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Cold => "backend cold",
            Self::Warm => "backend warm",
            Self::Changed => "backend changed",
            Self::Collision => "backend collision",
            Self::Missing => "backend missing",
            Self::Mixed => "backend mixed",
            Self::Panic => "backend panic",
            Self::Cancellation => "backend cancellation",
            Self::BoundedDepth => "backend bounded depth",
            Self::BoundedCleanup => "backend bounded cleanup",
            Self::PanicAfterPublication => "backend panic after publication",
            Self::UploadCancellation => "backend upload cancellation",
            Self::UploadInFlight => "backend upload in flight",
            Self::Wrong => "backend wrong publication",
        }
    }

    pub(super) fn requests(self) -> Vec<Request> {
        let alpha = Request {
            id: "alpha",
            key: "alpha-v1",
            dependencies: vec![("deps/base", "base=2"), ("deps/util", "util=3")],
            body: "artifact alpha-v1\nbase=2\nutil=3\n",
            manifest: "release alpha\nalpha-v1\n",
            slots: &["left", "right"],
            uploads: true,
        };
        let beta = Request {
            id: "beta",
            key: "beta-v1",
            dependencies: vec![("deps/shared", "shared=5"), ("deps/other", "other=7")],
            body: "artifact beta-v1 framed\n8:shared=5\n7:other=7\n",
            manifest: "release beta\nbeta-v1\n",
            slots: &["left", "right"],
            uploads: true,
        };
        match self {
            Self::Cold | Self::Warm => vec![alpha, beta],
            Self::Changed => vec![Request {
                key: "alpha-v2",
                dependencies: vec![("deps/base", "base=2"), ("deps/util", "util=4")],
                body: "artifact alpha-v2\nbase=2\nutil=4\n",
                manifest: "release alpha\nalpha-v2\n",
                ..alpha
            }],
            Self::Mixed => vec![
                Request {
                    dependencies: vec![("deps/shared", "shared=5"), ("deps/util", "util=3")],
                    body: "artifact alpha-v1\nshared=5\nutil=3\n",
                    ..alpha.clone()
                },
                beta,
                Request {
                    id: "gamma",
                    key: "gamma-v1",
                    body: "artifact gamma-v1 framed\n6:base=2\n6:util=3\n",
                    manifest: "release gamma\ngamma-v1\n",
                    ..alpha
                },
            ],
            Self::Panic => vec![Request {
                id: "panic",
                slots: &["left"],
                ..alpha
            }],
            Self::Cancellation => vec![Request {
                id: "cancelled",
                slots: &["left"],
                ..alpha
            }],
            Self::BoundedDepth => vec![Request {
                id: "bounded",
                slots: &["left"],
                ..alpha
            }],
            Self::BoundedCleanup => vec![Request {
                id: "cleanup",
                slots: &["left"],
                ..alpha
            }],
            Self::UploadCancellation => vec![Request {
                id: "held",
                key: "held-v1",
                dependencies: vec![],
                slots: &[],
                ..alpha
            }],
            Self::UploadInFlight => vec![Request {
                id: "queued",
                key: "queued-v1",
                dependencies: vec![],
                slots: &[],
                ..alpha
            }],
            Self::Wrong => vec![Request {
                slots: &[],
                uploads: false,
                ..alpha
            }],
            _ => vec![alpha],
        }
    }

    pub(crate) fn world(self) -> SimulationWorld {
        let mut files = BTreeMap::from([
            ("deps/base".to_owned(), "base=2".to_owned()),
            ("deps/util".to_owned(), "util=3".to_owned()),
            ("deps/shared".to_owned(), "shared=5".to_owned()),
            ("deps/other".to_owned(), "other=7".to_owned()),
        ]);
        match self {
            Self::Warm | Self::Wrong => {
                for request in self.requests() {
                    files.insert(
                        format!("artifacts/{}", request.key),
                        request.body.to_owned(),
                    );
                    files.insert(
                        format!("releases/{}", request.id),
                        request.manifest.to_owned(),
                    );
                }
            }
            Self::Changed => {
                files.insert("deps/util".to_owned(), "util=4".to_owned());
                files.insert(
                    "artifacts/alpha-v1".to_owned(),
                    "artifact alpha-v1\nbase=2\nutil=3\n".to_owned(),
                );
                files.insert(
                    "releases/alpha".to_owned(),
                    "release alpha\nalpha-v1\n".to_owned(),
                );
            }
            Self::Collision => {
                files.insert(
                    "artifacts/alpha-v1".to_owned(),
                    "artifact alpha-v1\nbase=2\nutil=9\n".to_owned(),
                );
                files.insert(
                    "artifacts/previous".to_owned(),
                    "previous verified artifact".to_owned(),
                );
                files.insert(
                    "releases/alpha".to_owned(),
                    "release alpha\nprevious\n".to_owned(),
                );
            }
            Self::Missing => {
                files.remove("deps/base");
            }
            Self::Mixed => {
                files.remove("deps/shared");
            }
            _ => {}
        }
        SimulationWorld {
            files,
            directories: ["artifacts", "releases"]
                .map(str::to_owned)
                .into_iter()
                .collect(),
            ..Default::default()
        }
    }

    pub(super) fn assess(self) -> fn(&CaseFacts) -> Vec<String> {
        match self {
            Self::Cold => |facts| review(Self::Cold, facts).violations,
            Self::Warm => |facts| review(Self::Warm, facts).violations,
            Self::Changed => |facts| review(Self::Changed, facts).violations,
            Self::Collision => |facts| review(Self::Collision, facts).violations,
            Self::Missing => |facts| review(Self::Missing, facts).violations,
            Self::Mixed => |facts| review(Self::Mixed, facts).violations,
            Self::Panic => |facts| review(Self::Panic, facts).violations,
            Self::Cancellation => |facts| review(Self::Cancellation, facts).violations,
            Self::BoundedDepth => |facts| review(Self::BoundedDepth, facts).violations,
            Self::BoundedCleanup => |facts| review(Self::BoundedCleanup, facts).violations,
            Self::PanicAfterPublication => {
                |facts| review(Self::PanicAfterPublication, facts).violations
            }
            Self::UploadCancellation => |facts| review(Self::UploadCancellation, facts).violations,
            Self::UploadInFlight => |facts| review(Self::UploadInFlight, facts).violations,
            Self::Wrong => |facts| review(Self::Wrong, facts).violations,
        }
    }
}

pub(super) fn io(occurrence: &HostOccurrence) -> Io {
    match occurrence.error.as_deref() {
        None => Io::Success,
        Some("NotFound") => Io::NotFound,
        Some(_) => Io::Failure,
    }
}

pub(super) fn observe(model: &mut Model, occurrence: &HostOccurrence) {
    match &occurrence.request {
        HostRequest::ReadText { path } => model.read(path, io(occurrence)),
        HostRequest::WriteText { path, text } => model.write(path, text, io(occurrence)),
        HostRequest::ReadBytes { path } => model.read(path, io(occurrence)),
        HostRequest::WriteBytes { path, bytes } => match std::str::from_utf8(bytes) {
            Ok(text) => model.write(path, text, io(occurrence)),
            Err(_) => model.violations.push(format!("non-utf8-artifact: {path}")),
        },
        HostRequest::Stdout { text } => {
            let marker = text.strip_suffix('\n').unwrap_or(text);
            if let Some(id) = marker.strip_prefix("request begin ") {
                model.begin(id);
            } else if let Some(owner) = marker.strip_prefix("lease enter ") {
                model.enter(owner);
            } else if let Some(owner) = marker.strip_prefix("lease retire ") {
                model.retire(owner, occurrence.error.is_none());
            } else if let Some(owner) = marker.strip_prefix("lease close ") {
                model.close(owner, occurrence.error.is_none());
            } else if let Some(id) = marker.strip_prefix("upload open ") {
                if occurrence.error.is_none() {
                    model.open_upload(id);
                }
            } else if let Some(id) = marker.strip_prefix("upload close ") {
                model.close_upload(id, occurrence.error.is_none());
            } else if let Some(result) = marker.strip_prefix("result ") {
                if let Some(id) = result
                    .strip_suffix(" published")
                    .filter(|_| occurrence.error.is_none())
                {
                    model.result(id, true);
                } else if let Some(id) = result
                    .strip_suffix(" rejected")
                    .filter(|_| occurrence.error.is_none())
                {
                    model.result(id, false);
                } else if !result.ends_with(" published") && !result.ends_with(" rejected") {
                    model
                        .violations
                        .push(format!("unknown-result-marker: {marker}"));
                }
            } else {
                model.violations.push(format!("unknown-output: {marker}"));
            }
            if occurrence.error.is_some() {
                model.host_failure();
            }
        }
        request => model
            .violations
            .push(format!("unexpected-host-request: {request:?}")),
    }
}

pub(super) fn review(scenario: Scenario, facts: &CaseFacts) -> Model {
    review_trace(
        scenario,
        &facts.host_occurrences,
        &facts.files,
        &facts.stdout,
        &facts.stderr,
        facts.failure.is_some() || facts.refusal.is_some(),
    )
}

pub(super) fn review_trace(
    scenario: Scenario,
    occurrences: &[HostOccurrence],
    files: &BTreeMap<String, String>,
    stdout: &str,
    stderr: &str,
    abnormal: bool,
) -> Model {
    let mut model = Model::new(scenario.requests(), scenario.world().files);
    let mut expected_stdout = String::new();
    for occurrence in occurrences {
        observe(&mut model, occurrence);
        if let HostRequest::Stdout { text } = &occurrence.request
            && occurrence.error.is_none()
        {
            expected_stdout.push_str(text);
        }
    }
    if stdout != expected_stdout || !stderr.is_empty() {
        model
            .violations
            .push("unrecorded-output: streams differ from successful typed requests".to_owned());
    }
    model.finish(files, abnormal);
    model
}
