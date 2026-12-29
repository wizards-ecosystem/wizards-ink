use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fmt::Write as _;

use crate::RootDatabase;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    admit_aggregate_owner, copy_prepaid_text, push_admitting_shell, retire_aggregate_owner,
    retire_text,
};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::fmt::FormatError;
use crate::package::Version;
use wizexec::sha256::sha256_hex;

use super::{NominalAuthority, ProgramView, RetireWithRequest, Session};
use declared::{Declared, body_text};

mod declared;

const SCHEME: &str = "fmt-1";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Clause {
    Effect,
    Fip,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    Additive,
    Compatible,
    ClauseBreaking(Clause),
    Breaking,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Bump {
    Patch,
    Minor,
    Major,
}

impl Verdict {
    pub fn required_bump(self) -> Bump {
        match self {
            Self::Compatible => Bump::Patch,
            Self::Additive => Bump::Minor,
            Self::ClauseBreaking(_) | Self::Breaking => Bump::Major,
        }
    }

    /// The one judgment of a declared `uses` ceiling that moved: a widening is a major version.
    pub(super) fn of_ceiling(widened: bool) -> Self {
        if widened {
            Self::ClauseBreaking(Clause::Effect)
        } else {
            Self::Compatible
        }
    }

    /// The one verdict for an item entering or leaving the public interface, whether by being added or removed or by its `pub` moving.
    fn of_visibility(was_public: bool, is_public: bool) -> Option<Self> {
        match (was_public, is_public) {
            (true, false) => Some(Self::Breaking),
            (false, true) => Some(Self::Additive),
            _ => None,
        }
    }

    #[must_use]
    pub fn join(self, other: Self) -> Self {
        if other.rank() > self.rank() {
            other
        } else {
            self
        }
    }

    fn rank(self) -> u8 {
        match self {
            Self::Compatible => 0,
            Self::Additive => 1,
            Self::ClauseBreaking(_) => 2,
            Self::Breaking => 3,
        }
    }
}

impl fmt::Display for Verdict {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Additive => "additive",
            Self::Compatible => "compatible",
            Self::ClauseBreaking(Clause::Effect) => "clause-breaking{effect}",
            Self::ClauseBreaking(Clause::Fip) => "clause-breaking{fip}",
            Self::Breaking => "breaking",
        })
    }
}

impl serde::Serialize for Verdict {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct DefHash {
    pub scheme: &'static str,
    pub sha256: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct InterfaceItem {
    pub module: String,
    pub kind: &'static str,
    pub name: String,
    pub signature: String,
    /// A function's declared `uses` ceiling; empty when it writes none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uses: Option<Vec<String>>,
    /// A function's inferred `fip` clause, displayed and never asserted ([ADR-0193]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fip: Option<bool>,
    pub def_hash: DefHash,
}

#[derive(Debug, serde::Serialize)]
pub struct PublicInterface {
    pub items: Vec<InterfaceItem>,
}

#[derive(Debug, serde::Serialize)]
pub struct DefinitionHash {
    pub module: String,
    pub kind: &'static str,
    pub name: String,
    pub def_hash: DefHash,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Moved {
    Item,
    Signature,
    Bounds,
    Default,
    Uses,
    Fip,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Added,
    Removed,
    Changed,
    Widened,
    Narrowed,
    Gained,
    Lost,
}

#[derive(Debug, serde::Serialize)]
pub struct Change {
    pub module: String,
    pub kind: &'static str,
    pub name: String,
    pub clause: Moved,
    pub direction: Direction,
    pub before: Option<String>,
    pub after: Option<String>,
    /// Absent for a displayed delta that never sets the verdict.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,
}

#[derive(Debug, serde::Serialize)]
pub struct InterfaceDiff {
    pub verdict: Verdict,
    pub changes: Vec<Change>,
}

#[derive(Debug, serde::Serialize)]
pub struct DiffCertificate {
    /// False when a changed function has a hole or unresolved call, so no bound is claimed.
    pub bounded: bool,
    pub effects: Vec<String>,
    pub signatures_changed: usize,
    pub sentence: String,
}

#[derive(Debug)]
pub enum InterfaceError {
    Invalid { side: &'static str, errors: usize },
    Unformattable { module: String, name: String },
    Compiler(CompilerError),
}

impl From<CompilerError> for InterfaceError {
    fn from(error: CompilerError) -> Self {
        Self::Compiler(error)
    }
}

impl fmt::Display for InterfaceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid { side, errors } => write!(
                formatter,
                "the {side} has {errors} error diagnostics; an interface is read from a program that checks"
            ),
            Self::Unformattable { module, name } => {
                write!(
                    formatter,
                    "`{module}.{name}` has no canonical formatted form"
                )
            }
            Self::Compiler(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for InterfaceError {}

#[derive(Debug)]
pub enum VersionRefusal {
    Unreadable { version: String },
    NotNewer { previous: String, proposed: String },
    Mislabelled(Box<MislabelledBump>),
    Interface(InterfaceError),
}

#[derive(Debug)]
pub struct MislabelledBump {
    pub previous: String,
    pub proposed: String,
    pub verdict: Verdict,
    pub required: String,
    pub changes: Vec<Change>,
    pub certificate: String,
}

impl From<InterfaceError> for VersionRefusal {
    fn from(error: InterfaceError) -> Self {
        Self::Interface(error)
    }
}

impl From<CompilerError> for VersionRefusal {
    fn from(error: CompilerError) -> Self {
        Self::Interface(error.into())
    }
}

impl fmt::Display for VersionRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable { version } => write!(
                formatter,
                "error[unreadable-version]: `{version}` is not a MAJOR.MINOR.PATCH version"
            ),
            Self::NotNewer { previous, proposed } => write!(
                formatter,
                "error[version-not-newer]: {proposed} does not follow {previous}"
            ),
            Self::Mislabelled(bump) => {
                let MislabelledBump {
                    previous,
                    proposed,
                    verdict,
                    required,
                    changes,
                    certificate,
                } = &**bump;
                let reason = match verdict {
                    Verdict::ClauseBreaking(_) => "widens a public clause",
                    Verdict::Breaking => "breaks a public signature",
                    Verdict::Additive => "adds a public item",
                    Verdict::Compatible => "changes a public item",
                };
                writeln!(
                    formatter,
                    "error[mislabelled-version]: {proposed} over {previous} {reason}"
                )?;
                for change in changes {
                    let Some(verdict) = change.verdict else {
                        continue;
                    };
                    let flat = |text: &Option<String>| {
                        text.as_deref().map_or_else(String::new, |text| {
                            text.split_whitespace().collect::<Vec<_>>().join(" ")
                        })
                    };
                    writeln!(
                        formatter,
                        "  pub {} {}: {} -> {}     {verdict}",
                        change.kind,
                        change.name,
                        flat(&change.before),
                        flat(&change.after)
                    )?;
                }
                writeln!(formatter, "  required: {required}")?;
                write!(formatter, "  certificate: {certificate}")
            }
            Self::Interface(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for VersionRefusal {}

impl Session {
    pub fn public_interface_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<PublicInterface, InterfaceError> {
        let declared = declared::read(self, request, "program", None)?;
        let meter = request.control();
        let mut items = Vec::new();
        let mut capacity = 0;
        for declaration in declared.iter().filter(|declaration| declaration.public) {
            meter.work(1)?;
            admit_aggregate_owner(meter)?;
            let uses = declaration
                .uses
                .as_ref()
                .map(|uses| copy_texts(request, uses))
                .transpose()?;
            let item = InterfaceItem {
                module: copy_prepaid_text(meter, &declaration.module)?,
                kind: declaration.kind,
                name: copy_prepaid_text(meter, &declaration.name)?,
                signature: copy_prepaid_text(meter, &declaration.signature)?,
                uses,
                fip: declaration.fip,
                def_hash: copy_hash(request, &declaration.hash)?,
            };
            push_admitting_shell(meter, &mut items, &mut capacity, item)?;
        }
        declared::retire_all(request, declared)?;
        Ok(PublicInterface { items })
    }

    pub fn def_hashes_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<Vec<DefinitionHash>, InterfaceError> {
        let declared = declared::read(self, request, "program", None)?;
        let meter = request.control();
        let mut rows = Vec::new();
        let mut capacity = 0;
        for declaration in &declared {
            meter.work(1)?;
            admit_aggregate_owner(meter)?;
            let row = DefinitionHash {
                module: copy_prepaid_text(meter, &declaration.module)?,
                kind: declaration.kind,
                name: copy_prepaid_text(meter, &declaration.name)?,
                def_hash: copy_hash(request, &declaration.hash)?,
            };
            push_admitting_shell(meter, &mut rows, &mut capacity, row)?;
        }
        declared::retire_all(request, declared)?;
        Ok(rows)
    }

    pub fn graph_hash_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<DefHash, InterfaceError> {
        let mut targets = declared::Targets::default();
        let declared = declared::read(self, request, "program", Some(&mut targets))?;
        let result = (|| {
            let names = targets.function_names();
            let function_hashes: HashMap<_, _> = declared
                .iter()
                .filter_map(|row| row.function.map(|id| (id, row.hash.sha256.as_str())))
                .collect();
            let mut nodes = Vec::new();
            let mut edges = Vec::new();
            let database = RootDatabase::default();
            for data in &self.modules {
                request.poll()?;
                let formatted = match crate::fmt::format_file_with_request(
                    request,
                    &database,
                    &data.path,
                    &data.source,
                    data.level(),
                ) {
                    Ok(formatted) => formatted,
                    Err(FormatError::Compiler(error)) => return Err(error.into()),
                    Err(FormatError::Diagnostics(_)) => {
                        return Err(InterfaceError::Unformattable {
                            module: data.name.clone(),
                            name: "source".to_string(),
                        });
                    }
                };
                request.control().work(formatted.len() as u64 / 64 + 1)?;
                nodes.push(graph_fields(&[
                    &data.name,
                    "source",
                    "",
                    &sha256_hex(formatted.as_bytes()),
                ]));
            }
            for declaration in &declared {
                request.control().work(1)?;
                let node = graph_fields(&[
                    &declaration.module,
                    declaration.kind,
                    &declaration.name,
                    &declaration.hash.sha256,
                ]);
                let mut reached = BTreeSet::new();
                for target in &declaration.resolved {
                    request.control().work(1)?;
                    if let Some((module, function, id)) = names.get(target) {
                        let hash = function_hashes.get(id).copied().unwrap_or("");
                        reached
                            .insert(format!("{node}{}", graph_fields(&[module, function, hash])));
                    }
                }
                edges.extend(reached);
                nodes.push(node);
            }
            nodes.sort_unstable();
            edges.sort_unstable();
            let canonical = format!(
                "graph-1\n{}\n{}{}\n{}",
                nodes.len(),
                nodes.concat(),
                edges.len(),
                edges.concat()
            );
            Ok(DefHash {
                scheme: "graph-1",
                sha256: sha256_hex(canonical.as_bytes()),
            })
        })();
        declared::retire_all(request, declared)?;
        result
    }
}

fn graph_fields(fields: &[&str]) -> String {
    let mut row = String::new();
    for field in fields {
        let _ = write!(row, "{}:{field}", field.len());
    }
    row
}

struct Sides {
    before: Vec<Declared>,
    after: Vec<Declared>,
}

impl Sides {
    fn read(
        request: &CompilerRequest,
        base: &Session,
        patch: &Session,
    ) -> Result<Self, InterfaceError> {
        let mut names = declared::Targets::default();
        let before = declared::read(base, request, "base", Some(&mut names))?;
        match declared::read(patch, request, "patch", Some(&mut names)) {
            Ok(after) => Ok(Self { before, after }),
            Err(error) => {
                declared::retire_all(request, before)?;
                Err(error)
            }
        }
    }

    fn retire(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        declared::retire_all(request, self.before)?;
        declared::retire_all(request, self.after)
    }
}

pub fn interface_diff_with_request(
    request: &CompilerRequest,
    base: &Session,
    patch: &Session,
) -> Result<InterfaceDiff, InterfaceError> {
    let sides = Sides::read(request, base, patch)?;
    let diff = diff(request, &sides.before, &sides.after).map(|(report, _)| report);
    sides.retire(request)?;
    diff
}

pub fn diff_certificate_with_request(
    request: &CompilerRequest,
    base: &Session,
    patch: &Session,
) -> Result<DiffCertificate, InterfaceError> {
    let sides = Sides::read(request, base, patch)?;
    let certificate = (|| {
        let (diff, signatures_changed) = diff(request, &sides.before, &sides.after)?;
        let certificate = certificate(request, &sides, signatures_changed);
        diff.retire_with_request(request)?;
        certificate
    })();
    sides.retire(request)?;
    certificate
}

/// The one refusal a registry makes: a version bump smaller than the interface diff requires.
pub fn check_version_bump_with_request(
    request: &CompilerRequest,
    base: &Session,
    patch: &Session,
    previous: &str,
    proposed: &str,
) -> Result<InterfaceDiff, VersionRefusal> {
    let unreadable = |version: &str| VersionRefusal::Unreadable {
        version: version.to_string(),
    };
    let old = Version::parse(previous).ok_or_else(|| unreadable(previous))?;
    let new = Version::parse(proposed).ok_or_else(|| unreadable(proposed))?;
    if new <= old {
        return Err(VersionRefusal::NotNewer {
            previous: previous.to_string(),
            proposed: proposed.to_string(),
        });
    }
    let sides = Sides::read(request, base, patch)?;
    let outcome = judge(request, &sides, previous, proposed, old, new);
    sides.retire(request)?;
    outcome
}

fn judge(
    request: &CompilerRequest,
    sides: &Sides,
    previous: &str,
    proposed: &str,
    old: Version,
    new: Version,
) -> Result<InterfaceDiff, VersionRefusal> {
    let (diff, signatures_changed) = diff(request, &sides.before, &sides.after)?;
    let required = diff.verdict.required_bump();
    let satisfied = match required {
        Bump::Major => new.major > old.major,
        Bump::Minor => new.major > old.major || new.minor > old.minor,
        Bump::Patch => true,
    };
    if satisfied {
        return Ok(diff);
    }
    let (kind, next) = match required {
        Bump::Major => (
            "a new major version",
            old.major.checked_add(1).map(|major| Version {
                major,
                minor: 0,
                patch: 0,
            }),
        ),
        Bump::Minor => (
            "a new minor version",
            old.minor.checked_add(1).map(|minor| Version {
                minor,
                patch: 0,
                ..old
            }),
        ),
        Bump::Patch => (
            "a patch version or more",
            old.patch
                .checked_add(1)
                .map(|patch| Version { patch, ..old }),
        ),
    };
    let required_text = match next {
        Some(next) => format!("{kind} ({next})"),
        None => kind.to_string(),
    };
    let certificate = certificate(request, sides, signatures_changed)?;
    certificate.effects.retire_with_request(request)?;
    let verdict = diff.verdict;
    let (shown, dropped): (Vec<_>, Vec<_>) = diff.changes.into_iter().partition(|change| {
        change
            .verdict
            .is_some_and(|verdict| verdict.required_bump() >= required)
    });
    dropped.retire_with_request(request)?;
    Err(VersionRefusal::Mislabelled(Box::new(MislabelledBump {
        previous: previous.to_string(),
        proposed: proposed.to_string(),
        verdict,
        required: required_text,
        changes: shown,
        certificate: certificate.sentence,
    })))
}

struct Family<'declared> {
    first: &'declared Declared,
    others: Vec<&'declared Declared>,
}

impl<'declared> Family<'declared> {
    fn overload(
        &self,
        request: &CompilerRequest,
        item: &Declared,
    ) -> Result<Option<&'declared Declared>, CompilerError> {
        let receiver = item.receiver();
        for candidate in std::iter::once(self.first).chain(self.others.iter().copied()) {
            request.control().work(1)?;
            if candidate.receiver() == receiver {
                return Ok(Some(candidate));
            }
        }
        Ok(None)
    }
}

type Index<'declared> = HashMap<declared::Key<'declared>, Family<'declared>>;

fn index<'declared>(
    request: &CompilerRequest,
    declared: &'declared [Declared],
    include: impl Fn(&Declared) -> bool,
) -> Result<Index<'declared>, CompilerError> {
    let mut found = Index::with_capacity(declared.len());
    for declaration in declared {
        request.control().work(1)?;
        if include(declaration) {
            found
                .entry(declaration.key())
                .and_modify(|family| family.others.push(declaration))
                .or_insert_with(|| Family {
                    first: declaration,
                    others: Vec::new(),
                });
        }
    }
    request.poll()?;
    Ok(found)
}

/// A sole declaration can change its first parameter. Within an overload set that
/// parameter identifies the declaration across both revisions.
fn counterpart<'declared>(
    request: &CompilerRequest,
    item: &Declared,
    from: &Index<'_>,
    to: &Index<'declared>,
) -> Result<Option<&'declared Declared>, CompilerError> {
    let Some(family) = to.get(&item.key()) else {
        return Ok(None);
    };
    if family.others.is_empty() && from[&item.key()].others.is_empty() {
        return Ok(Some(family.first));
    }
    family.overload(request, item)
}

fn diff(
    request: &CompilerRequest,
    before: &[Declared],
    after: &[Declared],
) -> Result<(InterfaceDiff, usize), InterfaceError> {
    let meter = request.control();
    let old = index(request, before, |item| item.public)?;
    let new = index(request, after, |item| item.public)?;
    let mut signatures_changed = 0;
    let mut verdict = Verdict::Compatible;
    let mut changes = Vec::new();
    let mut capacity = 0;
    let mut push = |change: Change| -> Result<(), CompilerError> {
        if let Some(change_verdict) = change.verdict {
            verdict = verdict.join(change_verdict);
        }
        admit_aggregate_owner(meter)?;
        push_admitting_shell(meter, &mut changes, &mut capacity, change)
    };
    for was in before.iter().filter(|was| was.public) {
        meter.work(1)?;
        let Some(now) = counterpart(request, was, &old, &new)? else {
            signatures_changed += 1;
            push(change(
                request,
                was,
                Moved::Item,
                Direction::Removed,
                Some(&was.signature),
                None,
                Verdict::of_visibility(true, false),
            )?)?;
            continue;
        };
        let mut changed = false;
        moved(request, was, now, &mut |change| {
            changed |= change.verdict.is_some();
            push(change)
        })?;
        signatures_changed += usize::from(changed);
    }
    for now in after.iter().filter(|now| now.public) {
        meter.work(1)?;
        if counterpart(request, now, &new, &old)?.is_none() {
            push(change(
                request,
                now,
                Moved::Item,
                Direction::Added,
                None,
                Some(&now.signature),
                Verdict::of_visibility(false, true),
            )?)?;
        }
    }
    Ok((InterfaceDiff { verdict, changes }, signatures_changed))
}

/// The clauses of one `pub` item that moved between two versions of it.
fn moved(
    request: &CompilerRequest,
    was: &Declared,
    now: &Declared,
    push: &mut impl FnMut(Change) -> Result<(), CompilerError>,
) -> Result<(), InterfaceError> {
    let (shown_before, shown_after) = if was.signature == now.signature {
        (body_text(&was.body), body_text(&now.body))
    } else {
        (was.signature.clone(), now.signature.clone())
    };
    if was.body != now.body || was.bounds.len() != now.bounds.len() {
        push(change(
            request,
            now,
            Moved::Signature,
            Direction::Changed,
            Some(&shown_before),
            Some(&shown_after),
            Some(Verdict::Breaking),
        )?)?;
    } else {
        let tightened = was
            .bounds
            .iter()
            .zip(&now.bounds)
            .any(|(was, now)| !now.within(was));
        let loosened = was
            .bounds
            .iter()
            .zip(&now.bounds)
            .any(|(was, now)| !was.within(now));
        if tightened || loosened {
            let (direction, verdict) = if tightened {
                (Direction::Added, Verdict::Breaking)
            } else {
                (Direction::Removed, Verdict::Compatible)
            };
            push(change(
                request,
                now,
                Moved::Bounds,
                direction,
                Some(&was.signature),
                Some(&now.signature),
                Some(verdict),
            )?)?;
        }
    }
    if let Some((direction, verdict)) = defaults_moved(&was.defaults, &now.defaults) {
        push(change(
            request,
            now,
            Moved::Default,
            direction,
            Some(&was.signature),
            Some(&now.signature),
            Some(verdict),
        )?)?;
    }
    if let (Some(old_ceiling), Some(new_ceiling), Some(old_uses), Some(new_uses)) =
        (&was.ceiling, &now.ceiling, &was.uses, &now.uses)
    {
        let widened = lacks(request, new_ceiling, old_ceiling)?;
        if widened || lacks(request, old_ceiling, new_ceiling)? {
            let direction = if widened {
                Direction::Widened
            } else {
                Direction::Narrowed
            };
            push(change(
                request,
                now,
                Moved::Uses,
                direction,
                Some(&uses_text(old_uses)),
                Some(&uses_text(new_uses)),
                Some(Verdict::of_ceiling(widened)),
            )?)?;
        }
    }
    if let (Some(old_fip), Some(new_fip)) = (was.fip, now.fip)
        && old_fip != new_fip
    {
        let direction = if new_fip {
            Direction::Gained
        } else {
            Direction::Lost
        };
        push(change(
            request,
            now,
            Moved::Fip,
            direction,
            Some(fip_text(old_fip)),
            Some(fip_text(new_fip)),
            None,
        )?)?;
    }
    Ok(())
}

fn certificate(
    request: &CompilerRequest,
    sides: &Sides,
    signatures_changed: usize,
) -> Result<DiffCertificate, InterfaceError> {
    let meter = request.control();
    let old = index(request, &sides.before, |item| item.kind == "fn")?;
    let mut unresolved = false;
    let mut forwarding = false;
    let mut effects = BTreeSet::new();
    for now in sides.after.iter().filter(|now| now.kind == "fn") {
        meter.work(1)?;
        if let Some(family) = old.get(&now.key())
            && let Some(was) = family.overload(request, now)?
            && was.hash == now.hash
            && was.resolved == now.resolved
            && was.unknown == now.unknown
            && was.forwards == now.forwards
            && !lacks(request, &was.ground, &now.ground)?
            && !lacks(request, &now.ground, &was.ground)?
        {
            continue;
        }
        unresolved |= now.unknown;
        forwarding |= now.forwards;
        effects.extend(now.inferred.iter().cloned());
    }
    let effects: Vec<String> = effects.into_iter().collect();
    let changed = match signatures_changed {
        0 => "no public signature changed".to_string(),
        1 => "one public signature changed".to_string(),
        count => format!("{count} public signatures changed"),
    };
    let sentence = if unresolved {
        format!(
            "this diff has no effect bound: a changed function has a hole or an unresolved call, and {changed}"
        )
    } else if forwarding {
        format!(
            "this diff has no effect bound: a changed function forwards the authority of a function it is passed, and {changed}"
        )
    } else {
        format!(
            "this diff cannot perform effects outside {{{}}}, and {changed}",
            effects.join(", ")
        )
    };
    Ok(DiffCertificate {
        bounded: !unresolved && !forwarding,
        effects: copy_texts(request, &effects)?,
        signatures_changed,
        sentence: copy_prepaid_text(meter, &sentence)?,
    })
}

fn change(
    request: &CompilerRequest,
    declaration: &Declared,
    clause: Moved,
    direction: Direction,
    before: Option<&str>,
    after: Option<&str>,
    verdict: Option<Verdict>,
) -> Result<Change, CompilerError> {
    let meter = request.control();
    let text = |text: Option<&str>| text.map(|text| copy_prepaid_text(meter, text)).transpose();
    Ok(Change {
        module: copy_prepaid_text(meter, &declaration.module)?,
        kind: declaration.kind,
        name: copy_prepaid_text(meter, &declaration.name)?,
        clause,
        direction,
        before: text(before)?,
        after: text(after)?,
        verdict,
    })
}

/// Whether `left` names an effect `right` does not, by owning module and path.
fn lacks(
    request: &CompilerRequest,
    left: &[NominalAuthority],
    right: &[NominalAuthority],
) -> Result<bool, CompilerError> {
    let meter = request.control();
    meter.work(right.len() as u64 + 1)?;
    let known: HashSet<(&str, &str)> = right
        .iter()
        .map(|row| (row.module.as_str(), row.effect.as_str()))
        .collect();
    for row in left {
        meter.work(1)?;
        if !known.contains(&(row.module.as_str(), row.effect.as_str())) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn defaults_moved(
    before: &[Option<String>],
    after: &[Option<String>],
) -> Option<(Direction, Verdict)> {
    if before.len() != after.len() {
        return None;
    }
    let mut moved = None;
    for (was, now) in before.iter().zip(after) {
        let step = match (was, now) {
            (Some(_), None) => (Direction::Removed, Verdict::Breaking),
            (Some(was), Some(now)) if was != now => (Direction::Changed, Verdict::Breaking),
            (None, Some(_)) => (Direction::Added, Verdict::Compatible),
            _ => continue,
        };
        if step.1 == Verdict::Breaking {
            return Some(step);
        }
        moved.get_or_insert(step);
    }
    moved
}

fn uses_text(paths: &[String]) -> String {
    if paths.is_empty() {
        "authority-free".to_string()
    } else {
        format!("uses {}", paths.join(", "))
    }
}

fn fip_text(fip: bool) -> &'static str {
    if fip { "fip" } else { "not fip" }
}

fn copy_hash(request: &CompilerRequest, hash: &DefHash) -> Result<DefHash, CompilerError> {
    Ok(DefHash {
        scheme: hash.scheme,
        sha256: copy_prepaid_text(request.control(), &hash.sha256)?,
    })
}

fn copy_texts(request: &CompilerRequest, values: &[String]) -> Result<Vec<String>, CompilerError> {
    let meter = request.control();
    let mut copies = Vec::new();
    let mut capacity = 0;
    for value in values {
        meter.work(1)?;
        let copy = copy_prepaid_text(meter, value)?;
        push_admitting_shell(meter, &mut copies, &mut capacity, copy)?;
    }
    Ok(copies)
}

impl RetireWithRequest for DefHash {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        retire_text(request.control(), &self.sha256)
    }
}

impl RetireWithRequest for InterfaceItem {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let meter = request.control();
        retire_aggregate_owner(meter)?;
        retire_text(meter, &self.module)?;
        retire_text(meter, &self.name)?;
        retire_text(meter, &self.signature)?;
        self.uses.retire_with_request(request)?;
        self.def_hash.retire_with_request(request)
    }
}

impl RetireWithRequest for PublicInterface {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        self.items.retire_with_request(request)
    }
}

impl RetireWithRequest for DefinitionHash {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let meter = request.control();
        retire_aggregate_owner(meter)?;
        retire_text(meter, &self.module)?;
        retire_text(meter, &self.name)?;
        self.def_hash.retire_with_request(request)
    }
}

impl RetireWithRequest for Change {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let meter = request.control();
        retire_aggregate_owner(meter)?;
        retire_text(meter, &self.module)?;
        retire_text(meter, &self.name)?;
        self.before.retire_with_request(request)?;
        self.after.retire_with_request(request)
    }
}

impl RetireWithRequest for InterfaceDiff {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        self.changes.retire_with_request(request)
    }
}

impl RetireWithRequest for DiffCertificate {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        self.effects.retire_with_request(request)?;
        retire_text(request.control(), &self.sentence)
    }
}

impl RetireWithRequest for VersionRefusal {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        match self {
            Self::Mislabelled(bump) => {
                bump.changes.retire_with_request(request)?;
                retire_text(request.control(), &bump.certificate)
            }
            Self::Unreadable { .. } | Self::NotNewer { .. } | Self::Interface(_) => Ok(()),
        }
    }
}
