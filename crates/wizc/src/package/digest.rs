use crate::sha256::sha256_hex;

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
pub(super) fn portable(name: &str) -> Result<(), String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fips_180_4_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(
            sha256_hex(
                b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu"
            ),
            "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1"
        );
        assert_eq!(
            sha256_hex(&vec![b'a'; 1_000_000]),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn every_padding_length_matches_the_reference_digest() {
        let reference = [
            (
                55,
                "9f4390f8d30c2dd92ec9f095b65e2b9ae9b0a925a5258e241c9f1e910f734318",
            ),
            (
                56,
                "b35439a4ac6f0948b6d6f9e3c6af0f5f590ce20f1bde7090ef7970686ec6738a",
            ),
            (
                64,
                "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb",
            ),
        ];
        for (length, expected) in reference {
            assert_eq!(sha256_hex(&vec![b'a'; length]), expected, "length {length}");
        }
    }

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
