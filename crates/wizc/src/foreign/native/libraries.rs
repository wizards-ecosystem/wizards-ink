use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::sync::{Arc, Mutex, PoisonError};

use super::load::{self, Library};
use crate::foreign::binding::Binding;
use crate::foreign::component::{Digest32, Sources, hex};

// The file stays open with its library: the loader names it by descriptor, and a name still held is never reused for another file.
// Libraries are never unloaded, and the bytes that were hashed are the bytes opened, so one open per digest serves every launch.
static OPEN: Mutex<BTreeMap<Digest32, (Arc<Library>, File)>> = Mutex::new(BTreeMap::new());

#[derive(Debug)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
}

/// A binding's library, opened, and the address of each symbol its contract names.
#[derive(Clone, Debug)]
pub struct Linked {
    pub library: Arc<Library>,
    pub functions: Vec<usize>,
    pub cleanups: Vec<usize>,
}

pub fn host_triple() -> String {
    format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS)
}

/// Checks the library against the lock for this target, and only then opens it and looks up every symbol.
pub fn link(sources: Option<&Sources>, binding: &Binding) -> Result<Linked, Refusal> {
    let triple = host_triple();
    let refuse = |code, message: String| Refusal { code, message };
    let locked = sources
        .and_then(|sources| {
            sources
                .libraries
                .iter()
                .find(|locked| locked.library == binding.library && locked.triple == triple)
                .map(|locked| (sources, locked))
        })
        .ok_or_else(|| {
            refuse(
                "native-unlocked",
                format!(
                    "binding `{}` has no lock: nothing says which `{}` it may load on {triple}",
                    binding.name, binding.library
                ),
            )
        })?;
    let (sources, locked) = locked;
    let path = sources.root.join(&locked.path);
    let unreadable = |error: std::io::Error| {
        refuse(
            "native-library-invalid",
            format!("cannot read `{}` ({triple}): {error}", binding.library),
        )
    };
    let mut file = open_exclusive(&path).map_err(unreadable)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(unreadable)?;
    let found = crate::sha256::sha256(&bytes);
    if found != locked.sha256 {
        return Err(refuse(
            "native-digest-mismatch",
            format!(
                "`{}` on {triple} is sha256:{} and the lock says sha256:{}",
                binding.library,
                hex(&found),
                hex(&locked.sha256)
            ),
        ));
    }
    let library = open(&found, file, &path).map_err(|message| {
        refuse(
            "native-library-invalid",
            format!("cannot load `{}` ({triple}): {message}", binding.library),
        )
    })?;
    let symbol = |name: &str| {
        library
            .symbol(name)
            .map(<*const ()>::expose_provenance)
            .map_err(|message| {
                refuse(
                    "native-symbol-missing",
                    format!(
                        "`{}` has no symbol `{name}` ({triple}): {message}",
                        binding.library
                    ),
                )
            })
    };
    let functions = binding
        .functions
        .iter()
        .map(|function| symbol(&function.symbol))
        .collect::<Result<_, _>>()?;
    let cleanups = binding
        .resources
        .iter()
        .map(|resource| symbol(&resource.cleanup))
        .collect::<Result<_, _>>()?;
    Ok(Linked {
        library,
        functions,
        cleanups,
    })
}

/// The file, opened so that nothing can rewrite or replace it while it is held.
fn open_exclusive(path: &std::path::Path) -> std::io::Result<File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)
    }
    #[cfg(not(windows))]
    {
        File::open(path)
    }
}

fn open(digest: &Digest32, file: File, path: &std::path::Path) -> Result<Arc<Library>, String> {
    let known = OPEN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(digest)
        .map(|(library, _)| Arc::clone(library));
    if let Some(library) = known {
        return Ok(library);
    }
    let opened = Arc::new(load::open_file(&file, path)?);
    let mut registry = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    Ok(Arc::clone(
        &registry.entry(*digest).or_insert((opened, file)).0,
    ))
}
