//! The three data symbols a program's object carries, each 8-byte aligned, counts and lengths `u64`
//! little-endian, on 64-bit targets only:
//!
//! - [`ENTRIES`]: the body count `N`, `N` code addresses, the facts length and the facts
//!   `wizexec::native::facts::encode` writes.
//! - [`IMAGE`]: the length, then the program's WIR-M image.
//! - [`LAUNCH`]: the length, then the launch record `LaunchRecord::encode` writes.
//!
//! The object's C `main` passes `argc`, `argv` and the three addresses to [`START`].

use wizexec::native::NativeFn;

pub const START: &str = "wizbin_main";
pub const ENTRIES: &str = "wizzy_entries";
pub const IMAGE: &str = "wizzy_image";
pub const LAUNCH: &str = "wizzy_launch";

/// What a program's object carries, read from its three data symbols.
#[derive(Debug)]
pub struct Embedded<'object> {
    pub(crate) entries: Vec<NativeFn>,
    pub(crate) facts: &'object [u8],
    pub(crate) image: &'object [u8],
    pub(crate) launch: &'object [u8],
}

impl Embedded<'_> {
    /// # Safety
    ///
    /// Each pointer is the address of the data symbol of that name, laid out as this module says and alive and
    /// unchanged while the result lives; every non-zero code address is code with the `NativeFn` ABI compiled from
    /// the image's body of that index with those facts, executable while the result lives. A zero address is refused.
    pub unsafe fn read(
        entries: *const u64,
        image: *const u64,
        launch: *const u64,
    ) -> Result<Self, &'static str> {
        // SAFETY: the symbol begins with its body count, as the caller guarantees.
        let bodies = usize::try_from(u64::from_le(unsafe { entries.read() }))
            .map_err(|_| "the entry table counts more bodies than this address space holds")?;
        // SAFETY: `bodies` aligned code addresses follow the count, as the caller guarantees.
        let addresses = unsafe { entries.add(1) }.cast::<Option<NativeFn>>();
        // SAFETY: the same; a zero address is `None`, any other is code with the `NativeFn` ABI.
        let entries = unsafe { std::slice::from_raw_parts(addresses, bodies) }
            .iter()
            .copied()
            .collect::<Option<Vec<_>>>()
            .ok_or("a body has no code address")?;
        Ok(Self {
            entries,
            // SAFETY: the length-prefixed facts follow the code addresses, as the caller guarantees.
            facts: unsafe { prefixed(addresses.add(bodies).cast()) }?,
            // SAFETY: each is a length-prefixed symbol, as the caller guarantees.
            image: unsafe { prefixed(image) }?,
            // SAFETY: the same.
            launch: unsafe { prefixed(launch) }?,
        })
    }
}

/// # Safety
///
/// `symbol` is the aligned address of a `u64` length followed by that many bytes, alive and unchanged for `'object`.
unsafe fn prefixed<'object>(symbol: *const u64) -> Result<&'object [u8], &'static str> {
    // SAFETY: the symbol begins with its length, as the caller guarantees.
    let len = usize::try_from(u64::from_le(unsafe { symbol.read() }))
        .map_err(|_| "an embedded part is larger than this address space")?;
    // SAFETY: `len` bytes follow the length, as the caller guarantees.
    Ok(unsafe { std::slice::from_raw_parts(symbol.add(1).cast::<u8>(), len) })
}
