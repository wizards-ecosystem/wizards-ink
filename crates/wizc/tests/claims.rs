//! A guarantee names its evidence class where it is claimed.
//!
//! [ADR-0042](../../../docs/decisions/0042-theory-sequencing.md) §3. The rule
//! it replaced — "each theorem lands before or with the feature it guarantees"
//! — was a rule about sequencing enforced by whoever remembered, and it went
//! unnoticed for a version and a half. A rule about prose enforced by whoever
//! remembers is the same rule in a smaller font, so this is the check: a
//! paragraph that claims something is proven says which kind of evidence it
//! has, or the build fails.

use std::path::{Path, PathBuf};

/// Words that are never ordinary English about a language.
///
/// Deliberately short, and every entry earns its place. `sound` names
/// theorems and appears in citations constantly; `proven` is how one writes
/// "production-proven engine" and "Go's proven model"; `guarantees` is how
/// one says a compiler checks something. A rule that cries wolf is one people
/// learn to silence, and the words left here cannot be said by accident.
const CLAIMS: &[&str] = &[
    "mechanized",
    "mechanised",
    "machine-checked",
    "noninterference",
    "race-free",
    "race freedom",
    "deadlock-free",
    "deadlock freedom",
];

/// The four classes, as ADR-0042 defines them, written in backticks — and
/// `cited`, which is not a class but the answer to a different question: this
/// sentence is about a result someone else published, so Wizzy is not claiming
/// anything and has no class to name.
const CLASSES: &[&str] = &[
    "`specified`",
    "`argued`",
    "`mechanized`",
    "`assumed`",
    "`cited`",
];

/// Claims written before the rule existed, and how many are left in each file.
///
/// Empty, and the shape stays: a ratchet that has reached zero is the only kind
/// worth keeping, because the next claim written without a class has nowhere to
/// land. Adding a file here is allowed and is a debt; the test says so when one
/// improves, so a number can never quietly stop shrinking.
const OUTSTANDING: &[(&str, usize)] = &[];

fn outstanding(file: &str) -> usize {
    OUTSTANDING
        .iter()
        .find(|(name, _)| *name == file)
        .map_or(0, |(_, count)| *count)
}

/// Where the corpus records what other people published.
///
/// The rule is about claims Wizzy makes. A paper that proved something is a
/// fact about that paper, and `research/README.md` already calls itself the
/// evidence trail.
fn is_citation(path: &Path) -> bool {
    path.components()
        .any(|part| part.as_os_str() == "research" || part.as_os_str() == "review-2026-08-24.md")
}

/// The paragraph with its inline code spans removed.
fn without_code(para: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for part in para.split('`') {
        if !inside {
            out.push_str(part);
        }
        inside = !inside;
    }
    out
}

fn docs() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "md") && !is_citation(&path) {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// Whether a word appears as a word, rather than inside a longer one.
fn mentions(haystack: &str, word: &str) -> bool {
    let mut from = 0;
    while let Some(at) = haystack[from..].find(word) {
        let start = from + at;
        let end = start + word.len();
        let before = haystack[..start].chars().next_back();
        let after = haystack[end..].chars().next();
        let boundary = |c: Option<char>| !c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        if boundary(before) && boundary(after) {
            return true;
        }
        from = end;
    }
    false
}

#[test]
fn a_guarantee_names_its_evidence() {
    let mut unnamed: Vec<String> = Vec::new();
    let mut improved: Vec<String> = Vec::new();
    for path in docs() {
        let text = std::fs::read_to_string(&path).expect("readable doc");
        // Keyed by path, not by name: three directories have a README.
        let file = path
            .components()
            .rev()
            .take(2)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        let mut here: Vec<String> = Vec::new();
        let lower = text.to_lowercase();
        // A paragraph, not a line: these files are hard-wrapped, and a
        // sentence is spread over several lines.
        let paragraphs: Vec<&str> = lower.split("\n\n").collect();
        for (number, para) in paragraphs.iter().enumerate() {
            // A word in backticks is being named, not claimed: this very
            // paragraph lists the vocabulary, and the rule that defines a
            // rule must live under it.
            let prose = without_code(para);
            let claimed: Vec<&str> = CLAIMS
                .iter()
                .copied()
                .filter(|word| mentions(&prose, word))
                .collect();
            // A note attached directly beneath a claim is where the reader
            // reads it, so it counts as the same place: that is the form a
            // supersession takes, and the class belongs with the correction
            // rather than inside text nobody may edit.
            let attached = paragraphs
                .get(number + 1)
                .filter(|next| next.trim_start().starts_with('>'));
            let named = |text: &str| CLASSES.iter().any(|class| text.contains(class));
            if claimed.is_empty() || named(para) || attached.is_some_and(|next| named(next)) {
                continue;
            }
            here.push(format!(
                "{file}: paragraph {number} claims {claimed:?} and names no evidence class"
            ));
        }
        let allowed = outstanding(&file);
        if here.len() > allowed {
            unnamed.extend(here.into_iter().skip(allowed));
        } else if here.len() < allowed {
            improved.push(format!(
                "{file}: {} left, OUTSTANDING still says {allowed} — lower it",
                here.len()
            ));
        }
    }
    assert!(
        unnamed.is_empty(),
        "ADR-0042 §3: a guarantee names its class — `specified`, `argued`, \
         `mechanized` or `assumed` — in the paragraph that claims it.\n{}",
        unnamed.join("\n")
    );
    assert!(
        improved.is_empty(),
        "the ratchet only turns one way, and it has turned:\n{}",
        improved.join("\n")
    );
}
