use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub(crate) struct Request {
    pub id: &'static str,
    pub key: &'static str,
    pub dependencies: Vec<(&'static str, &'static str)>,
    pub body: &'static str,
    pub manifest: &'static str,
    pub slots: &'static [&'static str],
    pub uploads: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Dependency {
    Unread,
    Ready,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Cache {
    Unprobed,
    Miss,
    Hit,
    Collision,
    HardFailure,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Artifact {
    Absent,
    Prepared,
    StoredUnverified,
    Verified,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Terminal {
    Pending,
    Published,
    Rejected,
    Abandoned,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Lease {
    Live,
    RetirementEntered { marker_succeeded: bool },
    Retired { marker_succeeded: bool },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Upload {
    Open,
    Closed { marker_succeeded: bool },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Io {
    Success,
    NotFound,
    Failure,
}

#[derive(Clone, Debug)]
pub(crate) struct State {
    pub dependencies: BTreeMap<&'static str, Dependency>,
    pub cache: Cache,
    pub artifact: Artifact,
    pub terminal: Terminal,
    pub result_observed: bool,
    pub failed: bool,
}

pub(crate) struct Model {
    pub requests: Vec<Request>,
    pub states: BTreeMap<&'static str, State>,
    pub leases: BTreeMap<String, Lease>,
    pub uploads: BTreeMap<&'static str, Upload>,
    pub expected_files: BTreeMap<String, String>,
    pub observed_files: BTreeMap<String, String>,
    pub violations: Vec<String>,
    pub current: Option<&'static str>,
}

impl Model {
    pub(crate) fn new(requests: Vec<Request>, files: BTreeMap<String, String>) -> Self {
        let states = requests
            .iter()
            .map(|request| {
                (
                    request.id,
                    State {
                        dependencies: request
                            .dependencies
                            .iter()
                            .map(|(path, _)| (*path, Dependency::Unread))
                            .collect(),
                        cache: Cache::Unprobed,
                        artifact: Artifact::Absent,
                        terminal: Terminal::Pending,
                        result_observed: false,
                        failed: false,
                    },
                )
            })
            .collect();
        Self {
            requests,
            states,
            leases: BTreeMap::new(),
            uploads: BTreeMap::new(),
            expected_files: files.clone(),
            observed_files: files,
            violations: Vec::new(),
            current: None,
        }
    }

    pub(crate) fn begin(&mut self, id: &str) {
        let Some(request) = self.requests.iter().find(|request| request.id == id) else {
            self.violation("unknown-request", id);
            return;
        };
        let id = request.id;
        if self.states[id].terminal != Terminal::Pending || self.current == Some(id) {
            self.violation("repeated-request", id);
        }
        if let Some(previous) = self.current
            && self.states[previous].terminal == Terminal::Pending
        {
            self.violation("overlapping-request", format!("{previous} and {id}"));
        }
        self.current = Some(id);
    }

    pub(crate) fn enter(&mut self, owner: &str) {
        let known = self.current.is_some_and(|id| {
            self.requests.iter().any(|request| {
                request.id == id
                    && request
                        .slots
                        .iter()
                        .any(|slot| owner == format!("{id}/{slot}"))
            })
        });
        if !known {
            self.violation("unknown-lease-owner", owner);
            return;
        }
        if self.leases.contains_key(owner) {
            self.violation("repeated-lease", owner);
        } else {
            self.leases.insert(owner.to_owned(), Lease::Live);
        }
    }

    pub(crate) fn retire(&mut self, owner: &str, marker_succeeded: bool) {
        match self.leases.get_mut(owner) {
            Some(lease @ Lease::Live) => {
                *lease = Lease::RetirementEntered { marker_succeeded };
            }
            _ => self.violation("unowned-retirement", owner),
        }
    }

    pub(crate) fn close(&mut self, owner: &str, marker_succeeded: bool) {
        match self.leases.get_mut(owner) {
            Some(lease @ Lease::RetirementEntered { .. }) => {
                *lease = Lease::Retired { marker_succeeded };
            }
            _ => self.violation("unowned-close", owner),
        }
    }

    pub(crate) fn open_upload(&mut self, id: &str) {
        let Some(request) = self
            .requests
            .iter()
            .find(|request| request.id == id && self.current == Some(request.id))
        else {
            self.violation("unattributed-upload", id);
            return;
        };
        let id = request.id;
        if !request.uploads {
            self.violation("unexpected-upload", id);
        } else if self.uploads.contains_key(id) {
            self.violation("repeated-upload", id);
        } else {
            if !self.prepared(request) {
                self.violation("unprepared-upload", id);
            }
            self.uploads.insert(id, Upload::Open);
        }
    }

    pub(crate) fn close_upload(&mut self, id: &str, marker_succeeded: bool) {
        match self.uploads.get_mut(id) {
            Some(upload @ Upload::Open) => *upload = Upload::Closed { marker_succeeded },
            _ => self.violation("unowned-upload-close", id),
        }
    }

    pub(crate) fn read(&mut self, path: &str, io: Io) {
        let Some(id) = self.current else {
            self.violation("unattributed-read", path);
            return;
        };
        let request = self
            .requests
            .iter()
            .find(|request| request.id == id)
            .unwrap();
        if let Some((dependency_path, expected)) = request
            .dependencies
            .iter()
            .find(|(dependency_path, _)| *dependency_path == path)
        {
            let ready = io == Io::Success
                && self.observed_files.get(path).map(String::as_str) == Some(*expected);
            let state = self.states.get_mut(id).unwrap();
            state.dependencies.insert(
                dependency_path,
                if ready {
                    Dependency::Ready
                } else {
                    Dependency::Failed
                },
            );
            state.failed |= !ready;
            if state
                .dependencies
                .values()
                .all(|dependency| *dependency == Dependency::Ready)
            {
                state.artifact = Artifact::Prepared;
            }
            return;
        }
        if path != format!("artifacts/{}", request.key) {
            self.violation("unexpected-read", path);
            return;
        }
        let state = self.states.get_mut(id).unwrap();
        let content_matches =
            self.observed_files.get(path).map(String::as_str) == Some(request.body);
        match state.artifact {
            Artifact::StoredUnverified => {
                if io == Io::Success && content_matches {
                    state.artifact = Artifact::Verified;
                } else {
                    state.failed = true;
                }
            }
            _ if state.cache == Cache::Unprobed => {
                state.cache = match io {
                    Io::NotFound => Cache::Miss,
                    Io::Failure => Cache::HardFailure,
                    Io::Success if content_matches => Cache::Hit,
                    Io::Success => Cache::Collision,
                };
                if state.cache == Cache::Hit {
                    state.artifact = Artifact::Verified;
                }
                state.failed |= matches!(state.cache, Cache::Collision | Cache::HardFailure);
            }
            _ => self.violation("unexpected-artifact-read", path),
        }
    }

    pub(crate) fn write(&mut self, path: &str, text: &str, io: Io) {
        let Some(id) = self.current else {
            self.violation("unattributed-write", path);
            return;
        };
        let request = self
            .requests
            .iter()
            .find(|request| request.id == id)
            .unwrap();
        let state = &self.states[id];
        let ready = self.prepared(request)
            && (!request.uploads || self.uploads.get(id) == Some(&Upload::Open));
        let (authorized, expected, artifact_write, release_write) =
            if path == format!("artifacts/{}", request.key) {
                (
                    !state.failed
                        && ready
                        && state.cache == Cache::Miss
                        && state.artifact == Artifact::Prepared,
                    request.body,
                    true,
                    false,
                )
            } else if path == format!("releases/{id}") {
                (
                    !state.failed
                        && ready
                        && state.artifact == Artifact::Verified
                        && state.terminal == Terminal::Pending,
                    request.manifest,
                    false,
                    true,
                )
            } else {
                self.violation("unexpected-write", path);
                if io == Io::Success {
                    self.observed_files.insert(path.to_owned(), text.to_owned());
                }
                return;
            };
        if !authorized {
            self.violation(
                if release_write {
                    "forbidden-release-attempt"
                } else {
                    "forbidden-artifact-attempt"
                },
                path,
            );
        }
        if text != expected {
            self.violation("wrong-content", path);
        }
        if io == Io::Success {
            self.observed_files.insert(path.to_owned(), text.to_owned());
            if authorized && text == expected {
                self.expected_files
                    .insert(path.to_owned(), expected.to_owned());
            }
        }
        let state = self.states.get_mut(id).unwrap();
        if io != Io::Success {
            state.failed = true;
        } else if authorized && text == expected {
            if artifact_write {
                state.artifact = Artifact::StoredUnverified;
            }
            if release_write {
                state.terminal = Terminal::Published;
            }
        }
    }

    pub(crate) fn result(&mut self, id: &str, published: bool) {
        if self.current != Some(id) {
            self.violation("inactive-result", id);
            return;
        }
        if self.uploads.get(id) == Some(&Upload::Open) {
            self.violation("result-before-upload-close", id);
        }
        let Some(state) = self.states.get_mut(id) else {
            self.violation("unknown-result", id);
            return;
        };
        if state.result_observed {
            self.violation("repeated-result", id);
            return;
        }
        state.result_observed = true;
        let actually_published = state.terminal == Terminal::Published;
        let unjustified_rejection = !published && !actually_published && !state.failed;
        if !published && !actually_published {
            state.terminal = Terminal::Rejected;
        }
        if published != actually_published {
            self.violation("wrong-result", id);
        }
        if unjustified_rejection {
            self.violation("unjustified-rejection", id);
        }
    }

    pub(crate) fn host_failure(&mut self) {
        if let Some(id) = self.current {
            self.states.get_mut(id).unwrap().failed = true;
        }
    }

    pub(crate) fn finish(&mut self, files: &BTreeMap<String, String>, abnormal: bool) {
        let mut unfinished = Vec::new();
        for (id, state) in &mut self.states {
            if abnormal && state.terminal == Terminal::Pending {
                state.terminal = Terminal::Abandoned;
            }
            if !abnormal && !state.result_observed {
                unfinished.push(*id);
            }
        }
        for id in unfinished {
            self.violation("missing-request-result", id);
        }
        let unclosed: Vec<_> = self
            .uploads
            .iter()
            .filter(|(_, upload)| **upload == Upload::Open)
            .map(|(id, _)| *id)
            .collect();
        for id in unclosed {
            self.violation("unclosed-upload", id);
        }
        if files != &self.observed_files {
            self.violation(
                "unrecorded-world-change",
                "final world differs from typed write history",
            );
        }
        if files != &self.expected_files {
            self.violation(
                "unauthorized-final-world",
                "final world differs from independently authorized transitions",
            );
        }
    }

    fn violation(&mut self, code: &str, detail: impl std::fmt::Display) {
        self.violations.push(format!("{code}: {detail}"));
    }

    fn prepared(&self, request: &Request) -> bool {
        self.states[request.id]
            .dependencies
            .values()
            .all(|dependency| *dependency == Dependency::Ready)
            && request.slots.iter().all(|slot| {
                matches!(
                    self.leases.get(&format!("{}/{slot}", request.id)),
                    Some(Lease::Retired { .. })
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(id: &'static str) -> Request {
        Request {
            id,
            key: "k1",
            dependencies: vec![("deps/input", "input")],
            body: "body",
            manifest: "manifest",
            slots: &[],
            uploads: false,
        }
    }

    fn model(requests: Vec<Request>) -> Model {
        Model::new(
            requests,
            BTreeMap::from([("deps/input".into(), "input".into())]),
        )
    }

    fn prepared(model: &mut Model, id: &str) {
        model.begin(id);
        model.read("deps/input", Io::Success);
        model.read("artifacts/k1", Io::NotFound);
    }

    #[test]
    fn complete_storage_and_verification_are_separate_from_visibility() {
        let mut m = model(vec![request("alpha")]);
        assert_eq!(
            m.states["alpha"].dependencies["deps/input"],
            Dependency::Unread
        );
        prepared(&mut m, "alpha");
        assert_eq!(m.states["alpha"].artifact, Artifact::Prepared);
        m.write("artifacts/k1", "body", Io::Success);
        assert_eq!(m.states["alpha"].artifact, Artifact::StoredUnverified);
        assert!(!m.expected_files.contains_key("releases/alpha"));
        m.read("artifacts/k1", Io::Success);
        assert_eq!(m.states["alpha"].artifact, Artifact::Verified);
        m.write("releases/alpha", "manifest", Io::Success);
        m.result("alpha", true);
        assert_eq!(m.states["alpha"].terminal, Terminal::Published);
        assert!(m.violations.is_empty());
    }

    #[test]
    fn hard_reads_and_verification_failure_do_not_authorize_publication() {
        for fail_dependency in [false, true] {
            let mut m = model(vec![request("alpha")]);
            if fail_dependency {
                m.begin("alpha");
                m.read("deps/input", Io::NotFound);
                assert_eq!(
                    m.states["alpha"].dependencies["deps/input"],
                    Dependency::Failed
                );
            } else {
                prepared(&mut m, "alpha");
                m.write("artifacts/k1", "body", Io::Success);
                m.read("artifacts/k1", Io::Failure);
                assert_eq!(m.states["alpha"].artifact, Artifact::StoredUnverified);
                assert_eq!(m.expected_files["artifacts/k1"], "body");
            }
            m.write("releases/alpha", "manifest", Io::Failure);
            assert_eq!(m.violations, ["forbidden-release-attempt: releases/alpha"]);
            assert!(!m.expected_files.contains_key("releases/alpha"));
        }
    }

    #[test]
    fn only_not_found_is_a_cache_miss_and_full_content_is_required() {
        for (content, io, expected) in [
            (None, Io::NotFound, Cache::Miss),
            (None, Io::Failure, Cache::HardFailure),
            (Some("body"), Io::Success, Cache::Hit),
            (Some("bodx"), Io::Success, Cache::Collision),
            (Some("body longer"), Io::Success, Cache::Collision),
        ] {
            let mut m = model(vec![request("alpha")]);
            if let Some(content) = content {
                m.expected_files
                    .insert("artifacts/k1".into(), content.into());
                m.observed_files
                    .insert("artifacts/k1".into(), content.into());
            }
            m.begin("alpha");
            m.read("deps/input", Io::Success);
            m.read("artifacts/k1", io);
            assert_eq!(m.states["alpha"].cache, expected);
            if expected != Cache::Miss {
                m.write("artifacts/k1", "body", Io::Success);
                assert!(
                    m.violations
                        .iter()
                        .any(|violation| violation.starts_with("forbidden-artifact-attempt"))
                );
            }
        }
    }

    #[test]
    fn failure_is_per_request_and_later_cleanup_cannot_undo_publication() {
        let mut m = model(vec![request("alpha"), request("beta")]);
        m.begin("alpha");
        m.read("deps/input", Io::Failure);
        m.result("alpha", false);
        prepared(&mut m, "beta");
        m.write("artifacts/k1", "body", Io::Success);
        m.read("artifacts/k1", Io::Success);
        m.write("releases/beta", "manifest", Io::Success);
        m.finish(&m.observed_files.clone(), true);
        assert_eq!(m.states["alpha"].terminal, Terminal::Rejected);
        assert_eq!(m.states["beta"].terminal, Terminal::Published);
        assert!(m.violations.is_empty());
    }

    #[test]
    fn same_content_and_failed_forbidden_attempts_are_not_hidden_by_net_state() {
        for io in [Io::Success, Io::Failure] {
            let mut m = model(vec![request("alpha")]);
            m.expected_files
                .insert("releases/alpha".into(), "manifest".into());
            m.observed_files
                .insert("releases/alpha".into(), "manifest".into());
            m.begin("alpha");
            m.read("deps/input", Io::Failure);
            m.write("releases/alpha", "manifest", io);
            m.result("alpha", false);
            let unchanged = m.expected_files.clone();
            m.finish(&unchanged, false);
            assert_eq!(m.violations, ["forbidden-release-attempt: releases/alpha"]);
        }
    }

    #[test]
    fn cleanup_entry_marker_and_finished_retirement_are_distinct() {
        let mut m = model(vec![request("alpha")]);
        m.requests[0].slots = &["stage"];
        m.begin("alpha");
        m.enter("alpha/stage");
        assert_eq!(m.leases["alpha/stage"], Lease::Live);
        m.retire("alpha/stage", true);
        assert_eq!(
            m.leases["alpha/stage"],
            Lease::RetirementEntered {
                marker_succeeded: true
            }
        );
        m.close("alpha/stage", true);
        assert_eq!(
            m.leases["alpha/stage"],
            Lease::Retired {
                marker_succeeded: true
            }
        );
        m.close("alpha/stage", false);
        assert_eq!(m.violations, ["unowned-close: alpha/stage"]);
        m.finish(&m.observed_files.clone(), true);
        assert_eq!(m.states["alpha"].terminal, Terminal::Abandoned);
    }

    #[test]
    fn finite_active_owners_and_completed_obligations_gate_publication() {
        let mut m = model(vec![
            Request {
                slots: &["left"],
                ..request("alpha")
            },
            request("beta"),
        ]);
        prepared(&mut m, "alpha");
        m.enter("unknown/left");
        m.enter("alpha/right");
        m.enter("beta/left");
        assert!(m.leases.is_empty());
        assert_eq!(m.violations.len(), 3);
        m.violations.clear();
        m.enter("alpha/left");
        m.enter("alpha/left");
        assert_eq!(m.leases["alpha/left"], Lease::Live);
        assert_eq!(m.violations, ["repeated-lease: alpha/left"]);
        m.violations.clear();
        m.write("artifacts/k1", "body", Io::Success);
        assert_eq!(m.violations, ["forbidden-artifact-attempt: artifacts/k1"]);
        m.violations.clear();
        m.retire("alpha/left", true);
        m.close("alpha/left", true);
        m.write("artifacts/k1", "body", Io::Success);
        m.read("artifacts/k1", Io::Success);
        m.write("releases/alpha", "manifest", Io::Success);
        m.result("alpha", true);
        assert!(m.violations.is_empty());
    }

    #[test]
    fn an_open_upload_gates_writes_and_closes_exactly_once() {
        let mut m = model(vec![Request {
            uploads: true,
            ..request("alpha")
        }]);
        prepared(&mut m, "alpha");
        m.write("artifacts/k1", "body", Io::Success);
        assert_eq!(m.violations, ["forbidden-artifact-attempt: artifacts/k1"]);
        m.violations.clear();
        m.open_upload("alpha");
        m.open_upload("alpha");
        assert_eq!(m.violations, ["repeated-upload: alpha"]);
        m.violations.clear();
        m.write("artifacts/k1", "body", Io::Success);
        m.read("artifacts/k1", Io::Success);
        m.write("releases/alpha", "manifest", Io::Success);
        m.result("alpha", true);
        assert_eq!(m.violations, ["result-before-upload-close: alpha"]);
        m.violations.clear();
        m.finish(&m.observed_files.clone(), true);
        assert_eq!(m.violations, ["unclosed-upload: alpha"]);
        m.violations.clear();
        m.close_upload("alpha", true);
        m.close_upload("alpha", true);
        assert_eq!(m.violations, ["unowned-upload-close: alpha"]);
        let mut m = model(vec![request("alpha")]);
        m.begin("alpha");
        m.open_upload("alpha");
        m.open_upload("beta");
        assert_eq!(
            m.violations,
            ["unexpected-upload: alpha", "unattributed-upload: beta"]
        );
    }

    #[test]
    fn preserving_all_files_does_not_justify_always_rejecting() {
        let mut m = model(vec![request("alpha")]);
        m.begin("alpha");
        m.result("alpha", false);
        assert_eq!(m.violations, ["unjustified-rejection: alpha"]);
        let mut m = model(vec![request("alpha")]);
        m.finish(&m.observed_files.clone(), false);
        assert_eq!(m.violations, ["missing-request-result: alpha"]);
    }

    #[test]
    fn failed_close_observation_cannot_authorize_publication_after_delivery() {
        let mut m = model(vec![Request {
            slots: &["left"],
            ..request("alpha")
        }]);
        prepared(&mut m, "alpha");
        m.enter("alpha/left");
        m.retire("alpha/left", true);
        m.close("alpha/left", false);
        m.host_failure();
        assert_eq!(
            m.leases["alpha/left"],
            Lease::Retired {
                marker_succeeded: false
            }
        );
        m.write("artifacts/k1", "body", Io::Success);
        m.write("releases/alpha", "manifest", Io::Failure);
        assert_eq!(
            m.violations,
            [
                "forbidden-artifact-attempt: artifacts/k1",
                "forbidden-release-attempt: releases/alpha"
            ]
        );
    }

    #[test]
    fn committed_publication_and_result_observation_are_separate() {
        for abnormal in [false, true] {
            let mut m = model(vec![request("alpha")]);
            prepared(&mut m, "alpha");
            m.write("artifacts/k1", "body", Io::Success);
            m.read("artifacts/k1", Io::Success);
            m.write("releases/alpha", "manifest", Io::Success);
            m.host_failure();
            m.finish(&m.observed_files.clone(), abnormal);
            assert_eq!(m.states["alpha"].terminal, Terminal::Published);
            assert!(!m.states["alpha"].result_observed);
            if abnormal {
                assert!(m.violations.is_empty());
            } else {
                assert_eq!(m.violations, ["missing-request-result: alpha"]);
            }
            m.violations.clear();
            m.result("alpha", true);
            m.result("alpha", true);
            assert_eq!(m.violations, ["repeated-result: alpha"]);
        }
        let mut m = model(vec![request("alpha")]);
        m.begin("alpha");
        m.read("deps/input", Io::Failure);
        m.result("alpha", false);
        m.result("alpha", false);
        assert_eq!(m.violations, ["repeated-result: alpha"]);
    }
}
