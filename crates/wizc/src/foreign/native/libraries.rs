use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::sync::{Arc, Mutex, PoisonError};

use super::load::{self, Library};
use crate::foreign::binding::Binding;
use crate::foreign::sources::{Digest32, LockedLibrary, Sources, hex};

type Slot = Arc<Mutex<Option<Arc<Library>>>>;

// One loaded library per verified digest for the life of the process. A loader takes its digest's slot from the
// registry and loads under the slot's lock, so a second loader of that digest waits for the first instead of loading
// again, and no loaded library's backing descriptor is ever closed for its number to name another file.
static OPEN: Mutex<BTreeMap<Digest32, Slot>> = Mutex::new(BTreeMap::new());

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

/// Whether this target's C ABI is one the shape table's premise holds for ([ADR-0195]).
const TABLE_ABI: bool = cfg!(all(
    target_pointer_width = "64",
    any(target_arch = "x86_64", target_arch = "aarch64")
));

pub fn host_triple() -> String {
    format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS)
}

/// The one row the lock holds for the binding's library on this target.
fn locked_library<'lock>(
    sources: Option<&'lock Sources>,
    binding: &Binding,
    triple: &str,
) -> Result<(&'lock Sources, &'lock LockedLibrary), Refusal> {
    let refuse = |code, message: String| Refusal { code, message };
    let held = sources.map(|sources| {
        let mut rows = sources
            .libraries
            .iter()
            .filter(|locked| locked.library == binding.library && locked.triple == triple);
        (sources, rows.next(), rows.next())
    });
    match held {
        Some((sources, Some(locked), None)) => Ok((sources, locked)),
        Some((_, Some(_), Some(_))) => Err(refuse(
            "native-library-invalid",
            format!(
                "the lock holds `{}` twice for {triple}: a library is named once per target",
                binding.library
            ),
        )),
        _ => Err(refuse(
            "native-unlocked",
            format!(
                "binding `{}` has no lock: nothing says which `{}` it may load on {triple}",
                binding.name, binding.library
            ),
        )),
    }
}

/// Checks the library against the lock for this target, and only then opens it and looks up every symbol.
pub fn link(sources: Option<&Sources>, binding: &Binding) -> Result<Linked, Refusal> {
    let triple = host_triple();
    let refuse = |code, message: String| Refusal { code, message };
    if !TABLE_ABI {
        return Err(refuse(
            "unsupported-boundary",
            format!(
                "unsupported boundary, reason `shape`: binding `{}` cannot be called on {triple}, whose C ABI the shape table does not cover",
                binding.name
            ),
        ));
    }
    let (sources, locked) = locked_library(sources, binding, &triple)?;
    let path = sources.confined(&locked.path).ok_or_else(|| {
        refuse(
            "native-library-invalid",
            format!(
                "`{}` ({triple}) is locked at `{}`, which is not a path inside the project",
                binding.library,
                locked.path.display()
            ),
        )
    })?;
    let unreadable = |error: std::io::Error| {
        refuse(
            "native-library-invalid",
            format!(
                "cannot read `{}` ({triple}): {}",
                binding.library,
                crate::diagnostics::io_reason(&error)
            ),
        )
    };
    let mut file = open_exclusive(&path).map_err(unreadable)?;
    #[cfg(windows)]
    reached_directly(sources, locked, &file, &triple, &unreadable)?;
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
    let library = open(&found, &bytes, file, &path).map_err(|message| {
        refuse(
            "native-library-invalid",
            format!("cannot load `{}` ({triple}): {message}", binding.library),
        )
    })?;
    let symbol = |name: &str| {
        let address = library.symbol(name).map_err(|message| {
            refuse(
                "native-symbol-missing",
                format!(
                    "`{}` has no symbol `{name}` ({triple}): {message}",
                    binding.library
                ),
            )
        })?;
        if !library.owns(address) {
            return Err(refuse(
                "native-symbol-missing",
                format!(
                    "`{}` does not define `{name}` ({triple}): the symbol resolves outside the verified library, into one it links",
                    binding.library
                ),
            ));
        }
        Ok(address.expose_provenance())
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

#[cfg(windows)]
fn reached_directly(
    sources: &Sources,
    locked: &LockedLibrary,
    file: &File,
    triple: &str,
    unreadable: impl Fn(std::io::Error) -> Refusal,
) -> Result<(), Refusal> {
    match load::redirected(&sources.root, &locked.path, file).map_err(unreadable)? {
        None => Ok(()),
        Some(real) => Err(Refusal {
            code: "native-library-invalid",
            message: format!(
                "`{}` ({triple}) is locked at `{}`, but the file system holds that file at `{}`: Windows loads a library by its path, so the lock spells the path as the file system does, through no junction or symbolic link",
                locked.library,
                locked.path.display(),
                real.display()
            ),
        }),
    }
}

/// The file, held open; only Windows also denies writers and deleters while it is held.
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

fn open(
    digest: &Digest32,
    bytes: &[u8],
    file: File,
    path: &std::path::Path,
) -> Result<Arc<Library>, String> {
    let mut registry = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    let slot = Arc::clone(registry.entry(*digest).or_default());
    drop(registry);
    let mut loaded = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(library) = &*loaded {
        return Ok(Arc::clone(library));
    }
    let library = Arc::new(load::open_verified(bytes, file, path)?);
    *loaded = Some(Arc::clone(&library));
    Ok(library)
}
