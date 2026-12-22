use std::path::Path;
use std::process::ExitCode;

use wizexec::io::io_reason;

use super::{Format, edit, fail};
use wizhost::console::{self, eout, eoutln};

pub(super) fn merge(base: &Path, ours: &Path, theirs: &Path, out: Option<&Path>) -> ExitCode {
    let read = |path: &Path| {
        std::fs::read(path)
            .and_then(wizexec::io::utf8)
            .map_err(|error| format!("{}: {}", path.display(), io_reason(&error)))
    };
    let sides = read(base).and_then(|base| {
        read(ours).and_then(|ours| read(theirs).map(|theirs| (base, ours, theirs)))
    });
    let (base_text, ours_text, theirs_text) = match sides {
        Ok(sides) => sides,
        Err(message) => return console::exit(eoutln!("error: {message}"), ExitCode::FAILURE),
    };
    let target = out.unwrap_or(ours);
    let target_is_ours = same_file::is_same_file(target, ours).is_ok_and(|same| same);
    let expected = target_is_ours.then_some(ours_text.as_bytes());
    let level = match super::package_level(ours) {
        Ok(level) => level,
        Err(error) => return fail(Format::Human, error),
    };
    match wizc::merge::merge(&base_text, &ours_text, &theirs_text, level) {
        Ok(wizc::merge::Outcome::Merged(text)) => {
            match edit::publish(target, text.as_bytes(), expected) {
                Ok(()) => ExitCode::SUCCESS,
                Err(failure) => fail(Format::Human, failure),
            }
        }
        // Git keeps what the driver wrote on an unmerged path, so declining must still write the fallback.
        Ok(wizc::merge::Outcome::Conflict(reason)) => {
            let Fallback { text, clean, notes } =
                fallback_merge(base, ours, theirs, &ours_text, &theirs_text);
            if let Err(failure) = edit::publish(target, &text, expected) {
                return fail(Format::Human, failure);
            }
            let written = eout!("{notes}");
            if clean {
                console::exit(written, ExitCode::SUCCESS)
            } else {
                console::exit(
                    written.and_then(|()| eoutln!("wzi merge: {reason}. Left for you to resolve")),
                    ExitCode::FAILURE,
                )
            }
        }
        Err(error) => fail(Format::Human, error),
    }
}

struct Fallback {
    text: Vec<u8>,
    clean: bool,
    notes: String,
}

fn fallback_merge(
    base: &Path,
    ours: &Path,
    theirs: &Path,
    ours_text: &str,
    theirs_text: &str,
) -> Fallback {
    let merged = std::process::Command::new("git")
        .arg("merge-file")
        .arg("--stdout")
        .arg("-L")
        .arg("ours")
        .arg("-L")
        .arg("base")
        .arg("-L")
        .arg("theirs")
        .arg(ours)
        .arg(base)
        .arg(theirs)
        .output();
    match merged {
        Ok(merged)
            if merged.status.success()
                || (merged
                    .status
                    .code()
                    .is_some_and(|code| (1..=127).contains(&code))
                    && !merged.stdout.is_empty()) =>
        {
            Fallback {
                clean: merged.status.success(),
                notes: String::from_utf8_lossy(&merged.stderr).into_owned(),
                text: merged.stdout,
            }
        }
        Ok(merged) => Fallback {
            text: whole_file_markers(ours_text, theirs_text),
            clean: false,
            notes: format!(
                "wzi merge: git merge-file failed with {}: {}
",
                merged.status,
                String::from_utf8_lossy(&merged.stderr).trim()
            ),
        },
        Err(error) => Fallback {
            text: whole_file_markers(ours_text, theirs_text),
            clean: false,
            notes: format!(
                "wzi merge: git merge-file is unavailable: {}
",
                io_reason(&error)
            ),
        },
    }
}

fn whole_file_markers(ours: &str, theirs: &str) -> Vec<u8> {
    format!(
        "<<<<<<< ours\n{}=======\n{}>>>>>>> theirs\n",
        ending(ours),
        ending(theirs),
    )
    .into_bytes()
}

// A conflict marker starts its own line.
fn ending(text: &str) -> String {
    if text.ends_with('\n') {
        text.to_string()
    } else {
        format!("{text}\n")
    }
}
