use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use super::load::{self, Library};
use crate::foreign::binding::Binding;
use crate::foreign::component::{Sources, hex};

// Libraries are never unloaded, so one open per file serves every launch and remembers the thread that opened it.
static OPEN: Mutex<BTreeMap<PathBuf, Arc<Library>>> = Mutex::new(BTreeMap::new());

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
    let bytes = std::fs::read(&path).map_err(|error| {
        refuse(
            "native-library-invalid",
            format!("cannot read `{}` ({triple}): {error}", binding.library),
        )
    })?;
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
    let library = open(&path).map_err(|message| {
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

fn open(path: &std::path::Path) -> Result<Arc<Library>, String> {
    let known = OPEN
        .lock()
        .expect("the registry is never held across a panic")
        .get(path)
        .cloned();
    if let Some(library) = known {
        return Ok(library);
    }
    let opened = Arc::new(load::open(path)?);
    let mut registry = OPEN
        .lock()
        .expect("the registry is never held across a panic");
    Ok(Arc::clone(
        registry.entry(path.to_path_buf()).or_insert(opened),
    ))
}
