use crate::sha256::sha256_hex;

pub const PACKAGE_FILE: &str = "wzi.toml";

pub fn is_digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// SHA-256 over the listing `path\0sha256(content)\n`, `files` sorted by path bytes.
pub fn tree_digest(files: &[(String, Vec<u8>)]) -> String {
    let mut listing = Vec::new();
    for (path, content) in files {
        listing.extend_from_slice(path.as_bytes());
        listing.push(0);
        listing.extend_from_slice(sha256_hex(content).as_bytes());
        listing.push(b'\n');
    }
    sha256_hex(&listing)
}

const DEVICE_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Why `name` is not a file name every supported host accepts.
pub fn portable(name: &str) -> Result<(), String> {
    if let Some(bad) = name
        .chars()
        .find(|c| c.is_control() || r#"\:<>"|?*"#.contains(*c))
    {
        return Err(format!("it contains {}", bad.escape_debug()));
    }
    if name.ends_with(['.', ' ']) {
        return Err("it ends in a dot or a space".to_string());
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    if DEVICE_NAMES
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device))
    {
        return Err(format!("`{stem}` is a reserved device name on Windows"));
    }
    Ok(())
}

pub const MAX_LIST: usize = 64;
pub const MAX_NAME_BYTES: usize = 64;

pub fn is_variable(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first == '_' || first.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
        && name.len() <= MAX_NAME_BYTES
}

pub fn is_tool(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c == '_' || c == '-' || c == '.' || c.is_ascii_alphanumeric())
}

pub fn path_problem(path: &str, glob: bool) -> Option<String> {
    if path.is_empty() || path.len() > 512 {
        return Some("it is empty or longer than 512 bytes".to_string());
    }
    let parts: Vec<&str> = path.split('/').collect();
    for (at, part) in parts.iter().enumerate() {
        if matches!(*part, "" | "." | "..") {
            return Some(format!(
                "`{part}` is not a name; write a relative path of names"
            ));
        }
        if part.contains('*') && !(glob && at + 1 == parts.len()) {
            return Some("`*` is allowed only in the last name of an input pattern".to_string());
        }
        if let Err(why) = portable(&part.replace('*', "x")) {
            return Some(format!("`{part}`: {why}"));
        }
    }
    if parts[0].eq_ignore_ascii_case(".wzi") {
        return Some("`.wzi` belongs to the toolchain".to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_digest_is_the_hash_of_its_sorted_listing() {
        let files = vec![
            ("src/main.wzi".to_string(), b"fn main() {}".to_vec()),
            ("wzi.toml".to_string(), b"x".to_vec()),
        ];
        let mut listing = Vec::new();
        listing.extend_from_slice(b"src/main.wzi\0");
        listing.extend_from_slice(sha256_hex(b"fn main() {}").as_bytes());
        listing.extend_from_slice(b"\nwzi.toml\0");
        listing.extend_from_slice(sha256_hex(b"x").as_bytes());
        listing.push(b'\n');
        assert_eq!(tree_digest(&files), sha256_hex(&listing));
    }
}
