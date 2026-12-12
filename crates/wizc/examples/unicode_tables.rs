use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use unicode_width::UnicodeWidthStr as _;

const MARKER: &str = "// Generated from unicode-width ";
const LAST: u32 = 0x10_FFFF;

/// A code point or inclusive range, `None` for the catch-all, with its columns and state.
type Arm = (Option<(u32, u32)>, (u32, u32));

fn main() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let version = locked_version(&read(&crate_dir.join("../../Cargo.lock")));
    let source = registry(&version).join("src/gen");
    let tables = read(&source.join("tables.rs"));
    let lookup = read(&source.join("lookup.rs"));
    let props = read(&source.join("props.rs"));
    let infos = width_infos(&read(&source.join("width_info.rs")));

    let root = numbers(static_body(&tables, "WIDTH_ROOT"));
    let middle = sub_tables(static_body(&tables, "WIDTH_MIDDLE"));
    let leaves = sub_tables(static_body(&tables, "WIDTH_LEAVES"));
    let special = special_cases(function(&lookup, "lookup_width"), &infos);
    let width = |code: u32| -> (u32, u32) {
        let middle_at = root[(code >> 13) as usize];
        let leaf_at = middle[middle_at as usize][(code >> 7 & 0x3f) as usize];
        let packed = leaves[leaf_at as usize][(code >> 2 & 0x1f) as usize];
        let columns = packed >> (2 * (code & 3)) & 3;
        if columns < 3 {
            return (columns, 0);
        }
        special
            .iter()
            .find(|(range, _)| range.is_none_or(|(low, high)| (low..=high).contains(&code)))
            .map(|(_, found)| *found)
            .expect("a catch-all arm")
    };
    for code in 0..=LAST {
        if let Some(c) = char::from_u32(code) {
            let measured = c.to_string().width();
            assert_eq!(
                width(code).0 as usize,
                measured,
                "the parsed table disagrees with unicode-width at U+{code:04X}"
            );
        }
    }

    let presentation_leaves = sub_tables(static_body(&tables, "EMOJI_PRESENTATION_LEAVES"));
    let presentation_at = leaf_map(function(&props, "starts_emoji_presentation_seq"));
    let emoji_presentation = |code: u32| {
        presentation_at.get(&(code >> 10)).is_some_and(|leaf| {
            let byte = presentation_leaves[leaf.parse::<usize>().expect("a leaf index")]
                [(code >> 3 & 0x7f) as usize];
            byte >> (code & 7) & 1 == 1
        })
    };
    let text_presentation = ranged_leaves(
        &tables,
        &props,
        "starts_non_ideographic_text_presentation_seq",
    );
    let modifier_base = ranged_leaves(&tables, &props, "is_emoji_modifier_base");
    let non_transparent: Vec<(u32, u32)> =
        numbers(static_body(&tables, "NON_TRANSPARENT_ZERO_WIDTHS"))
            .chunks(6)
            .map(|six| {
                (
                    six[0] | six[1] << 8 | six[2] << 16,
                    six[3] | six[4] << 8 | six[5] << 16,
                )
            })
            .collect();

    let mut runs = Vec::new();
    let mut previous = None;
    for code in 0..=LAST {
        let (columns, state) = width(code);
        if previous != Some((columns, state)) {
            runs.push(u64::from(code) * 0x40000 + u64::from(state) * 4 + u64::from(columns));
            previous = Some((columns, state));
        }
    }

    let mut out = format!(
        "{MARKER}{version}'s tables: `cargo run -p wizc --example unicode_tables`\n\
         // rewrites them from the version Cargo.lock pins. A run starts at a code point and holds its\n\
         // width and state until the next one: first * 0x40000 + state * 4 + width. The sets are sorted\n\
         // boundaries.\n"
    );
    let non_transparent_zero = |code: u32| {
        non_transparent
            .iter()
            .any(|&(low, high)| (low..=high).contains(&code))
    };
    let sets: [(&str, &dyn Fn(u32) -> bool); 4] = [
        ("emoji_presentation", &emoji_presentation),
        ("text_presentation", &text_presentation),
        ("modifier_base", &modifier_base),
        ("non_transparent_zero", &non_transparent_zero),
    ];
    list(&mut out, "runs", &runs);
    for (name, member) in sets {
        out.push('\n');
        list(&mut out, name, &boundaries(member));
    }

    let path = crate_dir.join("src/standard/unicode.wzi");
    let current = read(&path);
    let kept = current
        .find(MARKER)
        .expect("the generated tables' first line");
    std::fs::write(&path, format!("{}{out}", &current[..kept]))
        .unwrap_or_else(|error| panic!("cannot write {}: {error}", path.display()));
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
}

fn locked_version(lock: &str) -> String {
    let versions: Vec<&str> = lock
        .split("[[package]]")
        .filter(|package| package.contains("\nname = \"unicode-width\"\n"))
        .filter_map(|package| package.split("\nversion = \"").nth(1)?.split('"').next())
        .collect();
    match versions.as_slice() {
        [version] => (*version).to_string(),
        _ => panic!("Cargo.lock pins unicode-width {versions:?}, not one version"),
    }
}

fn registry(version: &str) -> PathBuf {
    let home = std::env::var_os("CARGO_HOME").map_or_else(
        || {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(|home| PathBuf::from(home).join(".cargo"))
                .expect("CARGO_HOME or a home directory")
        },
        PathBuf::from,
    );
    let wanted = format!("unicode-width-{version}");
    let indexes = std::fs::read_dir(home.join("registry/src"))
        .unwrap_or_else(|error| panic!("cannot list {}: {error}", home.display()));
    indexes
        .filter_map(|index| Some(index.ok()?.path().join(&wanted)))
        .find(|candidate| candidate.is_dir())
        .unwrap_or_else(|| panic!("{wanted} is not in the cargo registry: run `cargo fetch`"))
}

/// The initializer of `static NAME`, from its `=` to the line that closes it.
fn static_body<'source>(source: &'source str, name: &str) -> &'source str {
    let start = source
        .find(&format!("static {name}:"))
        .unwrap_or_else(|| panic!("no static {name}"));
    let body = &source[start..];
    let body = &body[body.find('=').expect("an initializer")..];
    let end = ["\n];", "\n]);"]
        .iter()
        .filter_map(|close| body.find(close))
        .min()
        .expect("a closing bracket");
    &body[..end]
}

fn function<'source>(source: &'source str, name: &str) -> &'source str {
    let start = source
        .find(&format!("fn {name}("))
        .unwrap_or_else(|| panic!("no fn {name}"));
    let body = &source[start..];
    &body[..body.find("\n}\n").expect("a closing brace")]
}

/// Every integer literal in `text`, in order.
fn numbers(text: &str) -> Vec<u32> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter_map(|word| match word.strip_prefix("0x") {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => word.parse().ok(),
        })
        .collect()
}

/// The sub-arrays of a nested table, leaving out those only the `cjk` feature compiles.
fn sub_tables(body: &str) -> Vec<Vec<u32>> {
    let mut tables = Vec::new();
    let mut gated = false;
    let mut current: Option<Vec<u32>> = None;
    for line in body.lines().map(str::trim) {
        if line.starts_with("#[cfg(feature = \"cjk\")]") {
            gated = true;
        } else if line == "[" {
            current = Some(Vec::new());
        } else if line == "]," {
            let finished = current.take().expect("an open sub-table");
            if !std::mem::take(&mut gated) {
                tables.push(finished);
            }
        } else if let Some(open) = &mut current {
            open.extend(numbers(line));
        }
    }
    tables
}

fn width_infos(source: &str) -> HashMap<String, u32> {
    source
        .lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("pub(crate) const ")?;
            let (name, value) = rest.split_once(": Self = Self(")?;
            let value = value.strip_suffix(");")?;
            let value = match value.strip_prefix("0b") {
                Some(bits) => u32::from_str_radix(bits, 2).ok()?,
                None => value.parse().ok()?,
            };
            Some((name.to_string(), value))
        })
        .collect()
}

/// The arms `lookup_width` gives a code point its packed table marks as special.
fn special_cases(body: &str, infos: &HashMap<String, u32>) -> Vec<Arm> {
    body.lines()
        .filter_map(|line| {
            let (pattern, result) = line.trim().split_once(" => (")?;
            let (columns, info) = result.strip_suffix("),")?.split_once(", WidthInfo::")?;
            let found = (columns.parse().ok()?, infos[info]);
            let code = |text: &str| {
                let hex = text.strip_prefix("'\\u{")?.strip_suffix("}'")?;
                u32::from_str_radix(hex, 16).ok()
            };
            let range = match pattern.split_once("..=") {
                _ if pattern == "_" => None,
                Some((low, high)) => Some((code(low)?, code(high)?)),
                None => Some((code(pattern)?, code(pattern)?)),
            };
            Some((range, found))
        })
        .collect()
}

/// A property function's first level: the high bits of a code point to the leaf it names.
fn leaf_map(body: &str) -> HashMap<u32, String> {
    body.lines()
        .filter_map(|line| {
            let (bits, leaf) = line.trim().split_once(" => ")?;
            let bits = u32::from_str_radix(bits.strip_prefix("0x")?, 16).ok()?;
            Some((
                bits,
                leaf.strip_suffix(',')?.trim_start_matches('&').to_string(),
            ))
        })
        .collect()
}

/// A property held as leaves of inclusive low-byte ranges under the code point's high bits.
fn ranged_leaves(tables: &str, props: &str, name: &str) -> impl Fn(u32) -> bool {
    let leaves: HashMap<u32, Vec<(u32, u32)>> = leaf_map(function(props, name))
        .into_iter()
        .map(|(bits, leaf)| {
            let pairs = numbers(static_body(tables, &leaf))
                .chunks(2)
                .map(|pair| (pair[0], pair[1]))
                .collect();
            (bits, pairs)
        })
        .collect();
    move |code| {
        leaves.get(&(code >> 8)).is_some_and(|pairs| {
            pairs
                .iter()
                .any(|&(low, high)| (low..=high).contains(&(code & 0xff)))
        })
    }
}

/// Where membership changes: each even entry starts a run of members and the next one ends it.
fn boundaries(member: &dyn Fn(u32) -> bool) -> Vec<u64> {
    let mut out = Vec::new();
    let mut inside = false;
    for code in 0..=LAST + 1 {
        let now = code <= LAST && member(code);
        if now != inside {
            out.push(u64::from(code));
            inside = now;
        }
    }
    out
}

fn list(out: &mut String, name: &str, values: &[u64]) {
    let _ = writeln!(out, "let {name}: List<Int> =\n    [");
    for value in values {
        let _ = writeln!(out, "        {value},");
    }
    out.push_str("    ]\n");
}
