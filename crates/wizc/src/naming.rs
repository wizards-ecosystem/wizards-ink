use crate::syntax::token;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NameClass {
    Snake,
    Binder,
    UpperCamel,
}

pub fn is_canonical(name: &str, class: NameClass) -> bool {
    match class {
        NameClass::Snake => is_snake(name),
        NameClass::Binder => name
            .strip_prefix('_')
            .map_or_else(|| is_snake(name), |rest| !rest.is_empty() && is_snake(rest)),
        NameClass::UpperCamel => is_upper_camel(name),
    }
}

pub fn canonicalize(name: &str, class: NameClass) -> Option<String> {
    let leading_underscore = class == NameClass::Binder && name.starts_with('_');
    let body = if leading_underscore { &name[1..] } else { name };
    let words = words(body)?;
    if words.is_empty() {
        return None;
    }

    let mut rendered = match class {
        NameClass::Snake | NameClass::Binder => words.join("_"),
        NameClass::UpperCamel => words
            .iter()
            .map(|word| {
                let mut chars = word.chars();
                let mut out = String::new();
                if let Some(first) = chars.next() {
                    out.push(first.to_ascii_uppercase());
                    out.extend(chars);
                }
                out
            })
            .collect(),
    };
    if leading_underscore {
        rendered.insert(0, '_');
    }
    if !is_canonical(&rendered, class) || token::keyword(&rendered).is_some() {
        return None;
    }
    Some(rendered)
}

fn is_snake(name: &str) -> bool {
    !name.is_empty()
        && name.split('_').all(|word| {
            let mut chars = word.chars();
            chars.next().is_some_and(|c| c.is_ascii_lowercase())
                && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

fn is_upper_camel(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_uppercase() {
        return false;
    }
    let mut previous_upper = true;
    for current in chars {
        if !current.is_ascii_alphanumeric() || current.is_ascii_uppercase() && previous_upper {
            return false;
        }
        previous_upper = current.is_ascii_uppercase();
    }
    true
}

fn words(name: &str) -> Option<Vec<String>> {
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let mut words: Vec<String> = Vec::new();
    for piece in name.split('_') {
        if piece.is_empty() {
            continue;
        }
        if piece.chars().all(|c| c.is_ascii_digit()) {
            let previous = words.last_mut()?;
            previous.push_str(piece);
            continue;
        }

        let chars: Vec<char> = piece.chars().collect();
        let mut start = 0;
        for index in 1..chars.len() {
            let current = chars[index];
            let previous = chars[index - 1];
            let next_lower = chars
                .get(index + 1)
                .is_some_and(|next| next.is_ascii_lowercase());
            let lower_to_upper = previous.is_ascii_lowercase() && current.is_ascii_uppercase();
            let acronym_to_word = previous.is_ascii_uppercase()
                && current.is_ascii_uppercase()
                && next_lower
                && index - start > 1;
            if lower_to_upper || acronym_to_word {
                push_word(&chars[start..index], &mut words);
                start = index;
            }
        }
        push_word(&chars[start..], &mut words);
    }
    Some(words)
}

fn push_word(chars: &[char], words: &mut Vec<String>) {
    let word: String = chars
        .iter()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if !word.is_empty() {
        words.push(word);
    }
}

#[cfg(test)]
mod tests {
    use super::{NameClass, canonicalize, is_canonical};

    #[test]
    fn exact_name_classes() {
        for name in ["a", "sha256", "http2_server", "parse_url"] {
            assert!(is_canonical(name, NameClass::Snake), "{name}");
        }
        for name in ["_a", "_sha256", "http2_server"] {
            assert!(is_canonical(name, NameClass::Binder), "{name}");
        }
        for name in ["T", "E9", "Uuid", "HttpClient", "Http2Client"] {
            assert!(is_canonical(name, NameClass::UpperCamel), "{name}");
        }
        for name in ["_name", "foo_2", "parseURL", "foo__bar"] {
            assert!(!is_canonical(name, NameClass::Snake), "{name}");
        }
        for name in ["_", "__name", "_Name", "Name"] {
            assert!(!is_canonical(name, NameClass::Binder), "{name}");
        }
        for name in ["HTTPClient", "UUID", "Foo_Bar", "foo", "AB"] {
            assert!(!is_canonical(name, NameClass::UpperCamel), "{name}");
        }
    }

    #[test]
    fn one_canonicalizer_renders_both_classes() {
        for (written, upper, snake) in [
            ("HTTPClient", "HttpClient", "http_client"),
            ("parseURL", "ParseUrl", "parse_url"),
            ("UUID", "Uuid", "uuid"),
            ("XMLReader", "XmlReader", "xml_reader"),
            ("IPv6", "Ipv6", "ipv6"),
            ("foo_2", "Foo2", "foo2"),
        ] {
            assert_eq!(
                canonicalize(written, NameClass::UpperCamel).as_deref(),
                Some(upper)
            );
            assert_eq!(
                canonicalize(written, NameClass::Snake).as_deref(),
                Some(snake)
            );
        }
        assert_eq!(
            canonicalize("_Name", NameClass::Binder).as_deref(),
            Some("_name")
        );
    }

    #[test]
    fn canonicalizer_refuses_empty_and_reserved_results() {
        assert_eq!(canonicalize("___", NameClass::Snake), None);
        assert_eq!(canonicalize("For", NameClass::Snake), None);
        assert_eq!(
            canonicalize("foo", NameClass::UpperCamel).as_deref(),
            Some("Foo")
        );
    }
}
