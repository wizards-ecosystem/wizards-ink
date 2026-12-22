use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use crate::compiler_control::{CompilerError, CompilerRequest};

use super::activation::member_of;
use super::assess::{Facts, declared_foreign};
use super::build::PluginDecl;
use super::lock::{Acknowledgment, Lock, LockSource, LockedPackage, Provenance};
use super::policy::Policy;
use super::registry::{Registry, Row};
use super::resolve::{Disagreement, Identity, Need, reachable, select, verify};
use super::schema::{PackageFile, Requirement, Version, confusable_key, parse_package_file};
use super::sign;
use super::store::{self, Project, meter};
use super::{LOCK_FILE, refuse};
use wizexec::package::{PACKAGE_FILE, tree_digest};
use wizhost::trees::{self, Files};
use wizir::foreign::evidence::EvidenceClass;

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Fetched {
    pub file: PackageFile,
    pub tree: String,
    pub files: Files,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Member {
    pub identity: Identity,
    pub version: Version,
    pub tree: String,
    pub path: Option<String>,
    pub provenance: Option<Provenance>,
    pub yanked: bool,
    pub file: PackageFile,
    pub files: Files,
}

impl Member {
    pub(super) fn source(&self) -> LockSource {
        match &self.path {
            Some(path) => LockSource::Path(path.clone()),
            None => LockSource::Registry(self.identity.registry.clone()),
        }
    }

    /// The `artifact:sha256` of each component the package declares and ships under `src/`.
    pub(super) fn components(&self, artifacts: &[String]) -> Vec<String> {
        let mut held: Vec<String> = artifacts
            .iter()
            .filter_map(|artifact| {
                let (_, content) = self
                    .files
                    .iter()
                    .find(|(path, _)| path.strip_prefix("src/") == Some(artifact.as_str()))?;
                Some(format!(
                    "{artifact}:{}",
                    wizexec::sha256::sha256_hex(content)
                ))
            })
            .collect();
        held.sort();
        held.dedup();
        held
    }

    pub(super) fn needs(file: &PackageFile) -> Vec<Need> {
        file.dependencies
            .iter()
            .filter_map(|dependency| match &dependency.requirement {
                Requirement::Registry {
                    version, registry, ..
                } => Some((Identity::of(registry, &dependency.key, *version), *version)),
                Requirement::Path(_) => None,
            })
            .collect()
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Resolution {
    pub root: PackageFile,
    pub members: Vec<Member>,
}

impl Resolution {
    /// The lock for this build list; `facts` holds each member's, in member order.
    pub(super) fn lock(
        &self,
        toolchain: &str,
        facts: &[Facts],
        acknowledgments: Vec<Acknowledgment>,
    ) -> Lock {
        Lock::new(
            toolchain,
            &self.root.name,
            self.members
                .iter()
                .zip(facts)
                .map(|(member, facts)| LockedPackage {
                    name: member.identity.name.clone(),
                    version: member.version,
                    source: member.source(),
                    tree: member.tree.clone(),
                    dependencies: self.dependencies(member),
                    declared: facts.declared.clone(),
                    inferred: facts.inferred.clone(),
                    native: facts.native.clone(),
                    plugins: member
                        .file
                        .plugin
                        .as_ref()
                        .map_or_else(Vec::new, PluginDecl::facts),
                    components: member.components(&facts.components),
                    provenance: member.provenance.clone(),
                    yanked: member.yanked,
                })
                .collect(),
            acknowledgments,
        )
    }

    fn name_of(&self, at: usize) -> String {
        format!(
            "{}@{}",
            self.members[at].identity.name, self.members[at].version
        )
    }

    /// The members `member` imports, as `name@version`, sorted.
    pub(super) fn dependencies(&self, member: &Member) -> Vec<String> {
        let mut named: Vec<String> = self
            .edges(&member.file)
            .into_iter()
            .map(|(_, at)| self.name_of(at))
            .collect();
        named.sort();
        named
    }

    /// The members the root imports directly, as `name@version`, sorted.
    pub(super) fn direct(&self) -> Vec<String> {
        let mut named: Vec<String> = self
            .root
            .dependencies
            .iter()
            .filter_map(|dependency| member_of(self, dependency))
            .map(|at| self.name_of(at))
            .collect();
        named.sort();
        named
    }

    pub(super) fn find(&self, identity: &Identity) -> Option<usize> {
        self.members
            .binary_search_by(|member| member.identity.cmp(identity))
            .ok()
    }

    pub(super) fn edges(&self, file: &PackageFile) -> Vec<(String, usize)> {
        Member::needs(file)
            .into_iter()
            .filter_map(|(identity, _)| Some((identity.name.clone(), self.find(&identity)?)))
            .collect()
    }
}

pub(super) fn stale(why: std::fmt::Arguments<'_>) -> CompilerError {
    refuse(
        "lockfile-stale",
        LOCK_FILE,
        None,
        format_args!("{why}: run `wzi update` to rewrite it"),
    )
}

pub(super) fn read_member(
    request: &CompilerRequest,
    files: &Files,
    label: &str,
    identity_name: &str,
    version: Option<Version>,
) -> Result<PackageFile, CompilerError> {
    let Some((_, content)) = files.iter().find(|(path, _)| path == PACKAGE_FILE) else {
        return Err(refuse(
            "package-identity-mismatch",
            label,
            None,
            format_args!("the artifact has no `wzi.toml`"),
        ));
    };
    let path = format!("{label}/{PACKAGE_FILE}");
    let text = std::str::from_utf8(content).map_err(|error| {
        refuse(
            "invalid-package-file",
            &path,
            None,
            format_args!(
                "the file is not UTF-8 (invalid byte {})",
                error.valid_up_to()
            ),
        )
    })?;
    let file = parse_package_file(request, &path, text, false)?;
    if file.name != identity_name || version.is_some_and(|wanted| file.version != wanted) {
        return Err(refuse(
            "package-identity-mismatch",
            &path,
            None,
            format_args!(
                "the file says {} {}, but the dependency asked for {identity_name}{}",
                file.name,
                file.version,
                version.map_or_else(String::new, |version| format!(" {version}"))
            ),
        ));
    }
    Ok(file)
}

pub(super) fn root_path<'file>(root: &'file PackageFile, name: &str) -> Option<&'file str> {
    root.dependencies
        .iter()
        .find_map(|dependency| match &dependency.requirement {
            Requirement::Path(path) if dependency.key == name => Some(path.as_str()),
            _ => None,
        })
}

pub(super) fn path_member(
    request: &CompilerRequest,
    project: &Project,
    relative: &str,
    name: &str,
) -> Result<Fetched, CompilerError> {
    let dir = project
        .open_path(relative)
        .map_err(|error| trees::unreadable_package(Path::new(relative), &error))?;
    let files = store::read_tree(request, &dir, relative)?;
    let file = read_member(request, &files, relative, name, None)?;
    Ok(Fetched {
        file,
        tree: tree_digest(&files),
        files,
    })
}

pub(super) struct Online<'run> {
    pub project: &'run Project,
    pub root: &'run PackageFile,
    pub previous: Option<&'run Lock>,
    pub offline: bool,
    registries: Vec<(String, Registry)>,
    rows: HashMap<(String, String), Vec<Row>>,
    paths: BTreeMap<String, (String, Fetched)>,
    /// The one registry that answers for every name, yanked versions included, when a published release is read
    /// back: nothing is installed, so nothing is cached.
    published: bool,
}

impl<'run> Online<'run> {
    pub(super) fn new(
        project: &'run Project,
        root: &'run PackageFile,
        previous: Option<&'run Lock>,
        offline: bool,
    ) -> Self {
        Self {
            project,
            root,
            previous,
            offline,
            registries: Vec::new(),
            rows: HashMap::new(),
            paths: BTreeMap::new(),
            published: false,
        }
    }

    pub(super) fn published(
        project: &'run Project,
        root: &'run PackageFile,
        registry: Registry,
    ) -> Self {
        Self {
            registries: vec![(String::new(), registry)],
            published: true,
            ..Self::new(project, root, None, false)
        }
    }

    pub(super) fn registry(
        &mut self,
        request: &CompilerRequest,
        name: &str,
    ) -> Result<usize, CompilerError> {
        if self.published {
            return Ok(0);
        }
        if let Some(index) = self.registries.iter().position(|(held, _)| held == name) {
            return Ok(index);
        }
        let Some(definition) = self.root.registries.iter().find(|held| held.name == name) else {
            return Err(refuse(
                "unknown-registry",
                PACKAGE_FILE,
                None,
                format_args!("no registry is named `{name}`: add it under `[registries]`"),
            ));
        };
        if self.offline {
            return Err(refuse(
                "not-cached",
                PACKAGE_FILE,
                None,
                format_args!("registry `{name}` is not read under `--offline`"),
            ));
        }
        let opened = Registry::open_named(request, self.project, definition)?;
        self.registries.push((name.to_string(), opened));
        Ok(self.registries.len() - 1)
    }

    pub(super) fn rows(
        &mut self,
        request: &CompilerRequest,
        registry: &str,
        package: &str,
    ) -> Result<&[Row], CompilerError> {
        let key = (registry.to_string(), package.to_string());
        if !self.rows.contains_key(&key) {
            let index = self.registry(request, registry)?;
            let rows = self.registries[index].1.rows(request, package)?;
            self.rows.insert(key.clone(), rows);
        }
        Ok(&self.rows[&key])
    }

    fn row(
        &mut self,
        request: &CompilerRequest,
        identity: &Identity,
        version: Version,
    ) -> Result<Option<Row>, CompilerError> {
        Ok(self
            .rows(request, &identity.registry, &identity.name)?
            .iter()
            .find(|row| row.version == version)
            .cloned())
    }

    fn path(&mut self, request: &CompilerRequest, name: &str) -> Result<&Fetched, CompilerError> {
        if !self.paths.contains_key(name) {
            let relative = root_path(self.root, name).unwrap_or_default().to_string();
            let fetched = path_member(request, self.project, &relative, name)?;
            self.paths.insert(name.to_string(), (relative, fetched));
        }
        Ok(&self.paths[name].1)
    }

    /// The package file of a reached version, read without caching it: `None` where the registry holds no such version.
    fn requirements(
        &mut self,
        request: &CompilerRequest,
        identity: &Identity,
        version: Version,
    ) -> Result<Option<PackageFile>, CompilerError> {
        if identity.is_path() {
            return self
                .path(request, &identity.name)
                .map(|fetched| Some(fetched.file.clone()));
        }
        let Some(row) = self.row(request, identity, version)? else {
            return Ok(None);
        };
        let label = Project::cache_path(&row.tree);
        let files = if store::is_cached(self.project, &row.tree) {
            let dir = self
                .project
                .dir
                .open_dir(&label)
                .map_err(|error| trees::unreadable(Path::new(&label), &error))?;
            store::read_manifest(&dir, &label)?
        } else {
            let index = self.registry(request, &identity.registry)?;
            self.registries[index].1.manifest(&row.tree)?
        };
        row.check_manifest(&files, &label)?;
        read_member(request, &files, &label, &identity.name, Some(version)).map(Some)
    }

    fn artifact(
        &mut self,
        request: &CompilerRequest,
        identity: &Identity,
        row: &Row,
    ) -> Result<Files, CompilerError> {
        if store::is_cached(self.project, &row.tree) {
            return store::cached(request, self.project, &row.tree).map(|(_, files)| files);
        }
        let index = self.registry(request, &identity.registry)?;
        let files = self.registries[index].1.artifact(request, &row.tree)?;
        if !self.published {
            let cache = trees::cache_dir(&self.project.dir)?;
            trees::place_tree(&meter(request), &cache, &row.tree, trees::CACHE_DIR, &files)?;
        }
        Ok(files)
    }

    /// What the selection needs of one chosen version: refused if unknown or newly yanked, and cached.
    fn member(
        &mut self,
        request: &CompilerRequest,
        identity: Identity,
        version: Version,
    ) -> Result<Member, CompilerError> {
        if identity.is_path() {
            let fetched = self.path(request, &identity.name)?.clone();
            let relative = self.paths[&identity.name].0.clone();
            return Ok(Member {
                identity,
                version,
                tree: fetched.tree,
                path: Some(relative),
                provenance: None,
                yanked: false,
                file: fetched.file,
                files: fetched.files,
            });
        }
        let Some(row) = self.row(request, &identity, version)? else {
            let available: Vec<String> = self
                .rows(request, &identity.registry, &identity.name)?
                .iter()
                .map(|row| row.version.to_string())
                .collect();
            let listed = if available.is_empty() {
                " (it has no versions)".to_string()
            } else {
                format!(" (it has {})", available.join(", "))
            };
            let missing = format!("no {} {version}{listed}", identity.name);
            let why = if self.published {
                format!(
                    "the registry this release goes to has {missing}: publish that release there first"
                )
            } else {
                format!("registry `{}` has {missing}", identity.registry)
            };
            return Err(refuse(
                "unknown-version",
                PACKAGE_FILE,
                None,
                format_args!("{why}"),
            ));
        };
        let locked = self.previous.is_some_and(|lock| {
            lock.packages.iter().any(|package| {
                package.name == identity.name
                    && package.version == version
                    && package.source == LockSource::Registry(identity.registry.clone())
            })
        });
        if row.yanked && !locked && !self.published {
            return Err(refuse(
                "yanked-version",
                PACKAGE_FILE,
                None,
                format_args!(
                    "{} {version} was yanked from `{}`: require a later version, or keep the one already locked",
                    identity.name, identity.registry
                ),
            ));
        }
        let files = self.artifact(request, &identity, &row)?;
        let label = Project::cache_path(&row.tree);
        let file = read_member(request, &files, &label, &identity.name, Some(version))?;
        let index = self.registry(request, &identity.registry)?;
        let provenance = self.registries[index].1.provenance(&row);
        Ok(Member {
            identity,
            version,
            tree: row.tree,
            path: None,
            provenance,
            yanked: row.yanked,
            file,
            files,
        })
    }
}

pub(super) fn resolve(
    request: &CompilerRequest,
    online: &mut Online<'_>,
) -> Result<Resolution, CompilerError> {
    let root = online.root;
    let mut start = Member::needs(root);
    for dependency in &root.dependencies {
        if let Requirement::Path(_) = dependency.requirement {
            let version = online.path(request, &dependency.key)?.file.version;
            start.push((Identity::of("", &dependency.key, version), version));
        }
    }
    let mut needs_of: BTreeMap<Need, Vec<Need>> = BTreeMap::new();
    let selected = select(request, &start, &mut |identity, version| {
        let needs = online
            .requirements(request, identity, version)?
            .map(|file| Member::needs(&file))
            .unwrap_or_default();
        needs_of.insert((identity.clone(), version), needs.clone());
        Ok(needs)
    })?;
    let kept = reachable(request, &start, &selected, &|need| {
        needs_of.get(need).cloned().unwrap_or_default()
    })?;
    request.control().check_modules(kept.len() as u64)?;
    let mut members = Vec::with_capacity(kept.len());
    for (identity, version) in kept {
        request.poll()?;
        members.push(online.member(request, identity, version)?);
    }
    let resolution = Resolution {
        root: root.clone(),
        members,
    };
    check(request, &resolution)?;
    Ok(resolution)
}

/// The build list a lock pins, read from its artifacts alone and checked against the package file.
pub(super) fn from_lock(
    request: &CompilerRequest,
    project: &Project,
    root: &PackageFile,
    lock: &Lock,
) -> Result<Resolution, CompilerError> {
    if lock.root != root.name {
        return Err(stale(format_args!(
            "it locks `{}` and the package is `{}`",
            lock.root, root.name
        )));
    }
    let mut members = Vec::with_capacity(lock.packages.len());
    let mut declared = Vec::with_capacity(lock.packages.len());
    for row in &lock.packages {
        request.poll()?;
        request.work(1)?;
        let member = locked_member(request, project, root, row)?;
        let (native, components) = declared_foreign(request, &member)?;
        check_recorded_facts(row, &member, &native, &components)?;
        declared.push((row.name.clone(), row.version, native));
        members.push(member);
    }
    members.sort_by(|left, right| left.identity.cmp(&right.identity));
    let mut start = Member::needs(root);
    for dependency in &root.dependencies {
        if let Requirement::Path(relative) = &dependency.requirement {
            let version = members
                .iter()
                .find(|member| {
                    member.identity.is_path()
                        && member.identity.name == dependency.key
                        && member.path.as_deref() == Some(relative.as_str())
                })
                .map(|member| member.version);
            let Some(version) = version else {
                return Err(stale(format_args!(
                    "the path dependency `{}` is not locked",
                    dependency.key
                )));
            };
            start.push((Identity::of("", &dependency.key, version), version));
        }
    }
    let nodes: Vec<(Need, Vec<Need>)> = members
        .iter()
        .map(|member| {
            (
                (member.identity.clone(), member.version),
                Member::needs(&member.file),
            )
        })
        .collect();
    if let Some(disagreement) = verify(request, &start, &nodes)? {
        return Err(stale(format_args!("{}", describe(&disagreement))));
    }
    let resolution = Resolution {
        root: root.clone(),
        members,
    };
    check(request, &resolution)?;
    check_recorded_imports(&resolution, lock)?;
    enforce_evidence(
        root.policy,
        declared
            .iter()
            .map(|(name, version, native)| (name.as_str(), *version, native.as_slice())),
    )?;
    Ok(resolution)
}

/// The member a lock row pins, read from the verified tree it names.
fn locked_member(
    request: &CompilerRequest,
    project: &Project,
    root: &PackageFile,
    row: &LockedPackage,
) -> Result<Member, CompilerError> {
    let (identity, fetched, path) = match &row.source {
        LockSource::Path(relative) => {
            let named = root_path(root, &row.name) == Some(relative.as_str());
            let fetched = if named {
                Some(path_member(request, project, relative, &row.name)?)
            } else {
                None
            };
            let Some(fetched) = fetched
                .filter(|fetched| fetched.tree == row.tree && fetched.file.version == row.version)
            else {
                return Err(stale(format_args!(
                    "the path dependency `{}` changed since it was locked",
                    row.name
                )));
            };
            (
                Identity::of("", &row.name, row.version),
                fetched,
                Some(relative.clone()),
            )
        }
        LockSource::Registry(registry) if registry.is_empty() => {
            return Err(stale(format_args!("a registry source has no name")));
        }
        LockSource::Registry(registry) => {
            let (_, files) = store::cached(request, project, &row.tree)?;
            check_provenance(root, registry, row, &store::manifest_digest(&files))?;
            let label = Project::cache_path(&row.tree);
            let file = read_member(request, &files, &label, &row.name, Some(row.version))?;
            (
                Identity::of(registry, &row.name, row.version),
                Fetched {
                    file,
                    tree: row.tree.clone(),
                    files,
                },
                None,
            )
        }
    };
    Ok(Member {
        identity,
        version: row.version,
        tree: fetched.tree,
        path,
        provenance: row.provenance.clone(),
        yanked: row.yanked,
        file: fetched.file,
        files: fetched.files,
    })
}

/// The facts a lock row records that the package's own sources and package file determine are the package's own.
fn check_recorded_facts(
    row: &LockedPackage,
    member: &Member,
    native: &[String],
    components: &[String],
) -> Result<(), CompilerError> {
    let plugins = member
        .file
        .plugin
        .as_ref()
        .map_or_else(Vec::new, PluginDecl::facts);
    let differs = [
        ("native", row.native != native),
        (
            "components",
            row.components != member.components(components),
        ),
        ("plugins", row.plugins != plugins),
    ];
    if let Some((fact, _)) = differs.into_iter().find(|(_, differs)| *differs) {
        return Err(stale(format_args!(
            "the `{fact}` it records for {} {} is not what the package declares",
            row.name, row.version
        )));
    }
    Ok(())
}

/// A locked registry package carries the signatures of the key the root pins for its registry, and they still verify.
fn check_provenance(
    root: &PackageFile,
    registry: &str,
    row: &LockedPackage,
    manifest: &str,
) -> Result<(), CompilerError> {
    let pinned = root
        .registries
        .iter()
        .find(|held| held.name == registry)
        .and_then(|held| held.key.as_deref());
    let recorded = row.provenance.as_ref();
    if pinned != recorded.map(|recorded| recorded.registry.as_str()) {
        return Err(stale(format_args!(
            "the registry key `[registries]` pins for `{registry}` is not the one {} {} was locked under",
            row.name, row.version
        )));
    }
    if let Some(recorded) = recorded {
        let message =
            sign::release_message(&row.name, &row.version.to_string(), &row.tree, manifest);
        if !sign::verify(&recorded.publisher, &message, &recorded.signature) {
            return Err(refuse(
                "signature-invalid",
                LOCK_FILE,
                None,
                format_args!(
                    "the signature the lock records for {} {} does not verify for its tree",
                    row.name, row.version
                ),
            ));
        }
    }
    Ok(())
}

/// `max_evidence`: no package declares a class above the root's bound, judged on the native fact its sources give.
pub(super) fn enforce_evidence<'fact>(
    policy: Policy,
    packages: impl IntoIterator<Item = (&'fact str, Version, &'fact [String])>,
) -> Result<(), CompilerError> {
    let bound = policy.max_evidence();
    for (name, version, native) in packages {
        for fact in native {
            let class = fact.split(' ').next().unwrap_or_default();
            let found = EvidenceClass::parse(class).unwrap_or(EvidenceClass::OpaqueNative);
            if found > bound {
                return Err(refuse(
                    "evidence-exceeds-policy",
                    LOCK_FILE,
                    None,
                    format_args!(
                        "{name} {version} declares `{fact}` and the root's `max_evidence` is `{}`",
                        bound.name()
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn check_recorded_imports(resolution: &Resolution, lock: &Lock) -> Result<(), CompilerError> {
    for row in &lock.packages {
        let recorded = resolution
            .members
            .iter()
            .find(|member| member.identity.name == row.name && member.version == row.version)
            .map(|member| resolution.dependencies(member));
        if recorded.as_ref() != Some(&row.dependencies) {
            return Err(stale(format_args!(
                "the imports it records for {} {} are not the package's own",
                row.name, row.version
            )));
        }
    }
    Ok(())
}

fn describe(disagreement: &Disagreement) -> String {
    match disagreement {
        Disagreement::NotLocked(identity, version) => {
            format!("{} {version} is required but not locked", identity.name)
        }
        Disagreement::Below {
            identity,
            needed,
            locked,
        } => format!(
            "{} {needed} is required but {locked} is locked",
            identity.name
        ),
        Disagreement::Unneeded(identity, version) => {
            format!("it pins {} {version} which nothing requires", identity.name)
        }
    }
}

fn check(request: &CompilerRequest, resolution: &Resolution) -> Result<(), CompilerError> {
    let mut identities: HashMap<(&str, u32), &str> = HashMap::new();
    let mut readings: HashMap<String, &str> = HashMap::new();
    for member in &resolution.members {
        let name = member.identity.name.as_str();
        request.work(1 + name.len() as u64 / 16)?;
        if name == resolution.root.name {
            return Err(refuse(
                "self-dependency",
                PACKAGE_FILE,
                None,
                format_args!("`{name}` is the root package and also one of its own dependencies"),
            ));
        }
        if !member.identity.is_path() {
            check_registry_member(resolution.root.policy, member)?;
        }
        let major = member.identity.major;
        if let Some(other) = identities.insert((name, major), &member.identity.registry) {
            return Err(refuse(
                "package-identity-mismatch",
                PACKAGE_FILE,
                None,
                format_args!(
                    "`{name}` {major} comes from registries `{other}` and `{}`: one name is one package",
                    member.identity.registry
                ),
            ));
        }
        if let Some(other) = readings.insert(confusable_key(name), name)
            && other != name
        {
            return Err(refuse(
                "confusable-name",
                PACKAGE_FILE,
                None,
                format_args!("`{name}` reads like `{other}`: a build holds one of them"),
            ));
        }
    }
    cycle(request, resolution)
}

/// A file of a package tree that is Wizzy source or the package file itself.
fn is_source(path: &str) -> bool {
    path == PACKAGE_FILE
        || path
            .strip_prefix("src/")
            .is_some_and(|name| name.strip_suffix(".wzi").is_some())
}

fn check_registry_member(policy: Policy, member: &Member) -> Result<(), CompilerError> {
    let (name, version) = (&member.identity.name, member.version);
    if policy.requires_signed() && member.provenance.is_none() {
        return Err(refuse(
            "provenance-required",
            PACKAGE_FILE,
            None,
            format_args!(
                "{name} {version} from `{}` has no signature under a pinned registry key and `require_provenance` is `signed`",
                member.identity.registry
            ),
        ));
    }
    if policy.builds_from_source()
        && let Some((path, _)) = member.files.iter().find(|(path, _)| !is_source(path))
    {
        return Err(refuse(
            "prebuilt-artifact",
            PACKAGE_FILE,
            None,
            format_args!(
                "{name} {version} holds `{path}`, which is not Wizzy source, and `build_from_source` is set"
            ),
        ));
    }
    Ok(())
}

fn cycle(request: &CompilerRequest, resolution: &Resolution) -> Result<(), CompilerError> {
    let edges: Vec<Vec<usize>> = resolution
        .members
        .iter()
        .map(|member| {
            resolution
                .edges(&member.file)
                .into_iter()
                .map(|(_, to)| to)
                .collect()
        })
        .collect();
    let mut state = vec![0u8; edges.len()];
    for start in 0..edges.len() {
        let mut stack = vec![(start, 0usize)];
        let mut path = Vec::new();
        while let Some(&(node, next)) = stack.last() {
            request.work(1)?;
            if next == 0 {
                match state[node] {
                    2 => {
                        stack.pop();
                        continue;
                    }
                    1 => {
                        let from = path.iter().position(|held| *held == node).unwrap_or(0);
                        let names: Vec<&str> = path[from..]
                            .iter()
                            .chain(std::iter::once(&node))
                            .map(|index| resolution.members[*index].identity.name.as_str())
                            .collect();
                        return Err(refuse(
                            "dependency-cycle",
                            PACKAGE_FILE,
                            None,
                            format_args!("packages depend on each other: {}", names.join(" -> ")),
                        ));
                    }
                    _ => {
                        state[node] = 1;
                        path.push(node);
                    }
                }
            }
            if let Some(&to) = edges[node].get(next) {
                if let Some(top) = stack.last_mut() {
                    top.1 += 1;
                }
                stack.push((to, 0));
            } else {
                state[node] = 2;
                path.pop();
                stack.pop();
            }
        }
    }
    Ok(())
}
