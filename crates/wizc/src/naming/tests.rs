mod metering;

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
