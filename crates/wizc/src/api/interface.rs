use std::fmt;

use crate::RootDatabase;
use crate::ast;
use crate::check::types::{WithParams, display};
use crate::check::world::STD_MODULES;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    admit_aggregate_owner, copy_prepaid_text, push_admitting_shell, retire_aggregate_owner,
    retire_text,
};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::diagnostics::Severity;
use crate::docgen::{self, Visibility};
use crate::fmt::FormatError;
use crate::project::ModuleData;
use crate::sha256::sha256_hex;
use crate::span::Span;

use super::{RetireWithRequest, Session};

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

struct Declared {
    module: String,
    kind: &'static str,
    name: String,
    signature: String,
    uses: Option<Vec<String>>,
    fip: Option<bool>,
    inferred: Vec<String>,
    unknown: bool,
    hash: DefHash,
}

impl Session {
    pub fn public_interface_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<PublicInterface, InterfaceError> {
        let declared = declarations(self, request, "program", Visibility::PublicOnly)?;
        let meter = request.control();
        let mut items = Vec::new();
        let mut capacity = 0;
        for declaration in &declared {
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
        Ok(PublicInterface { items })
    }

    pub fn def_hashes_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<Vec<DefinitionHash>, InterfaceError> {
        let declared = declarations(self, request, "program", Visibility::IncludingPrivate)?;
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
        Ok(rows)
    }
}

pub fn interface_diff_with_request(
    request: &CompilerRequest,
    base: &Session,
    patch: &Session,
) -> Result<InterfaceDiff, InterfaceError> {
    let before = declarations(base, request, "base", Visibility::PublicOnly)?;
    let after = declarations(patch, request, "patch", Visibility::PublicOnly)?;
    diff(request, &before, &after)
}

pub fn diff_certificate_with_request(
    request: &CompilerRequest,
    base: &Session,
    patch: &Session,
) -> Result<DiffCertificate, InterfaceError> {
    let before = declarations(base, request, "base", Visibility::PublicOnly)?;
    let after = declarations(patch, request, "patch", Visibility::PublicOnly)?;
    let signatures_changed = diff(request, &before, &after)?
        .changes
        .iter()
        .filter(|change| change.verdict.is_some() && change.direction != Direction::Added)
        .map(|change| (&change.module, change.kind, &change.name))
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    let before = declarations(base, request, "base", Visibility::IncludingPrivate)?;
    let after = declarations(patch, request, "patch", Visibility::IncludingPrivate)?;
    let meter = request.control();
    let mut bounded = true;
    let mut effects = std::collections::BTreeSet::new();
    for declaration in &after {
        meter.work(1)?;
        let unchanged = before.iter().any(|old| {
            old.module == declaration.module
                && old.kind == declaration.kind
                && old.name == declaration.name
                && old.hash == declaration.hash
        });
        if declaration.kind != "fn" || unchanged {
            continue;
        }
        bounded &= !declaration.unknown;
        effects.extend(declaration.inferred.iter().cloned());
    }
    let effects: Vec<String> = effects.into_iter().collect();
    let changed = match signatures_changed {
        0 => "no public signature changed".to_string(),
        1 => "one public signature changed".to_string(),
        count => format!("{count} public signatures changed"),
    };
    let sentence = if bounded {
        format!(
            "this diff cannot perform effects outside {{{}}}, and {changed}",
            effects.join(", ")
        )
    } else {
        format!(
            "this diff has no effect bound: a changed function has a hole or an unresolved call, and {changed}"
        )
    };
    Ok(DiffCertificate {
        bounded,
        effects: copy_texts(request, &effects)?,
        signatures_changed,
        sentence: copy_prepaid_text(meter, &sentence)?,
    })
}

/// The one refusal `wzi publish` makes: a version bump smaller than the interface diff requires.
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
    let old = parse_version(previous).ok_or_else(|| unreadable(previous))?;
    let new = parse_version(proposed).ok_or_else(|| unreadable(proposed))?;
    if new <= old {
        return Err(VersionRefusal::NotNewer {
            previous: previous.to_string(),
            proposed: proposed.to_string(),
        });
    }
    let diff = interface_diff_with_request(request, base, patch)?;
    let required = diff.verdict.required_bump();
    let satisfied = match required {
        Bump::Major => new.0 > old.0,
        Bump::Minor => new.0 > old.0 || new.1 > old.1,
        Bump::Patch => true,
    };
    if satisfied {
        return Ok(diff);
    }
    let (kind, next) = match required {
        Bump::Major => ("a new major version", (old.0 + 1, 0, 0)),
        Bump::Minor => ("a new minor version", (old.0, old.1 + 1, 0)),
        Bump::Patch => ("a patch version or more", (old.0, old.1, old.2 + 1)),
    };
    let certificate = diff_certificate_with_request(request, base, patch)?.sentence;
    let changes = diff
        .changes
        .into_iter()
        .filter(|change| {
            change
                .verdict
                .is_some_and(|verdict| verdict.required_bump() >= required)
        })
        .collect();
    Err(VersionRefusal::Mislabelled(Box::new(MislabelledBump {
        previous: previous.to_string(),
        proposed: proposed.to_string(),
        verdict: diff.verdict,
        required: format!("{kind} ({}.{}.{})", next.0, next.1, next.2),
        changes,
        certificate,
    })))
}

fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let mut parts = text.split('.');
    let mut number = || {
        let part = parts.next()?;
        (!part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| part.parse().ok())
            .flatten()
    };
    let version = (number()?, number()?, number()?);
    parts.next().is_none().then_some(version)
}

fn diff(
    request: &CompilerRequest,
    before: &[Declared],
    after: &[Declared],
) -> Result<InterfaceDiff, InterfaceError> {
    let meter = request.control();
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
    let key = |declaration: &Declared| {
        (
            declaration.module.clone(),
            declaration.kind,
            declaration.name.clone(),
        )
    };
    for old in before {
        meter.work(1)?;
        let Some(new) = after.iter().find(|new| key(new) == key(old)) else {
            push(change(
                request,
                old,
                Moved::Item,
                Direction::Removed,
                Some(&old.signature),
                None,
                Some(Verdict::Breaking),
            )?)?;
            continue;
        };
        if old.signature != new.signature {
            push(change(
                request,
                new,
                Moved::Signature,
                Direction::Changed,
                Some(&old.signature),
                Some(&new.signature),
                Some(Verdict::Breaking),
            )?)?;
        }
        if let (Some(old_uses), Some(new_uses)) = (&old.uses, &new.uses) {
            let widened = new_uses.iter().any(|path| !covered(old_uses, path));
            let narrowed = old_uses.iter().any(|path| !covered(new_uses, path));
            if widened || narrowed {
                let direction = if widened {
                    Direction::Widened
                } else {
                    Direction::Narrowed
                };
                let verdict = Verdict::of_ceiling(widened);
                push(change(
                    request,
                    new,
                    Moved::Uses,
                    direction,
                    Some(&uses_text(old_uses)),
                    Some(&uses_text(new_uses)),
                    Some(verdict),
                )?)?;
            }
        }
        if let (Some(old_fip), Some(new_fip)) = (old.fip, new.fip)
            && old_fip != new_fip
        {
            let direction = if new_fip {
                Direction::Gained
            } else {
                Direction::Lost
            };
            push(change(
                request,
                new,
                Moved::Fip,
                direction,
                Some(fip_text(old_fip)),
                Some(fip_text(new_fip)),
                None,
            )?)?;
        }
    }
    for new in after {
        meter.work(1)?;
        if !before.iter().any(|old| key(old) == key(new)) {
            push(change(
                request,
                new,
                Moved::Item,
                Direction::Added,
                None,
                Some(&new.signature),
                Some(Verdict::Additive),
            )?)?;
        }
    }
    Ok(InterfaceDiff { verdict, changes })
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

fn covered(ceiling: &[String], path: &str) -> bool {
    ceiling.iter().any(|outer| {
        path == outer
            || path
                .strip_prefix(outer.as_str())
                .is_some_and(|rest| rest.starts_with('.'))
    })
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

fn declarations(
    session: &Session,
    request: &CompilerRequest,
    side: &'static str,
    visibility: Visibility,
) -> Result<Vec<Declared>, InterfaceError> {
    let found = session.diagnostics_with_request(request)?;
    let errors = found
        .iter()
        .filter(|entry| entry.diagnostic.severity == Severity::Error)
        .count();
    found.retire_with_request(request)?;
    if errors != 0 {
        return Err(InterfaceError::Invalid { side, errors });
    }
    let database = RootDatabase::default();
    let mut declared = Vec::new();
    for module in docgen::collect(session, visibility) {
        request.poll()?;
        let data = session
            .modules
            .iter()
            .find(|data| data.name == module.name)
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        for entry in module.items {
            let hash = def_hash(
                request,
                &database,
                data,
                entry.span,
                &module.name,
                &entry.name,
            )?;
            declared.push(Declared {
                module: module.name.clone(),
                kind: entry.kind,
                name: entry.name,
                signature: entry.signature,
                uses: (entry.kind == "fn").then(|| entry.declared.unwrap_or_default()),
                fip: entry.fip,
                inferred: entry.inferred,
                unknown: entry.unknown,
                hash,
            });
        }
    }
    for (name, module, span) in conformances(session) {
        let data = &session.modules[module];
        let hash = def_hash(request, &database, data, span, &data.name, &name)?;
        declared.push(Declared {
            module: data.name.clone(),
            kind: "conform",
            name,
            signature: String::new(),
            uses: None,
            fip: None,
            inferred: Vec::new(),
            unknown: false,
            hash,
        });
    }
    Ok(declared)
}

fn conformances(session: &Session) -> Vec<(String, usize, Span)> {
    let world = &session.checked.world;
    world
        .conformances
        .iter()
        .filter(|info| {
            !info.derived && info.module.0 as usize >= STD_MODULES && info.interface.is_some()
        })
        .filter_map(|info| {
            let module = info.module.0 as usize - STD_MODULES;
            let names = WithParams {
                names: world,
                params: &info.generic_names,
            };
            let head = display(&info.conforming_type()?, &names);
            let interface = world.interface_info(info.interface?);
            let args: Vec<String> = info.args.iter().map(|arg| display(arg, &names)).collect();
            let args = if args.is_empty() {
                String::new()
            } else {
                format!("<{}>", args.join(", "))
            };
            let ast::Item::Conform(item) = &session.modules[module].ast().items[info.item as usize]
            else {
                return None;
            };
            let span = item.span;
            Some((format!("{head} to {}{args}", interface.name), module, span))
        })
        .collect()
}

fn def_hash(
    request: &CompilerRequest,
    database: &RootDatabase,
    module: &ModuleData,
    span: Span,
    module_name: &str,
    name: &str,
) -> Result<DefHash, InterfaceError> {
    let formatted = match crate::fmt::format_file_with_request(
        request,
        database,
        &module.path,
        span.text(&module.source),
    ) {
        Ok(text) => text,
        Err(FormatError::Compiler(error)) => return Err(error.into()),
        Err(FormatError::Diagnostics(_)) => {
            return Err(InterfaceError::Unformattable {
                module: module_name.to_string(),
                name: name.to_string(),
            });
        }
    };
    request.control().work(formatted.len() as u64 / 64 + 1)?;
    Ok(DefHash {
        scheme: SCHEME,
        sha256: sha256_hex(formatted.as_bytes()),
    })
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
