#![warn(clippy::unwrap_used)]

/// Reads a key's words as its variant, and shows each variant as the key that names it: the one
/// table of the keys of an enum, which the exhaustive match of `Display` makes every variant join.
macro_rules! keyed {
    ($ty:ident, $formatter:ident {
        $($variant:ident $({ $field:ident: $value:literal })? = $($word:literal)+,)+
    } $($pattern:pat => $shown:expr,)*) => {
        impl $ty {
            fn keyed(words: &[&str]) -> Option<Self> {
                Some(match words {
                    $([$($word),+] => Self::$variant $({ $field: $value })?,)+
                    _ => return None,
                })
            }
        }

        impl ::std::fmt::Display for $ty {
            fn fmt(&self, $formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                let words: &[&str] = match *self {
                    $(Self::$variant $({ $field: $value })? => &[$($word),+],)+
                    $($pattern => return $shown,)*
                };
                $formatter.write_str(&words.join(" "))
            }
        }
    };
}

pub mod builtin;
pub mod bytes;
pub mod code;
pub mod expr;
pub mod foreign;
pub mod ids;
pub mod image;
pub mod language;
pub mod memory;
pub mod numeric;
pub mod prelude;
pub mod reach;
pub mod run_world;
pub mod session;
pub mod span;
pub mod toml;
pub mod types;
pub mod verify;
