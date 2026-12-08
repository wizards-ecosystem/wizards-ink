//! An AFL++ custom mutator for `engine_parties` that edits the generator's choices rather than bytes: it runs the
//! generator to learn the bound of every draw an input makes, so each edit changes a choice the program depends on
//! (Zest, ISSTA 2019; Hypothesis, ECOOP 2020; the custom mutator API of AFL++).

use std::ffi::{c_uint, c_void};

const MAX_INPUT: usize = 4096;

struct Mutator {
    state: u64,
    out: Vec<u8>,
}

impl Mutator {
    fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    /// One edit of `input`'s choices: redraw one, redraw everything after one, splice `other`'s choices after one,
    /// or delete or repeat a run; then drop what no draw reads and the trailing zeros the generator supplies itself.
    fn mutate(&mut self, input: &[u8], other: &[u8], limit: usize) -> Vec<u8> {
        let bounds = wizards_ink_fuzz::party_bounds(input);
        let at = self.below(bounds.len());
        let mut choices = input.to_vec();
        choices.resize(choices.len().max(bounds.len()), 0);
        match self.below(5) {
            0 => {
                let bound = bounds.get(at).copied().unwrap_or(1).min(256);
                let current = usize::from(choices[at]) % bound;
                let shift = 1 + self.below(bound.saturating_sub(1));
                choices[at] = ((current + shift) % bound) as u8;
            }
            1 => {
                choices.truncate(at);
                let fresh = 1 + self.below(32);
                choices.extend((0..fresh).map(|_| self.next() as u8));
            }
            2 => {
                choices.truncate(at);
                let from = self.below(other.len());
                choices.extend_from_slice(other.get(from..).unwrap_or_default());
            }
            3 => {
                let end = (at + 1 + self.below(16)).min(choices.len());
                choices.drain(at..end);
            }
            _ => {
                let end = (at + 1 + self.below(16)).min(choices.len());
                let run = choices[at..end].to_vec();
                choices.splice(at..at, run);
            }
        }
        choices.truncate(limit.min(MAX_INPUT));
        choices.truncate(wizards_ink_fuzz::party_bounds(&choices).len());
        while choices.len() > 1 && choices.last() == Some(&0) {
            choices.pop();
        }
        if choices.is_empty() {
            choices.push(0);
        }
        choices
    }
}

/// `len` bytes at `start`, or none when AFL passes no buffer.
///
/// # Safety
/// A non-null `start` must point to `len` readable bytes that outlive the returned slice.
unsafe fn bytes<'buffer>(start: *const u8, len: usize) -> &'buffer [u8] {
    if start.is_null() || len == 0 {
        return &[];
    }
    // SAFETY: the caller guarantees `len` readable bytes at the non-null `start`.
    unsafe { std::slice::from_raw_parts(start, len) }
}

#[unsafe(no_mangle)]
pub extern "C" fn afl_custom_init(_afl: *mut c_void, seed: c_uint) -> *mut c_void {
    Box::into_raw(Box::new(Mutator {
        state: u64::from(seed),
        out: Vec::new(),
    }))
    .cast()
}

/// # Safety
/// AFL++ passes the state `afl_custom_init` returned, `buf_size` readable bytes at `buf`, `add_buf_size` at
/// `add_buf`, and a writable `out_buf`; the bytes written there stay valid until the next call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn afl_custom_fuzz(
    data: *mut c_void,
    buf: *const u8,
    buf_size: usize,
    out_buf: *mut *const u8,
    add_buf: *const u8,
    add_buf_size: usize,
    max_size: usize,
) -> usize {
    // SAFETY: `data` is the `Mutator` that `afl_custom_init` boxed, used by one AFL thread at a time.
    let mutator = unsafe { &mut *data.cast::<Mutator>() };
    // SAFETY: AFL++ guarantees both buffers for the length it passes with them.
    let (input, other) = unsafe { (bytes(buf, buf_size), bytes(add_buf, add_buf_size)) };
    mutator.out = mutator.mutate(input, other, max_size);
    // SAFETY: `out_buf` is writable; `mutator.out` lives until the next call or `afl_custom_deinit`.
    unsafe { *out_buf = mutator.out.as_ptr() };
    mutator.out.len()
}

/// # Safety
/// `data` is the state `afl_custom_init` returned, not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn afl_custom_deinit(data: *mut c_void) {
    // SAFETY: `data` came from `Box::into_raw` in `afl_custom_init` and AFL++ frees it once.
    drop(unsafe { Box::from_raw(data.cast::<Mutator>()) });
}
