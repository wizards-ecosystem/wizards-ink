use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use super::object::{NativeObject, Runtime};

/// A system executables are built for; each x86-64 host builds for its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    LinuxMusl,
    WindowsGnu,
}

enum Part {
    Flag(&'static str),
    File(&'static str),
    Object,
    Archive,
}

use Part::{Archive, File, Flag, Object};

/// Static and not position-independent: the entry table holds absolute addresses in read-only data.
const LINUX_MUSL: &[Part] = &[
    Flag("-static"),
    Flag("--gc-sections"),
    Flag("-O1"),
    Flag("--eh-frame-hdr"),
    Flag("-z"),
    Flag("noexecstack"),
    Flag("-z"),
    Flag("relro"),
    Flag("-z"),
    Flag("now"),
    Flag("--build-id=none"),
    Flag("--strip-debug"),
    File("crt1.o"),
    File("crti.o"),
    File("crtbegin.o"),
    Object,
    Archive,
    Flag("--start-group"),
    File("libunwind.a"),
    File("libc.a"),
    Flag("--end-group"),
    File("crtend.o"),
    File("crtn.o"),
];

/// MinGW and the import archives named by the locked `windows-sys` dependencies.
const WINDOWS_GNU: &[Part] = &[
    Flag("-m"),
    Flag("i386pep"),
    Flag("--subsystem"),
    Flag("console"),
    Flag("--dynamicbase"),
    Flag("--high-entropy-va"),
    Flag("--nxcompat"),
    Flag("--gc-sections"),
    Flag("-O1"),
    Flag("--no-insert-timestamp"),
    Flag("--build-id=none"),
    Flag("--strip-debug"),
    File("crt2.o"),
    File("rsbegin.o"),
    Object,
    Archive,
    Flag("--start-group"),
    File("libkernel32.a"),
    File("libntdll.a"),
    File("libuserenv.a"),
    File("libws2_32.a"),
    File("libdbghelp.a"),
    File("libgcc_eh.a"),
    File("libpthread.a"),
    File("libmsvcrt.a"),
    File("libmingwex.a"),
    File("libmingw32.a"),
    File("libgcc.a"),
    File("libuser32.a"),
    File("libwindows.0.52.0.a"),
    File("libwindows.0.53.0.a"),
    Flag("--end-group"),
    File("rsend.o"),
];

impl Target {
    pub fn host() -> Result<Self, String> {
        match (std::env::consts::ARCH, std::env::consts::OS) {
            ("x86_64", "linux") => Ok(Self::LinuxMusl),
            ("x86_64", "windows") => Ok(Self::WindowsGnu),
            (arch, os) => Err(format!(
                "executables are built on x86-64 Linux and Windows, not on {arch} {os}"
            )),
        }
    }

    pub fn triple(self) -> &'static str {
        match self {
            Self::LinuxMusl => "x86_64-unknown-linux-musl",
            Self::WindowsGnu => "x86_64-pc-windows-gnu",
        }
    }

    pub fn executable_suffix(self) -> &'static str {
        match self {
            Self::LinuxMusl => "",
            Self::WindowsGnu => ".exe",
        }
    }

    /// The linker line after `-o`, with the target's files named relative to its directory.
    fn line(self) -> &'static [Part] {
        match self {
            Self::LinuxMusl => LINUX_MUSL,
            Self::WindowsGnu => WINDOWS_GNU,
        }
    }
}

/// The linker and one target's files as a toolchain lays them out under its root:
/// `lib/wizzy/bin/rust-lld`, and `lib/wizzy/<target>/` holding the runtime archive and the C
/// library and start files the Rust toolchain ships for that target.
#[derive(Debug)]
pub struct Toolchain {
    linker: PathBuf,
    files: PathBuf,
    target: Target,
}

impl Toolchain {
    pub fn at(root: &Path, target: Target) -> Result<Self, String> {
        let wizzy = root.join("lib").join("wizzy");
        let toolchain = Self {
            linker: wizzy
                .join("bin")
                .join(format!("rust-lld{}", std::env::consts::EXE_SUFFIX)),
            files: wizzy.join(target.triple()),
            target,
        };
        let files = target.line().iter().filter_map(|part| match part {
            File(name) => Some(toolchain.files.join(name)),
            Archive => Some(toolchain.files.join(Runtime::Core.archive())),
            Flag(_) | Object => None,
        });
        for path in std::iter::once(toolchain.linker.clone()).chain(files) {
            if !path.is_file() {
                return Err(format!(
                    "the toolchain at {} has no {}",
                    root.display(),
                    path.display()
                ));
            }
        }
        Ok(toolchain)
    }

    pub fn target(&self) -> Target {
        self.target
    }
}

/// The executable `rust-lld` links from `object` and the toolchain's files alone: no host linker,
/// library or environment variable enters it.
pub fn link(toolchain: &Toolchain, object: &NativeObject) -> Result<Vec<u8>, String> {
    if object.opens_native && toolchain.target == Target::LinuxMusl {
        return Err("this executable needs a native shared library, which the static Linux musl runtime cannot load".into());
    }
    if object.target != toolchain.target {
        return Err("object and toolchain targets differ".into());
    }
    let archive = toolchain.files.join(object.runtime.archive());
    if !archive.is_file() {
        return Err(format!("missing runtime archive {}", archive.display()));
    }
    let scratch = Scratch::new()?;
    let input = scratch.0.join("program.o");
    let output = scratch
        .0
        .join(format!("program{}", toolchain.target.executable_suffix()));
    std::fs::write(&input, object)
        .map_err(|error| format!("cannot write {}: {error}", input.display()))?;
    let mut command = Command::new(&toolchain.linker);
    command
        .env_clear()
        .args(["-flavor", "gnu", "-o"])
        .arg(&output);
    for part in toolchain.target.line() {
        match part {
            Flag(flag) => command.arg(flag),
            File(name) => command.arg(toolchain.files.join(name)),
            Archive => command.arg(&archive),
            Object => command.arg(&input),
        };
    }
    let linked = command
        .output()
        .map_err(|error| format!("cannot run {}: {error}", toolchain.linker.display()))?;
    if !linked.status.success() {
        return Err(format!(
            "rust-lld could not link the executable ({}):\n{}",
            linked.status,
            String::from_utf8_lossy(&linked.stderr).trim_end()
        ));
    }
    std::fs::read(&output).map_err(|error| format!("cannot read {}: {error}", output.display()))
}

/// A directory of this process's own, removed with everything in it when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self, String> {
        static MADE: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "wizzy-link-{}-{}-{:x}",
            std::process::id(),
            MADE.fetch_add(1, Ordering::Relaxed),
            wizexec::runtime::fresh_seed()
        ));
        std::fs::create_dir(&path)
            .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
