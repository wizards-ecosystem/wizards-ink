//! A paragraph claiming a proof names its evidence class.
//! [ADR-0042](../../../docs/decisions/0042-theory-sequencing.md) §3.

use std::path::{Path, PathBuf};

/// Words never ordinary English; `sound`, `proven` and `guarantees` are too common to list.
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

/// The six classes of ADR-0125 in backticks, and `cited` for a result someone else published.
const CLASSES: &[&str] = &[
    "`implemented`",
    "`tested`",
    "`specified`",
    "`argued`",
    "`mechanized`",
    "`assumed`",
    "`cited`",
];

/// Claims without a class per file: empty, and the shape stays so a new one has nowhere to land.
const OUTSTANDING: &[(&str, usize)] = &[];

fn outstanding(file: &str) -> usize {
    OUTSTANDING
        .iter()
        .find(|(name, _)| *name == file)
        .map_or(0, |(_, count)| *count)
}

/// The rule is about claims Wizzy makes; `research/README.md` calls itself the evidence trail.
fn is_citation(path: &Path) -> bool {
    path.components()
        .any(|part| part.as_os_str() == "research" || part.as_os_str() == "review-2026-08-24.md")
}

fn without_code(para: &str) -> String {
    let mut prose = String::new();
    let mut inside = false;
    for part in para.split('`') {
        if !inside {
            prose.push_str(part);
        }
        inside = !inside;
    }
    prose
}

fn docs() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
    let mut files = Vec::new();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|extension| extension == "md")
                && !is_citation(&path)
            {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

fn mentions(haystack: &str, word: &str) -> bool {
    let mut from = 0;
    while let Some(at) = haystack[from..].find(word) {
        let start = from + at;
        let end = start + word.len();
        let before = haystack[..start].chars().next_back();
        let after = haystack[end..].chars().next();
        let boundary = |neighbor: Option<char>| {
            !neighbor.is_some_and(|character| character.is_alphanumeric() || character == '_')
        };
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
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        let mut here: Vec<String> = Vec::new();
        let lower = text.to_lowercase();
        // A paragraph, because these files are hard-wrapped and a sentence spans lines.
        let paragraphs: Vec<&str> = lower.split("\n\n").collect();
        for (number, para) in paragraphs.iter().enumerate() {
            // A word in backticks is being named: this paragraph's own vocabulary lists it.
            let prose = without_code(para);
            let claimed: Vec<&str> = CLAIMS
                .iter()
                .copied()
                .filter(|word| mentions(&prose, word))
                .collect();
            // A note directly beneath a claim is the same place: the form a supersession takes.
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
                "{file}: {} left, OUTSTANDING still says {allowed}: lower it",
                here.len()
            ));
        }
    }
    assert!(
        unnamed.is_empty(),
        "ADR-0042 §3: a guarantee names its class (`specified`, `argued`, \
         `mechanized` or `assumed`) in the paragraph that claims it.\n{}",
        unnamed.join("\n")
    );
    assert!(
        improved.is_empty(),
        "the ratchet only turns one way, and it has turned:\n{}",
        improved.join("\n")
    );
}
