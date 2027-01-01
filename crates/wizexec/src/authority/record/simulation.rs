use std::collections::{BTreeMap, BTreeSet};

use crate::execution::ExecutionProfile;
use crate::runtime::host::{HostSignal, Stream};
use crate::runtime::network::{ScriptedClient, ScriptedName, ScriptedServer};
use crate::runtime::{
    ScheduleStrategy, ScriptedNetwork, ScriptedProcess, SimulationDriver, SimulationWorld,
};

use super::{Reader, RecordError, put_len, put_text};

const MAX_BYTES: usize = wizir::image::MAX_IMAGE_BYTES;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SimulatedWorld {
    seed: u64,
    profile: ExecutionProfile,
    pub files: BTreeMap<String, Vec<u8>>,
    pub directories: BTreeSet<String>,
    pub links: BTreeMap<String, String>,
    pub others: BTreeSet<String>,
    pub read_only: BTreeSet<String>,
    pub roots: BTreeSet<String>,
    pub terminals: BTreeSet<Stream>,
    pub stdin: Vec<u8>,
    pub env: BTreeMap<String, String>,
    pub processes: Vec<ScriptedProcess>,
    pub network: ScriptedNetwork,
    pub now_ms: i64,
    pub signals: Vec<(i64, HostSignal)>,
}

impl SimulatedWorld {
    pub fn from_driver(
        driver: &SimulationDriver,
        seed: u64,
        profile: ExecutionProfile,
    ) -> Result<Self, RecordError> {
        if !driver.can_snapshot_initial_world(seed, profile) {
            return Err(RecordError::World(
                "only a fresh FIFO simulation can be embedded".to_string(),
            ));
        }
        let world = Self {
            seed,
            profile,
            files: driver.files.clone(),
            directories: driver.directories.clone(),
            links: driver.links.clone(),
            others: driver.others.clone(),
            read_only: driver.read_only.clone(),
            roots: driver.roots.clone(),
            terminals: driver.terminals.clone(),
            stdin: driver.stdin.iter().copied().collect(),
            env: driver.env.clone(),
            processes: driver.scripts.clone(),
            network: driver.network.clone(),
            now_ms: driver.now_ms,
            signals: driver.signals.clone(),
        };
        world.validate()?;
        Ok(world)
    }

    pub fn driver(&self, args: Vec<String>) -> SimulationDriver {
        let mut driver = SimulationDriver::with_profile(self.seed, self.profile);
        driver.strategy = ScheduleStrategy::Fifo;
        driver.files.clone_from(&self.files);
        driver.directories.clone_from(&self.directories);
        driver.links.clone_from(&self.links);
        driver.others.clone_from(&self.others);
        driver.read_only.clone_from(&self.read_only);
        driver.roots.clone_from(&self.roots);
        driver.terminals.clone_from(&self.terminals);
        driver.stdin = self.stdin.iter().copied().collect();
        driver.env.clone_from(&self.env);
        driver.args = args;
        driver.scripts.clone_from(&self.processes);
        driver.network.clone_from(&self.network);
        driver.now_ms = self.now_ms;
        driver.signals.clone_from(&self.signals);
        driver
    }

    pub(super) fn matches_launch(&self, seed: u64, profile: ExecutionProfile) -> bool {
        self.seed == seed && self.profile == profile
    }

    fn validate(&self) -> Result<(), RecordError> {
        let text_world = SimulationWorld {
            files: self
                .files
                .keys()
                .map(|path| (path.clone(), String::new()))
                .collect(),
            directories: self.directories.clone(),
            links: self.links.clone(),
            read_only: self.read_only.clone(),
            roots: BTreeSet::new(),
            terminals: self.terminals.clone(),
            stdin: Vec::new(),
            env: self.env.clone(),
            args: Vec::new(),
            processes: self.processes.clone(),
            network: self.network.clone(),
            now_ms: self.now_ms,
            signals: self.signals.clone(),
        };
        if text_world.clone().validate().map_err(RecordError::World)? != text_world {
            return Err(RecordError::World(
                "simulated paths must use their canonical rooted names".to_string(),
            ));
        }
        let mut forest_world = text_world;
        forest_world.files.extend(
            self.others
                .iter()
                .chain(self.links.keys())
                .map(|path| (path.clone(), String::new())),
        );
        forest_world.links.clear();
        forest_world.roots.clone_from(&self.roots);
        if forest_world
            .clone()
            .validate()
            .map_err(RecordError::World)?
            != forest_world
        {
            return Err(RecordError::World(
                "simulated paths must use their canonical rooted names".to_string(),
            ));
        }
        if self
            .files
            .keys()
            .chain(self.directories.iter())
            .chain(self.links.keys())
            .chain(self.others.iter())
            .chain(self.read_only.iter())
            .chain(self.roots.iter())
            .any(|path| SimulationDriver::rooted(path).as_str() != path.as_str())
        {
            return Err(RecordError::World(
                "simulated paths must use their canonical rooted names".to_string(),
            ));
        }
        for path in &self.others {
            if path.is_empty()
                || path.contains('\0')
                || self.files.contains_key(path)
                || self.directories.contains(path)
                || self.links.contains_key(path)
            {
                return Err(RecordError::World(
                    "invalid simulated other path".to_string(),
                ));
            }
        }
        Ok(())
    }
}

pub(super) fn encode(world: &SimulatedWorld) -> Result<Vec<u8>, RecordError> {
    world.validate()?;
    let mut out = Vec::new();
    put_byte_map(&mut out, &world.files);
    put_set(&mut out, &world.directories);
    put_text_map(&mut out, &world.links);
    put_set(&mut out, &world.others);
    put_set(&mut out, &world.read_only);
    put_set(&mut out, &world.roots);
    put_len(&mut out, world.terminals.len());
    for stream in &world.terminals {
        out.push(match stream {
            Stream::Input => 0,
            Stream::Output => 1,
            Stream::Error => 2,
        });
    }
    put_bytes(&mut out, &world.stdin);
    put_text_map(&mut out, &world.env);
    put_len(&mut out, world.processes.len());
    for process in &world.processes {
        put_text(&mut out, &process.exe);
        put_strings(&mut out, &process.stdout);
        put_strings(&mut out, &process.stderr);
        out.extend_from_slice(&process.code.to_le_bytes());
        match process.signal {
            Some(signal) => {
                out.push(1);
                out.extend_from_slice(&signal.to_le_bytes());
            }
            None => out.push(0),
        }
        out.extend_from_slice(&process.pid.to_le_bytes());
        out.extend_from_slice(&process.delay_ms.to_le_bytes());
    }
    put_network(&mut out, &world.network);
    out.extend_from_slice(&world.now_ms.to_le_bytes());
    put_len(&mut out, world.signals.len());
    for &(at, signal) in &world.signals {
        out.extend_from_slice(&at.to_le_bytes());
        out.push(match signal {
            HostSignal::Interrupt => 1,
            HostSignal::Terminate => 2,
        });
    }
    if out.len() > MAX_BYTES {
        return Err(RecordError::World(
            "simulated world exceeds the image size limit".to_string(),
        ));
    }
    Ok(out)
}

pub(super) fn decode(
    bytes: &[u8],
    seed: u64,
    profile: ExecutionProfile,
) -> Result<SimulatedWorld, RecordError> {
    if bytes.len() > MAX_BYTES {
        return Err(RecordError::World(
            "simulated world exceeds the image size limit".to_string(),
        ));
    }
    let mut reader = Reader { bytes, at: 0 };
    let files = byte_map(&mut reader)?;
    let directories = set(&mut reader)?;
    let links = text_map(&mut reader)?;
    let others = set(&mut reader)?;
    let read_only = set(&mut reader)?;
    let roots = set(&mut reader)?;
    let mut terminals = BTreeSet::new();
    for _ in 0..reader.count(1)? {
        let stream = match reader.take::<1>()?[0] {
            0 => Stream::Input,
            1 => Stream::Output,
            2 => Stream::Error,
            _ => return Err(reader.error("an unknown simulated terminal")),
        };
        terminals.insert(stream);
    }
    let stdin = bytes_field(&mut reader)?;
    let env = text_map(&mut reader)?;
    let mut processes = Vec::new();
    for _ in 0..reader.count(33)? {
        let exe = reader.text()?;
        let stdout = strings(&mut reader)?;
        let stderr = strings(&mut reader)?;
        let code = i64_field(&mut reader)?;
        let signal = match reader.take::<1>()?[0] {
            0 => None,
            1 => Some(i64_field(&mut reader)?),
            _ => return Err(reader.error("an unknown scripted signal flag")),
        };
        let pid = i64_field(&mut reader)?;
        let delay_ms = reader.u64()?;
        processes.push(ScriptedProcess {
            exe,
            stdout,
            stderr,
            code,
            signal,
            pid,
            delay_ms,
        });
    }
    let network = network(&mut reader)?;
    let now_ms = i64_field(&mut reader)?;
    let mut signals = Vec::new();
    for _ in 0..reader.count(9)? {
        let at = i64_field(&mut reader)?;
        let signal = match reader.take::<1>()?[0] {
            1 => HostSignal::Interrupt,
            2 => HostSignal::Terminate,
            _ => return Err(reader.error("an unknown simulated host signal")),
        };
        signals.push((at, signal));
    }
    reader.end()?;
    let world = SimulatedWorld {
        seed,
        profile,
        files,
        directories,
        links,
        others,
        read_only,
        roots,
        terminals,
        stdin,
        env,
        processes,
        network,
        now_ms,
        signals,
    };
    world.validate()?;
    if encode(&world)?.as_slice() != bytes {
        return Err(reader.error("a simulated world is not in canonical order"));
    }
    Ok(world)
}

fn put_bytes(out: &mut Vec<u8>, value: &[u8]) {
    put_len(out, value.len());
    out.extend_from_slice(value);
}

fn put_set(out: &mut Vec<u8>, values: &BTreeSet<String>) {
    put_len(out, values.len());
    for value in values {
        put_text(out, value);
    }
}

fn put_strings(out: &mut Vec<u8>, values: &[String]) {
    put_len(out, values.len());
    for value in values {
        put_text(out, value);
    }
}

fn put_text_map(out: &mut Vec<u8>, values: &BTreeMap<String, String>) {
    put_len(out, values.len());
    for (key, value) in values {
        put_text(out, key);
        put_text(out, value);
    }
}

fn put_byte_map(out: &mut Vec<u8>, values: &BTreeMap<String, Vec<u8>>) {
    put_len(out, values.len());
    for (key, value) in values {
        put_text(out, key);
        put_bytes(out, value);
    }
}

fn put_network(out: &mut Vec<u8>, network: &ScriptedNetwork) {
    put_len(out, network.names.len());
    for name in &network.names {
        put_text(out, &name.name);
        put_len(out, name.answers.len());
        for answers in &name.answers {
            put_strings(out, answers);
        }
        out.extend_from_slice(&name.delay_ms.to_le_bytes());
    }
    put_len(out, network.servers.len());
    for server in &network.servers {
        put_text(out, &server.address);
        out.extend_from_slice(&server.port.to_le_bytes());
        out.push(u8::from(server.refuse));
        put_strings(out, &server.response);
        out.extend_from_slice(&server.delay_ms.to_le_bytes());
    }
    put_len(out, network.clients.len());
    for client in &network.clients {
        out.extend_from_slice(&client.port.to_le_bytes());
        put_strings(out, &client.request);
        out.extend_from_slice(&client.delay_ms.to_le_bytes());
    }
}

fn bytes_field(reader: &mut Reader<'_>) -> Result<Vec<u8>, RecordError> {
    Ok(reader.blob()?.to_vec())
}

fn i64_field(reader: &mut Reader<'_>) -> Result<i64, RecordError> {
    Ok(i64::from_le_bytes(reader.take()?))
}

fn set(reader: &mut Reader<'_>) -> Result<BTreeSet<String>, RecordError> {
    let mut values = BTreeSet::new();
    for _ in 0..reader.count(4)? {
        values.insert(reader.text()?);
    }
    Ok(values)
}

fn strings(reader: &mut Reader<'_>) -> Result<Vec<String>, RecordError> {
    let mut values = Vec::new();
    for _ in 0..reader.count(4)? {
        values.push(reader.text()?);
    }
    Ok(values)
}

fn text_map(reader: &mut Reader<'_>) -> Result<BTreeMap<String, String>, RecordError> {
    let mut values = BTreeMap::new();
    for _ in 0..reader.count(8)? {
        values.insert(reader.text()?, reader.text()?);
    }
    Ok(values)
}

fn byte_map(reader: &mut Reader<'_>) -> Result<BTreeMap<String, Vec<u8>>, RecordError> {
    let mut values = BTreeMap::new();
    for _ in 0..reader.count(8)? {
        values.insert(reader.text()?, bytes_field(reader)?);
    }
    Ok(values)
}

fn network(reader: &mut Reader<'_>) -> Result<ScriptedNetwork, RecordError> {
    let mut names = Vec::new();
    for _ in 0..reader.count(16)? {
        let name = reader.text()?;
        let mut answers = Vec::new();
        for _ in 0..reader.count(4)? {
            answers.push(strings(reader)?);
        }
        let delay_ms = reader.u64()?;
        names.push(ScriptedName {
            name,
            answers,
            delay_ms,
        });
    }
    let mut servers = Vec::new();
    for _ in 0..reader.count(19)? {
        let address = reader.text()?;
        let port = u16::from_le_bytes(reader.take()?);
        let refuse = match reader.take::<1>()?[0] {
            0 => false,
            1 => true,
            _ => return Err(reader.error("an unknown scripted refusal flag")),
        };
        let response = strings(reader)?;
        let delay_ms = reader.u64()?;
        servers.push(ScriptedServer {
            address,
            port,
            refuse,
            response,
            delay_ms,
        });
    }
    let mut clients = Vec::new();
    for _ in 0..reader.count(14)? {
        let port = u16::from_le_bytes(reader.take()?);
        let request = strings(reader)?;
        let delay_ms = reader.u64()?;
        clients.push(ScriptedClient {
            port,
            request,
            delay_ms,
        });
    }
    Ok(ScriptedNetwork {
        names,
        servers,
        clients,
    })
}
