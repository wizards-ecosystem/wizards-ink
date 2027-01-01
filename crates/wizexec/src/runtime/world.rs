use std::collections::{BTreeMap, BTreeSet};
#[cfg(feature = "serde")]
use std::fmt;

use super::{Recording, SimulationDriver};
use crate::execution::ExecutionProfile;

#[derive(Clone, PartialEq, Eq, Default, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(default, deny_unknown_fields, rename_all = "camelCase")
)]
pub struct SimulationWorld {
    #[cfg_attr(feature = "serde", serde(deserialize_with = "unique_text_map"))]
    pub files: BTreeMap<String, String>,
    #[cfg_attr(feature = "serde", serde(deserialize_with = "unique_directories"))]
    pub directories: BTreeSet<String>,
    #[cfg_attr(feature = "serde", serde(deserialize_with = "unique_text_map"))]
    pub links: BTreeMap<String, String>,
    /// Files whose permissions refuse a write.
    #[cfg_attr(feature = "serde", serde(deserialize_with = "unique_directories"))]
    pub read_only: BTreeSet<String>,
    #[cfg_attr(feature = "serde", serde(deserialize_with = "unique_directories"))]
    pub roots: BTreeSet<String>,
    /// The standard streams that answer as a terminal.
    #[cfg_attr(feature = "serde", serde(deserialize_with = "unique_streams"))]
    pub terminals: BTreeSet<super::host::Stream>,
    pub stdin: Vec<String>,
    #[cfg_attr(feature = "serde", serde(deserialize_with = "unique_text_map"))]
    pub env: BTreeMap<String, String>,
    pub args: Vec<String>,
    pub processes: Vec<super::ScriptedProcess>,
    pub network: super::ScriptedNetwork,
    pub now_ms: i64,
    /// Signals the host sends, each when virtual time reaches its first field.
    pub signals: Vec<(i64, super::host::HostSignal)>,
}

impl SimulationWorld {
    #[cfg(feature = "serde")]
    pub fn from_json(text: &str) -> Result<Self, String> {
        let world: Self = serde_json::from_str(text).map_err(|error| error.to_string())?;
        world.validate()
    }

    pub fn validate(self) -> Result<Self, String> {
        self.validate_owned().map_err(WorldError::message)
    }

    pub fn validate_borrowed(&self) -> Result<(), String> {
        self.validate_entries().map_err(WorldError::message)
    }

    pub fn driver(&self, seed: u64, profile: ExecutionProfile) -> SimulationDriver {
        let mut driver = SimulationDriver::with_profile(seed, profile);
        self.populate(&mut driver);
        driver
    }

    pub fn replay(&self, recording: Recording) -> SimulationDriver {
        let mut driver = SimulationDriver::replay(recording);
        self.populate(&mut driver);
        driver
    }

    pub fn validate_owned(self) -> Result<Self, WorldError> {
        self.validate_entries()?;
        let mut files = BTreeMap::new();
        for (path, contents) in self.files {
            files.insert(normalized_path(path)?, contents);
        }
        let mut directories = BTreeSet::new();
        for path in self.directories {
            directories.insert(normalized_path(path)?);
        }
        let mut links = BTreeMap::new();
        for (path, target) in self.links {
            links.insert(normalized_path(path)?, target);
        }
        let mut read_only = BTreeSet::new();
        for path in self.read_only {
            read_only.insert(normalized_path(path)?);
        }
        let mut roots = BTreeSet::new();
        for path in self.roots {
            roots.insert(normalized_path(path)?);
        }
        Ok(Self {
            files,
            directories,
            links,
            read_only,
            roots,
            ..self
        })
    }

    #[expect(clippy::too_many_lines, reason = "one check per world field")]
    fn validate_entries(&self) -> Result<(), WorldError> {
        for path in self.files.keys() {
            let normalized = PathView::checked(path)?;
            if normalized.bytes().eq(b"/".iter().copied()) {
                return Err(WorldError::Invalid(
                    "simulated root `/` is a directory".to_string(),
                ));
            }
            if self
                .files
                .range::<str, _>((
                    std::ops::Bound::Unbounded,
                    std::ops::Bound::Excluded(path.as_str()),
                ))
                .any(|(previous, _)| normalized.equals(PathView::new(previous)))
            {
                return Err(WorldError::Invalid(format!(
                    "duplicate simulated file path `{}`",
                    normalized.display()?
                )));
            }
        }
        for path in &self.directories {
            let normalized = PathView::checked(path)?;
            if self
                .directories
                .range::<str, _>((
                    std::ops::Bound::Unbounded,
                    std::ops::Bound::Excluded(path.as_str()),
                ))
                .any(|previous| normalized.equals(PathView::new(previous)))
            {
                return Err(WorldError::Invalid(format!(
                    "duplicate simulated directory path `{}`",
                    normalized.display()?
                )));
            }
        }
        let mut invalid_file: Option<(PathView<'_>, bool)> = None;
        for file in self.files.keys() {
            let file = PathView::new(file);
            let directory = self
                .directories
                .iter()
                .any(|path| file.equals(PathView::new(path)));
            let contains_path = self
                .files
                .keys()
                .chain(self.directories.iter())
                .any(|path| PathView::new(path).child_of(file));
            if (directory || contains_path)
                && invalid_file
                    .is_none_or(|(previous, _)| file.bytes().cmp(previous.bytes()).is_lt())
            {
                invalid_file = Some((file, directory));
            }
        }
        if let Some((file, is_directory)) = invalid_file {
            let file = file.display()?;
            return Err(WorldError::Invalid(if is_directory {
                format!("simulated path `{file}` is both a file and a directory")
            } else {
                format!("simulated file `{file}` contains another path")
            }));
        }
        for (link, target) in &self.links {
            let normalized = PathView::checked(link)?;
            if target.is_empty() || target.contains('\0') {
                return Err(WorldError::Invalid(format!(
                    "simulated link `{}` needs a nonempty target without NUL",
                    normalized.display()?
                )));
            }
            let taken = self
                .files
                .keys()
                .chain(self.directories.iter())
                .any(|path| normalized.equals(PathView::new(path)));
            if taken {
                return Err(WorldError::Invalid(format!(
                    "simulated link `{}` is also a file or directory",
                    normalized.display()?
                )));
            }
        }
        for path in &self.read_only {
            let normalized = PathView::checked(path)?;
            if !self
                .files
                .keys()
                .any(|file| normalized.equals(PathView::new(file)))
            {
                return Err(WorldError::Invalid(format!(
                    "simulated read-only path `{}` is not a file",
                    normalized.display()?
                )));
            }
        }
        for root in &self.roots {
            let normalized = PathView::checked(root)?;
            let directory = normalized.bytes().eq(b"/".iter().copied())
                || self
                    .directories
                    .iter()
                    .any(|path| normalized.equals(PathView::new(path)))
                || self
                    .files
                    .keys()
                    .chain(self.directories.iter())
                    .any(|path| PathView::new(path).child_of(normalized));
            if !directory {
                return Err(WorldError::Invalid(format!(
                    "simulated root `{}` is not a directory of the world",
                    normalized.display()?
                )));
            }
        }
        for process in &self.processes {
            process.validate().map_err(WorldError::Invalid)?;
        }
        self.network.validate().map_err(WorldError::Invalid)?;
        if self
            .env
            .iter()
            .any(|(key, value)| key.is_empty() || key.contains(['=', '\0']) || value.contains('\0'))
            || self.args.iter().any(|arg| arg.contains('\0'))
        {
            return Err(WorldError::Invalid(
                "simulated arguments or environment contain an invalid entry".to_string(),
            ));
        }
        Ok(())
    }

    fn populate(&self, driver: &mut SimulationDriver) {
        let rooted = |path: &String| SimulationDriver::rooted(path);
        driver.files = self
            .files
            .iter()
            .map(|(path, text)| (rooted(path), text.as_bytes().to_vec()))
            .collect();
        driver.directories = self.directories.iter().map(rooted).collect();
        driver.links = self
            .links
            .iter()
            .map(|(path, target)| (rooted(path), target.clone()))
            .collect();
        driver.read_only = self.read_only.iter().map(rooted).collect();
        driver.roots = self.roots.iter().map(rooted).collect();
        driver.terminals.clone_from(&self.terminals);
        driver.stdin = self
            .stdin
            .iter()
            .flat_map(|line| {
                let ended = line.ends_with('\n');
                line.bytes().chain((!ended).then_some(b'\n'))
            })
            .collect();
        driver.env.clone_from(&self.env);
        driver.args.clone_from(&self.args);
        driver.scripts.clone_from(&self.processes);
        driver.network.clone_from(&self.network);
        driver.now_ms = self.now_ms;
        driver.signals.clone_from(&self.signals);
    }
}

#[derive(Debug)]
pub enum WorldError {
    Invalid(String),
    Allocation,
}

impl WorldError {
    fn message(self) -> String {
        match self {
            Self::Invalid(message) => message,
            Self::Allocation => "matrix-aggregate-report-allocation".to_string(),
        }
    }
}

#[derive(Clone, Copy)]
struct PathView<'text> {
    text: &'text str,
    length: usize,
}

impl<'text> PathView<'text> {
    fn new(text: &'text str) -> Self {
        let length = text.trim_end_matches(['/', '\\']).len().max(1);
        Self { text, length }
    }

    fn checked(text: &'text str) -> Result<Self, WorldError> {
        if text.is_empty() || text.contains('\0') {
            return Err(WorldError::Invalid(
                "simulated paths must be nonempty and contain no NUL".to_string(),
            ));
        }
        if text
            .split(['/', '\\'])
            .any(|segment| matches!(segment, "." | ".."))
            || text
                .as_bytes()
                .windows(2)
                .any(|pair| pair.iter().all(|byte| matches!(byte, b'/' | b'\\')))
        {
            let path = Self {
                text,
                length: text.len(),
            }
            .display()?;
            return Err(WorldError::Invalid(format!(
                "simulated path `{path}` is not canonical"
            )));
        }
        Ok(Self::new(text))
    }

    fn bytes(self) -> impl Iterator<Item = u8> + 'text {
        let relative = !self.text.starts_with(['/', '\\']);
        relative.then_some(b'/').into_iter().chain(
            self.text.as_bytes()[..self.length]
                .iter()
                .map(|byte| if *byte == b'\\' { b'/' } else { *byte }),
        )
    }

    fn equals(self, other: Self) -> bool {
        self.bytes().eq(other.bytes())
    }

    fn child_of(self, parent: Self) -> bool {
        let mut path = self.bytes();
        for byte in parent.bytes() {
            if path.next() != Some(byte) {
                return false;
            }
        }
        path.next() == Some(b'/')
    }

    fn display(self) -> Result<String, WorldError> {
        let text = &self.text[..self.length];
        let mut copy = String::new();
        copy.try_reserve_exact(text.len())
            .map_err(|_| WorldError::Allocation)?;
        copy.push_str(text);
        Ok(normalize_separators(copy))
    }
}

fn normalized_path(path: String) -> Result<String, WorldError> {
    let length = PathView::checked(&path)?.length;
    let mut path = normalize_separators(path);
    path.truncate(length);
    Ok(path)
}

fn normalize_separators(path: String) -> String {
    let mut bytes = path.into_bytes();
    for byte in &mut bytes {
        if *byte == b'\\' {
            *byte = b'/';
        }
    }
    String::from_utf8(bytes).expect("UTF-8 after an ASCII replacement")
}

#[cfg(feature = "serde")]
fn unique_text_map<'de, D>(deserializer: D) -> Result<BTreeMap<String, String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct TextMap;
    impl<'de> serde::de::Visitor<'de> for TextMap {
        type Value = BTreeMap<String, String>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a map with unique text keys")
        }

        fn visit_map<A>(self, mut entries: A) -> Result<Self::Value, A::Error>
        where
            A: serde::de::MapAccess<'de>,
        {
            let mut map = BTreeMap::new();
            while let Some((key, value)) = entries.next_entry::<String, String>()? {
                if map.insert(key.clone(), value).is_some() {
                    return Err(serde::de::Error::custom(format!(
                        "duplicate simulated key `{key}`"
                    )));
                }
            }
            Ok(map)
        }
    }
    deserializer.deserialize_map(TextMap)
}

#[cfg(feature = "serde")]
fn unique_directories<'de, D>(deserializer: D) -> Result<BTreeSet<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;

    let entries = Vec::<String>::deserialize(deserializer)?;
    let mut directories = BTreeSet::new();
    for path in entries {
        if !directories.insert(path.clone()) {
            return Err(serde::de::Error::custom(format!(
                "duplicate simulated directory `{path}`"
            )));
        }
    }
    Ok(directories)
}

#[cfg(feature = "serde")]
fn unique_streams<'de, D>(deserializer: D) -> Result<BTreeSet<super::host::Stream>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;

    let entries = Vec::<super::host::Stream>::deserialize(deserializer)?;
    let mut streams = BTreeSet::new();
    for stream in entries {
        if !streams.insert(stream) {
            return Err(serde::de::Error::custom(format!(
                "duplicate simulated terminal `{}`",
                stream.name()
            )));
        }
    }
    Ok(streams)
}
