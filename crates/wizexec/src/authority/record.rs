//! An executable's launch record: the launch `wzi build` computed from the checked source and the execution
//! profile, which the executable enforces and cannot widen ([ADR-0230] item 8).

#[cfg(not(target_family = "wasm"))]
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt;
#[cfg(not(target_family = "wasm"))]
use std::path::{Path, PathBuf};

#[cfg(not(target_family = "wasm"))]
use wizir::code::{BindingSite, ComponentSite, Program};
#[cfg(not(target_family = "wasm"))]
use wizir::foreign::evidence::EvidenceClass;

use crate::execution::{ConfigurationError, ExecutionOptions, ExecutionProfile};
#[cfg(not(target_family = "wasm"))]
use crate::foreign::sources::{LockedComponent, LockedLibrary, Sources};
#[cfg(not(target_family = "wasm"))]
use crate::sha256::sha256;

#[cfg(not(target_family = "wasm"))]
use super::NativeReach;
use super::{Bound, Launch, RootGrant};

pub const MAGIC: [u8; 8] = *b"WIZLNCH\0";
pub const VERSION: u32 = 4;
#[cfg(not(target_family = "wasm"))]
const FOREIGN_VERSION: u32 = 5;
#[cfg(not(target_family = "wasm"))]
const EXECUTABLE_VERSION: u32 = 6;
#[cfg(not(target_family = "wasm"))]
const SIMULATION_EXECUTABLE_VERSION: u32 = 7;
#[cfg(not(target_family = "wasm"))]
mod simulation;
#[cfg(not(target_family = "wasm"))]
pub use simulation::SimulatedWorld;

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum ExecutableDriver {
    #[default]
    Production,
    Simulation {
        world: Box<SimulatedWorld>,
        seed: u64,
    },
}

/// The foreign authority a build or runtime can enforce.
#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ForeignPolicy {
    ComponentsOnly,
    BindingsAndComponents,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LaunchRecord {
    pub launch: Launch,
    pub profile: ExecutionProfile,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum RecordError {
    Malformed {
        offset: usize,
        reason: &'static str,
    },
    Configuration(ConfigurationError),
    /// The plain record cannot open a binding or a component.
    Unrepresentable,
    #[cfg(not(target_family = "wasm"))]
    Image(wizir::image::ImageError),
    #[cfg(not(target_family = "wasm"))]
    Foreign(&'static str),
    #[cfg(not(target_family = "wasm"))]
    World(String),
}

impl fmt::Display for RecordError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed { offset, reason } => {
                write!(
                    formatter,
                    "invalid launch record at byte {offset}: {reason}"
                )
            }
            Self::Configuration(error) => write!(formatter, "{error}"),
            Self::Unrepresentable => formatter.write_str(
                "a launch that opens a native binding or a component has no launch record",
            ),
            #[cfg(not(target_family = "wasm"))]
            Self::Image(error) => write!(formatter, "{error}"),
            #[cfg(not(target_family = "wasm"))]
            Self::Foreign(reason) => write!(formatter, "invalid foreign launch: {reason}"),
            #[cfg(not(target_family = "wasm"))]
            Self::World(reason) => write!(formatter, "invalid simulated launch: {reason}"),
        }
    }
}

impl std::error::Error for RecordError {}

impl LaunchRecord {
    pub fn encode(&self) -> Result<Vec<u8>, RecordError> {
        if self.has_foreign() {
            return Err(RecordError::Unrepresentable);
        }
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&VERSION.to_le_bytes());
        self.write_root(&mut out);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, RecordError> {
        let mut reader = Reader { bytes, at: 0 };
        if reader.version()? != VERSION {
            return Err(reader.error("a launch record version this runtime does not read"));
        }
        let record = reader.root()?;
        reader.end()?;
        Ok(record)
    }

    fn has_foreign(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        if self.launch.components.is_some() {
            return true;
        }
        !self.launch.natives.is_empty() || !self.launch.opens.is_empty()
    }

    fn write_root(&self, out: &mut Vec<u8>) {
        let root = &self.launch.root;
        out.extend_from_slice(&self.profile.max_call_depth().to_le_bytes());
        out.extend_from_slice(&self.profile.max_memory().to_le_bytes());
        put_len(out, root.effects.len());
        for effect in &root.effects {
            put_text(out, effect);
        }
        put_len(out, root.bounds.len());
        for bound in &root.bounds {
            put_text(out, &bound.effect);
            put_text(out, &bound.target);
        }
    }
}

#[cfg(not(target_family = "wasm"))]
#[derive(Debug)]
pub struct VerifiedLaunch<'program> {
    program: &'program Program,
    launch: &'program Launch,
    types: wizir::code::Types,
}

#[cfg(not(target_family = "wasm"))]
impl<'program> VerifiedLaunch<'program> {
    pub fn new(program: &'program Program, launch: &'program Launch) -> Result<Self, RecordError> {
        wizir::image::check_verifier_size(program).map_err(RecordError::Image)?;
        let (_, types) = wizir::verify::verify(program)
            .map_err(wizir::image::ImageError::Unverified)
            .map_err(RecordError::Image)?;
        let matches = |other: Launch| {
            other.root == launch.root
                && other.opens == launch.opens
                && other.natives == launch.natives
        };
        if !matches(Launch::unflagged_for(program)) {
            let root = launch.root();
            let mut grants = root
                .grants()
                .into_iter()
                .map(|(effect, target)| {
                    target.map_or_else(|| effect.to_string(), |target| format!("{effect}:{target}"))
                })
                .collect::<Vec<_>>();
            grants.extend(
                launch
                    .natives
                    .iter()
                    .map(|native| format!("native:{}", native.binding)),
            );
            let allowance = super::Allowance::parse(&grants, true)
                .map_err(|_| RecordError::Foreign("invalid launch grants"))?;
            if !Launch::derive(program, &allowance).is_ok_and(matches) {
                return Err(RecordError::Foreign(
                    "launch grants do not match the verified entry",
                ));
            }
        }
        Ok(Self {
            program,
            launch,
            types,
        })
    }

    pub fn into_parts(self) -> (&'program Program, wizir::code::Types) {
        (self.program, self.types)
    }

    pub fn encode(
        &self,
        profile: ExecutionProfile,
        policy: ForeignPolicy,
    ) -> Result<Vec<u8>, RecordError> {
        let program = self.program;
        let launch = LaunchRecord {
            launch: self.launch.clone(),
            profile,
        };
        let (record, has_sites) = launch.selected_for(program, policy)?;
        if !has_sites {
            return record.encode();
        }
        let declarations =
            wizir::image::encode_declarations(program).map_err(RecordError::Image)?;
        let length = u32::try_from(declarations.len())
            .map_err(|_| RecordError::Foreign("executable declarations exceed u32"))?;
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&EXECUTABLE_VERSION.to_le_bytes());
        out.extend_from_slice(&length.to_le_bytes());
        out.extend_from_slice(&declarations);
        record.write_root(&mut out);
        record.write_foreign(&mut out)?;
        Ok(out)
    }

    pub fn encode_with_driver(
        &self,
        profile: ExecutionProfile,
        policy: ForeignPolicy,
        driver: &ExecutableDriver,
    ) -> Result<Vec<u8>, RecordError> {
        let base = self.encode(profile, policy)?;
        let ExecutableDriver::Simulation { world, seed } = driver else {
            return Ok(base);
        };
        if !world.matches_launch(*seed, profile) {
            return Err(RecordError::World(
                "simulation seed or execution profile differs from its snapshot".to_string(),
            ));
        }
        let world = simulation::encode(world)?;
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&SIMULATION_EXECUTABLE_VERSION.to_le_bytes());
        put_len(&mut out, base.len());
        out.extend_from_slice(&base);
        out.extend_from_slice(&seed.to_le_bytes());
        put_len(&mut out, world.len());
        out.extend_from_slice(&world);
        Ok(out)
    }
}

#[cfg(not(target_family = "wasm"))]
impl LaunchRecord {
    /// Makes a record from a launch already authorized against checked source. The image identifies
    /// the exact program the launch may start; it supplies no grants.
    pub fn encode_for_image(
        &self,
        image: &[u8],
        policy: ForeignPolicy,
    ) -> Result<Vec<u8>, RecordError> {
        if !self.has_foreign() {
            return self.encode();
        }
        let program = wizir::image::decode(image).map_err(RecordError::Image)?;
        let (record, _) = self.clone().selected_for(&program, policy)?;
        if !record.has_foreign() {
            return record.encode();
        }
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&FOREIGN_VERSION.to_le_bytes());
        out.extend_from_slice(&sha256(image));
        record.write_root(&mut out);
        record.write_foreign(&mut out)?;
        Ok(out)
    }

    pub fn decode_executable(
        bytes: &[u8],
        policy: ForeignPolicy,
        trusted_root: impl FnOnce() -> Option<PathBuf>,
    ) -> Result<(Self, wizir::image::Declarations), RecordError> {
        let mut reader = Reader { bytes, at: 0 };
        match reader.version()? {
            VERSION => {
                let record = reader.root()?;
                reader.end()?;
                Ok((record, wizir::image::Declarations::default()))
            }
            EXECUTABLE_VERSION => {
                let declarations = wizir::image::decode_declarations(reader.blob()?)
                    .map_err(RecordError::Image)?;
                let mut record = reader.root()?;
                let root = trusted_root().ok_or(RecordError::Foreign(
                    "cannot locate the executable directory",
                ))?;
                reader.foreign(&mut record.launch, &root)?;
                reader.end()?;
                let selected = ForeignSites::from_sites(
                    &record.launch,
                    &declarations.modules,
                    &declarations.bindings,
                    &declarations.components,
                )?;
                if selected.libraries.is_empty() && selected.components.is_empty() {
                    return Err(
                        reader.error("an empty executable descriptor must use the plain format")
                    );
                }
                selected.validate(&record.launch, policy)?;
                Ok((record, declarations))
            }
            _ => Err(reader.error("a launch record version this runtime does not read")),
        }
    }

    pub fn decode_executable_with_driver(
        bytes: &[u8],
        policy: ForeignPolicy,
        trusted_root: impl FnOnce() -> Option<PathBuf>,
    ) -> Result<(Self, wizir::image::Declarations, ExecutableDriver), RecordError> {
        if bytes.get(MAGIC.len()..MAGIC.len() + 4)
            != Some(SIMULATION_EXECUTABLE_VERSION.to_le_bytes().as_slice())
        {
            let (record, declarations) = Self::decode_executable(bytes, policy, trusted_root)?;
            return Ok((record, declarations, ExecutableDriver::Production));
        }
        let mut reader = Reader { bytes, at: 0 };
        if reader.version()? != SIMULATION_EXECUTABLE_VERSION {
            return Err(reader.error("a launch record version this runtime does not read"));
        }
        let base = reader.blob()?;
        let seed = reader.u64()?;
        let world = reader.blob()?;
        reader.end()?;
        if base.get(MAGIC.len()..MAGIC.len() + 4)
            == Some(SIMULATION_EXECUTABLE_VERSION.to_le_bytes().as_slice())
        {
            return Err(reader.error("nested simulated launches are not allowed"));
        }
        let (record, declarations) = Self::decode_executable(base, policy, trusted_root)?;
        let world = simulation::decode(world, seed, record.profile)?;
        Ok((
            record,
            declarations,
            ExecutableDriver::Simulation {
                world: Box::new(world),
                seed,
            },
        ))
    }

    fn selected_for(
        self,
        program: &Program,
        policy: ForeignPolicy,
    ) -> Result<(Self, bool), RecordError> {
        let mut record = self;
        record.launch.natives.sort();
        let selected = ForeignSites::new(&record.launch, program)?;
        let has_sites = !selected.libraries.is_empty() || !selected.components.is_empty();
        if let Some(sources) = &mut record.launch.components {
            sources
                .libraries
                .retain(|row| selected.libraries.contains(row.library.as_str()));
            sources.components.retain(|row| selected.includes(row));
            sources
                .libraries
                .sort_by(|a, b| library_key(a).cmp(&library_key(b)));
            sources
                .components
                .sort_by(|a, b| component_key(a).cmp(&component_key(b)));
            if sources.libraries.is_empty() && sources.components.is_empty() {
                record.launch.components = None;
            }
        }
        selected.validate(&record.launch, policy)?;
        Ok((record, has_sites))
    }

    /// Reads the launch for this embedded image. The caller supplies an absolute, trusted artifact
    /// directory and checks file confinement and the locked digests before opening any artifact.
    pub fn decode_for_image(
        bytes: &[u8],
        image: &[u8],
        trusted_root: &Path,
        policy: ForeignPolicy,
    ) -> Result<Self, RecordError> {
        let mut reader = Reader { bytes, at: 0 };
        match reader.version()? {
            VERSION => {
                let record = reader.root()?;
                reader.end()?;
                return Ok(record);
            }
            FOREIGN_VERSION => {}
            _ => return Err(reader.error("a launch record version this runtime does not read")),
        }
        if reader.take::<32>()? != sha256(image) {
            return Err(reader.error("the launch record names a different image"));
        }
        let mut record = reader.root()?;
        reader.foreign(&mut record.launch, trusted_root)?;
        reader.end()?;
        if !record.has_foreign() {
            return Err(reader.error("an empty foreign record must use the plain format"));
        }
        let program = wizir::image::decode(image).map_err(RecordError::Image)?;
        let selected = ForeignSites::new(&record.launch, &program)?;
        selected.validate(&record.launch, policy)?;
        Ok(record)
    }

    fn write_foreign(&self, out: &mut Vec<u8>) -> Result<(), RecordError> {
        let launch = &self.launch;
        put_len(out, launch.natives.len());
        for reach in &launch.natives {
            put_text(out, &reach.binding);
            out.push(match reach.class {
                EvidenceClass::TrustedNative => 1,
                EvidenceClass::OpaqueNative => 2,
                _ => return Err(RecordError::Foreign("a native reach needs native evidence")),
            });
        }
        put_len(out, launch.opens.len());
        for &(module, item) in &launch.opens {
            out.extend_from_slice(&module.to_le_bytes());
            out.extend_from_slice(&item.to_le_bytes());
        }
        let sources = launch.components.as_ref();
        let components = sources.map_or(&[][..], |sources| sources.components.as_slice());
        let libraries = sources.map_or(&[][..], |sources| sources.libraries.as_slice());
        put_len(out, components.len());
        for row in components {
            put_text(out, &row.package);
            out.extend_from_slice(&row.major.to_le_bytes());
            put_text(out, &row.artifact);
            out.extend_from_slice(&row.sha256);
            put_text(out, &path_text(&row.path)?);
        }
        put_len(out, libraries.len());
        for row in libraries {
            put_text(out, &row.library);
            put_text(out, &row.triple);
            out.extend_from_slice(&row.sha256);
            put_text(out, &path_text(&row.path)?);
        }
        Ok(())
    }
}

#[cfg(not(target_family = "wasm"))]
struct ForeignSites<'program> {
    libraries: BTreeSet<&'program str>,
    components: BTreeMap<&'program str, BTreeSet<&'program str>>,
}

#[cfg(not(target_family = "wasm"))]
impl<'program> ForeignSites<'program> {
    fn new(launch: &Launch, program: &'program Program) -> Result<Self, RecordError> {
        let root = &launch.root;
        let reached = wizir::reach::reach(program, wizir::reach::Entry::Main);
        if !root
            .effects
            .iter()
            .map(String::as_str)
            .eq(reached.effects.iter().copied())
            || !root.effects.windows(2).all(|pair| pair[0] < pair[1])
            || !root.bounds.windows(2).all(|pair| pair[0] < pair[1])
            || root
                .bounds
                .iter()
                .any(|bound| root.effects.binary_search(&bound.effect).is_err())
        {
            return Err(RecordError::Foreign(
                "root grants are not the effects the image's code reaches",
            ));
        }
        Self::from_sites(
            launch,
            &program.world.modules,
            &program.bindings,
            &program.components,
        )
    }

    fn from_sites(
        launch: &Launch,
        modules: &'program [String],
        bindings: &'program [BindingSite],
        declared_components: &'program [ComponentSite],
    ) -> Result<Self, RecordError> {
        let mut sites = BTreeSet::new();
        let mut reaches = BTreeSet::new();
        let mut libraries = BTreeSet::new();
        for site in bindings {
            let key = (site.module.0, site.item);
            if launch.opens.contains(&key) {
                if !sites.insert(key) {
                    return Err(RecordError::Foreign("an open binding site is ambiguous"));
                }
                let binding = &site.binding;
                if !matches!(
                    binding.class,
                    EvidenceClass::TrustedNative | EvidenceClass::OpaqueNative
                ) {
                    return Err(RecordError::Foreign(
                        "an open binding needs native evidence",
                    ));
                }
                libraries.insert(binding.library.as_str());
                let module = modules
                    .get(site.module.0 as usize)
                    .ok_or(RecordError::Foreign("a binding names an absent module"))?;
                reaches.insert(NativeReach {
                    binding: format!("{module}.{}", binding.name),
                    class: binding.class,
                });
            }
        }
        if sites != launch.opens {
            return Err(RecordError::Foreign(
                "an open binding site is absent from the image",
            ));
        }
        if !launch.natives.windows(2).all(|pair| pair[0] < pair[1])
            || !launch.natives.iter().all(|reach| reaches.contains(reach))
        {
            return Err(RecordError::Foreign(
                "native reaches do not match open bindings",
            ));
        }
        let mut components = BTreeMap::<_, BTreeSet<_>>::new();
        for site in declared_components {
            let module = modules
                .get(site.module.0 as usize)
                .ok_or(RecordError::Foreign("a component names an absent module"))?;
            let package = wizir::run_world::owner_of(module);
            components
                .entry(package)
                .or_default()
                .insert(site.declaration.artifact.as_str());
        }
        Ok(Self {
            libraries,
            components,
        })
    }

    fn names(&self, label: &str, artifact: &str) -> bool {
        self.components
            .get(label)
            .is_some_and(|artifacts| artifacts.contains(artifact))
    }

    fn includes(&self, row: &LockedComponent) -> bool {
        self.names(&row.package, &row.artifact)
            || self.names(&format!("{}@{}", row.package, row.major), &row.artifact)
    }

    fn validate(&self, launch: &Launch, policy: ForeignPolicy) -> Result<(), RecordError> {
        let sources = launch.components.as_ref();
        let components = sources.map_or(&[][..], |sources| sources.components.as_slice());
        let libraries = sources.map_or(&[][..], |sources| sources.libraries.as_slice());
        if policy == ForeignPolicy::ComponentsOnly
            && (!launch.opens.is_empty() || !launch.natives.is_empty() || !libraries.is_empty())
        {
            return Err(RecordError::Foreign(
                "this runtime cannot open a native binding",
            ));
        }
        if !libraries
            .windows(2)
            .all(|pair| library_key(&pair[0]) < library_key(&pair[1]))
        {
            return Err(RecordError::Foreign(
                "locked libraries are not in canonical order",
            ));
        }
        let named: BTreeSet<_> = libraries.iter().map(|row| row.library.as_str()).collect();
        if self.libraries != named {
            return Err(RecordError::Foreign(
                "locked libraries do not match open bindings",
            ));
        }
        if !components
            .windows(2)
            .all(|pair| component_key(&pair[0]) < component_key(&pair[1]))
            || !components
                .iter()
                .all(|row| self.includes(row) && portable_path(&row.artifact))
        {
            return Err(RecordError::Foreign(
                "locked components do not match image declarations",
            ));
        }
        let mut unqualified = BTreeSet::new();
        for row in components {
            if self.names(&row.package, &row.artifact)
                && !unqualified.insert((&row.package, &row.artifact))
            {
                return Err(RecordError::Foreign(
                    "a component artifact has an ambiguous lock",
                ));
            }
        }
        Ok(())
    }
}

#[cfg(not(target_family = "wasm"))]
fn component_key(row: &LockedComponent) -> (&str, u32, &str) {
    (&row.package, row.major, &row.artifact)
}

#[cfg(not(target_family = "wasm"))]
fn library_key(row: &LockedLibrary) -> (&str, &str) {
    (&row.library, &row.triple)
}

#[cfg(not(target_family = "wasm"))]
fn path_text(path: &Path) -> Result<String, RecordError> {
    let text = path
        .to_str()
        .ok_or(RecordError::Foreign("an artifact path is not UTF-8"))?;
    #[cfg(windows)]
    let text = text.replace('\\', "/");
    #[cfg(windows)]
    let text = text.as_str();
    if !portable_path(text) {
        return Err(RecordError::Foreign(
            "an artifact path is not portable and relative",
        ));
    }
    Ok(text.to_string())
}

#[cfg(not(target_family = "wasm"))]
fn portable_path(path: &str) -> bool {
    path.split('/').all(|part| {
        !part.is_empty()
            && !part.ends_with(['.', ' '])
            && !part
                .chars()
                .any(|ch| ch.is_control() || "\\:*?\"<>|".contains(ch))
            && !crate::runtime::files::is_device_name(part)
    })
}

fn put_len(out: &mut Vec<u8>, len: usize) {
    out.extend_from_slice(&(len as u32).to_le_bytes());
}

fn put_text(out: &mut Vec<u8>, text: &str) {
    put_len(out, text.len());
    out.extend_from_slice(text.as_bytes());
}

struct Reader<'bytes> {
    bytes: &'bytes [u8],
    at: usize,
}

impl Reader<'_> {
    fn error(&self, reason: &'static str) -> RecordError {
        RecordError::Malformed {
            offset: self.at,
            reason,
        }
    }

    fn take<const N: usize>(&mut self) -> Result<[u8; N], RecordError> {
        let taken = self
            .bytes
            .get(self.at..)
            .and_then(|rest| rest.first_chunk::<N>())
            .copied()
            .ok_or_else(|| self.error("the record ends inside a field"))?;
        self.at += N;
        Ok(taken)
    }

    fn u32(&mut self) -> Result<u32, RecordError> {
        self.take().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Result<u64, RecordError> {
        self.take().map(u64::from_le_bytes)
    }

    fn version(&mut self) -> Result<u32, RecordError> {
        if self.take::<8>()? != MAGIC {
            return Err(self.error("not a launch record"));
        }
        self.u32()
    }

    fn root(&mut self) -> Result<LaunchRecord, RecordError> {
        let profile = ExecutionOptions {
            max_call_depth: self.u32()?,
            max_memory: self.u64()?,
        }
        .validate()
        .map_err(RecordError::Configuration)?;
        let count = self.count(4)?;
        let mut effects = Vec::with_capacity(count);
        for _ in 0..count {
            effects.push(self.text()?);
        }
        let count = self.count(8)?;
        let mut bounds = Vec::with_capacity(count);
        for _ in 0..count {
            bounds.push(Bound {
                effect: self.text()?,
                target: self.text()?,
            });
        }
        Ok(LaunchRecord {
            launch: Launch::new(RootGrant::new(effects, bounds), Vec::new(), BTreeSet::new()),
            profile,
        })
    }

    fn end(&self) -> Result<(), RecordError> {
        if self.at != self.bytes.len() {
            return Err(self.error("bytes after the launch record"));
        }
        Ok(())
    }

    /// Refuse a count whose entries cannot fit inside the record.
    fn count(&mut self, minimum: usize) -> Result<usize, RecordError> {
        let count = self.u32()? as usize;
        if count.saturating_mul(minimum) > self.bytes.len() - self.at {
            return Err(self.error("a count past the end of the record"));
        }
        Ok(count)
    }

    fn text(&mut self) -> Result<String, RecordError> {
        let len = self.u32()? as usize;
        let text = self
            .bytes
            .get(self.at..)
            .and_then(|rest| rest.get(..len))
            .ok_or_else(|| self.error("a name past the end of the record"))?;
        let text = std::str::from_utf8(text).map_err(|_| self.error("a name that is not UTF-8"))?;
        self.at += len;
        Ok(text.to_string())
    }
}

#[cfg(not(target_family = "wasm"))]
impl<'bytes> Reader<'bytes> {
    fn blob(&mut self) -> Result<&'bytes [u8], RecordError> {
        let len = self.u32()? as usize;
        let bytes = self
            .bytes
            .get(self.at..)
            .and_then(|rest| rest.get(..len))
            .ok_or_else(|| self.error("declarations past the end of the record"))?;
        self.at += len;
        Ok(bytes)
    }
}

#[cfg(not(target_family = "wasm"))]
impl Reader<'_> {
    fn foreign(&mut self, launch: &mut Launch, trusted_root: &Path) -> Result<(), RecordError> {
        let count = self.count(5)?;
        for _ in 0..count {
            let binding = self.text()?;
            let class = match self.take::<1>()?[0] {
                1 => EvidenceClass::TrustedNative,
                2 => EvidenceClass::OpaqueNative,
                _ => return Err(self.error("an unknown native evidence class")),
            };
            launch.natives.push(NativeReach { binding, class });
        }
        let count = self.count(8)?;
        for _ in 0..count {
            let site = (self.u32()?, self.u32()?);
            if launch.opens.last().is_some_and(|&last| last >= site) {
                return Err(self.error("open binding sites are not in canonical order"));
            }
            launch.opens.insert(site);
        }
        let count = self.count(48)?;
        let mut components = Vec::with_capacity(count);
        for _ in 0..count {
            components.push(LockedComponent {
                package: self.text()?,
                major: self.u32()?,
                artifact: self.text()?,
                sha256: self.take()?,
                path: self.path()?,
            });
        }
        let count = self.count(44)?;
        let mut libraries = Vec::with_capacity(count);
        for _ in 0..count {
            libraries.push(LockedLibrary {
                library: self.text()?,
                triple: self.text()?,
                sha256: self.take()?,
                path: self.path()?,
            });
        }
        if !components.is_empty() || !libraries.is_empty() {
            if !trusted_root.is_absolute() {
                return Err(RecordError::Foreign(
                    "the artifact directory must be absolute",
                ));
            }
            launch.components = Some(Sources {
                root: trusted_root.to_path_buf(),
                components,
                libraries,
            });
        }
        Ok(())
    }

    fn path(&mut self) -> Result<PathBuf, RecordError> {
        let path = self.text()?;
        if !portable_path(&path) {
            return Err(self.error("an artifact path is not portable and relative"));
        }
        Ok(path.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain() -> LaunchRecord {
        LaunchRecord {
            launch: Launch::new(
                RootGrant::new(vec!["io".into()], Vec::new()),
                Vec::new(),
                BTreeSet::new(),
            ),
            profile: ExecutionOptions {
                max_call_depth: 42,
                max_memory: 8192,
            }
            .validate()
            .unwrap(),
        }
    }

    #[test]
    fn a_plain_record_persists_both_limits_and_refuses_an_obsolete_profile() {
        let record = plain();
        let bytes =
            b"WIZLNCH\0\x04\0\0\0\x2a\0\0\0\0\x20\0\0\0\0\0\0\x01\0\0\0\x02\0\0\0io\0\0\0\0";
        assert_eq!(record.encode().unwrap(), bytes);
        assert_eq!(LaunchRecord::decode(bytes).unwrap(), record);
        let mut obsolete = bytes.to_vec();
        obsolete[8] = 1;
        assert!(LaunchRecord::decode(&obsolete).is_err());
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn simulated_executable_records_preserve_binary_inputs_and_refuse_malformed_worlds() {
        use crate::runtime::{RuntimeDriver, ScheduleStrategy, SimulationDriver};

        let record = plain();
        let mut driver = SimulationDriver::with_profile(17, record.profile);
        driver.strategy = ScheduleStrategy::Fifo;
        driver.roots.insert("/".to_string());
        driver.roots.insert("/devices".to_string());
        driver.files.insert("/bytes".to_string(), vec![0, 255, 13]);
        driver.others.insert("/devices/device".to_string());
        driver.stdin = [0, 255, 10].into_iter().collect();
        driver.args.push("source-side argv".to_string());
        let world = SimulatedWorld::from_driver(&driver, 17, record.profile).unwrap();
        let encoded_world = simulation::encode(&world).unwrap();
        let base = record.encode().unwrap();
        let mut bytes = MAGIC.to_vec();
        bytes.extend_from_slice(&SIMULATION_EXECUTABLE_VERSION.to_le_bytes());
        put_len(&mut bytes, base.len());
        bytes.extend_from_slice(&base);
        bytes.extend_from_slice(&17u64.to_le_bytes());
        put_len(&mut bytes, encoded_world.len());
        bytes.extend_from_slice(&encoded_world);

        let (decoded, declarations, decoded_driver) = LaunchRecord::decode_executable_with_driver(
            &bytes,
            ForeignPolicy::BindingsAndComponents,
            || None,
        )
        .unwrap();
        assert_eq!(decoded, record);
        assert!(declarations.modules.is_empty());
        assert!(declarations.bindings.is_empty());
        assert!(declarations.components.is_empty());
        assert_eq!(
            decoded_driver,
            ExecutableDriver::Simulation {
                world: Box::new(world.clone()),
                seed: 17
            }
        );
        let restored = world.driver(vec!["/actual/program".into()]);
        assert_eq!(restored.files["/bytes"].as_slice(), &[0, 255, 13]);
        assert_eq!(
            restored.stdin.into_iter().collect::<Vec<_>>(),
            vec![0, 255, 10]
        );
        assert_eq!(restored.args, vec!["/actual/program".to_string()]);
        assert!(restored.others.contains("/devices/device"));
        assert!(restored.roots.contains("/devices"));
        assert!(SimulatedWorld::from_driver(&driver, 18, record.profile).is_err());
        let other_profile = ExecutionOptions {
            max_call_depth: 43,
            max_memory: 8192,
        }
        .validate()
        .unwrap();
        assert!(SimulatedWorld::from_driver(&driver, 17, other_profile).is_err());
        RuntimeDriver::stdout(&mut driver, b"partial output").unwrap();
        assert!(SimulatedWorld::from_driver(&driver, 17, record.profile).is_err());

        let mut conflicting = SimulationDriver::with_profile(17, record.profile);
        conflicting.strategy = ScheduleStrategy::Fifo;
        conflicting.roots.insert("/".to_string());
        conflicting.files.insert("/node".to_string(), vec![1]);
        conflicting.others.insert("/node/child".to_string());
        assert!(SimulatedWorld::from_driver(&conflicting, 17, record.profile).is_err());
        conflicting.files.remove("/node");
        conflicting.others.remove("/node/child");
        conflicting.others.insert("/node".to_string());
        conflicting.files.insert("/node/child".to_string(), vec![1]);
        assert!(SimulatedWorld::from_driver(&conflicting, 17, record.profile).is_err());

        bytes.pop();
        assert!(
            LaunchRecord::decode_executable_with_driver(
                &bytes,
                ForeignPolicy::BindingsAndComponents,
                || None,
            )
            .is_err()
        );

        let entry_end = 4 + 4 + "/bytes".len() + 4 + 3;
        let mut duplicate = 2u32.to_le_bytes().to_vec();
        duplicate.extend_from_slice(&encoded_world[4..entry_end]);
        duplicate.extend_from_slice(&encoded_world[4..entry_end]);
        duplicate.extend_from_slice(&encoded_world[entry_end..]);
        assert!(simulation::decode(&duplicate, 17, record.profile).is_err());
    }

    #[cfg(not(target_family = "wasm"))]
    fn foreign_image() -> (Vec<u8>, u32) {
        use std::sync::Arc;
        use wizir::code::{BindingSite, ComponentSite};
        use wizir::foreign::binding::{Affinity, Binding};
        use wizir::foreign::declaration::Declaration;
        use wizir::ids::ModuleId;
        use wizir::language;
        use wizir::run_world::Locations;

        let mut program = Program::default();
        let module = ModuleId(language::std_modules() as u32);
        program.world.modules = std::iter::once("std")
            .chain(language::host_modules().iter().copied())
            .chain(["main"])
            .map(str::to_string)
            .collect();
        program.locations = Locations::from_parts(vec![("main.wzi".into(), String::new())]);
        let (structs, enums) = wizir::types::catalogue::world(&mut program.types);
        program.world.structs = structs;
        program.world.enums = enums;
        program.bindings.push(BindingSite {
            module,
            item: 0,
            binding: Arc::new(Binding {
                name: "bridge".into(),
                library: "bridge".into(),
                class: EvidenceClass::TrustedNative,
                affinity: Affinity::Loader,
                twin: None,
                resources: Vec::new(),
                functions: Vec::new(),
            }),
        });
        for (item, artifact) in [(1, "first.wasm"), (2, "second.wasm")] {
            program.components.push(ComponentSite {
                module,
                item,
                declaration: Arc::new(Declaration {
                    name: format!("component_{item}"),
                    artifact: artifact.into(),
                    world: "world".into(),
                    imports: Vec::new(),
                    functions: Vec::new(),
                    resources: Vec::new(),
                }),
            });
        }
        (wizir::image::encode(&program).unwrap(), module.0)
    }

    #[cfg(not(target_family = "wasm"))]
    fn locked_component(artifact: &str) -> LockedComponent {
        LockedComponent {
            package: String::new(),
            major: 0,
            artifact: artifact.into(),
            sha256: [7; 32],
            path: PathBuf::from("artifacts").join(artifact),
        }
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn foreign_records_are_bound_to_the_image_and_confined_to_the_launcher_directory() {
        let (image, module) = foreign_image();
        let root = std::env::temp_dir().join("the-launcher-directory");
        let mut record = plain();
        record.launch.root.effects.clear();
        record.launch.components = Some(Sources {
            root: std::env::temp_dir().join("the-checked-source-root"),
            components: ["second.wasm", "unused.wasm", "first.wasm"]
                .into_iter()
                .map(locked_component)
                .collect(),
            libraries: vec![LockedLibrary {
                library: "bridge".into(),
                triple: "x86_64-linux".into(),
                sha256: [11; 32],
                path: "artifacts/libbridge.so".into(),
            }],
        });
        record.launch.opens.insert((module, 0));
        record.launch.natives.push(NativeReach {
            binding: "main.bridge".into(),
            class: EvidenceClass::TrustedNative,
        });

        let native = ForeignPolicy::BindingsAndComponents;
        let component = ForeignPolicy::ComponentsOnly;
        let bytes = record.encode_for_image(&image, native).unwrap();
        assert_eq!(record.encode(), Err(RecordError::Unrepresentable));
        assert!(LaunchRecord::decode(&bytes).is_err());
        assert!(
            !bytes
                .windows(23)
                .any(|part| part == b"the-checked-source-root")
        );
        let original = LaunchRecord::decode_for_image(&bytes, &image, &root, native).unwrap();
        let mut reversed = record.clone();
        reversed
            .launch
            .components
            .as_mut()
            .unwrap()
            .components
            .reverse();
        assert_eq!(reversed.encode_for_image(&image, native).unwrap(), bytes);
        assert_eq!(original.launch.opens, record.launch.opens);
        assert_eq!(original.launch.natives(), record.launch.natives());
        let sources = original.launch.components().unwrap();
        assert_eq!(sources.root, root);
        assert_eq!(
            sources.components,
            [
                locked_component("first.wasm"),
                locked_component("second.wasm")
            ]
        );
        assert_eq!(sources.libraries[0].sha256, [11; 32]);

        let mut other_image = image.clone();
        other_image.push(0);
        assert!(LaunchRecord::decode_for_image(&bytes, &other_image, &root, native).is_err());
        assert!(LaunchRecord::decode_for_image(&bytes, &image, Path::new("."), native).is_err());
        assert!(LaunchRecord::decode_for_image(&bytes, &image, &root, component).is_err());
        assert!(record.encode_for_image(&image, component).is_err());
        let mut wrong_class = record.clone();
        wrong_class.launch.natives[0].class = EvidenceClass::OpaqueNative;
        assert!(wrong_class.encode_for_image(&image, native).is_err());

        let mut noncanonical = original.clone();
        noncanonical
            .launch
            .components
            .as_mut()
            .unwrap()
            .components
            .reverse();
        let mut out_of_order = bytes[..MAGIC.len() + 4 + 32].to_vec();
        noncanonical.write_root(&mut out_of_order);
        noncanonical.write_foreign(&mut out_of_order).unwrap();
        assert!(LaunchRecord::decode_for_image(&out_of_order, &image, &root, native).is_err());

        let mut escaped = bytes.clone();
        let path = b"artifacts/first.wasm";
        let at = escaped
            .windows(path.len())
            .position(|part| part == path)
            .unwrap();
        escaped[at..at + 3].copy_from_slice(b"../");
        assert!(LaunchRecord::decode_for_image(&escaped, &image, &root, native).is_err());
        record.launch.opens.insert((module, 3));
        assert!(record.encode_for_image(&image, native).is_err());
        record.launch.opens.clear();
        record.launch.natives.clear();
        let without_native = record.encode_for_image(&image, component).unwrap();
        let launch =
            LaunchRecord::decode_for_image(&without_native, &image, &root, component).unwrap();
        assert!(launch.launch.components().unwrap().libraries.is_empty());
    }
}
