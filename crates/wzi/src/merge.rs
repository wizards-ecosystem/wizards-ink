use std::path::Path;
use std::process::ExitCode;

use super::{Format, fail, output, same_path};

pub(super) fn merge(base: &Path, ours: &Path, theirs: &Path, out: Option<&Path>) -> ExitCode {
    let read = |path: &Path| match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) => Err(format!("{}: {error}", path.display())),
    };
    let sides = read(base).and_then(|base| {
        read(ours).and_then(|ours| read(theirs).map(|theirs| (base, ours, theirs)))
    });
    let (base_text, ours_text, theirs_text) = match sides {
        Ok(sides) => sides,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::FAILURE;
        }
    };
    let target = out.unwrap_or(ours);
    let target_is_ours =
        same_path(target, ours) || same_file::is_same_file(target, ours).is_ok_and(|same| same);
    let expected = target_is_ours.then_some(ours_text.as_bytes());
    match wizc::merge::merge(&base_text, &ours_text, &theirs_text) {
        Ok(wizc::merge::Outcome::Merged(text)) => {
            if publish_merge(target, text.as_bytes(), expected) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        // Declining is not the same as doing nothing. Git marks the path
        // unmerged and then leaves whatever the driver wrote, so a driver
        // that writes nothing hands back a clean-looking file with the other
        // branch's work missing from it. A file the fallback resolves is a
        // success, so the reason for declining is said only when it is left.
        Ok(wizc::merge::Outcome::Conflict(why)) => {
            let (text, clean) = fallback_merge(base, ours, theirs, &ours_text, &theirs_text);
            if !publish_merge(target, &text, expected) {
                return ExitCode::FAILURE;
            }
            if clean {
                ExitCode::SUCCESS
            } else {
                eprintln!("wzi merge: {why}. Left for you to resolve");
                ExitCode::FAILURE
            }
        }
        Err(error) => fail(Format::Human, error),
    }
}

fn publish_merge(target: &Path, text: &[u8], expected: Option<&[u8]>) -> bool {
    match output::publish(target, text, expected) {
        Ok(publication) => {
            publication.report();
            true
        }
        Err(failure) => {
            eprintln!("error: {}", failure.message());
            false
        }
    }
}

fn fallback_merge(
    base: &Path,
    ours: &Path,
    theirs: &Path,
    ours_text: &str,
    theirs_text: &str,
) -> (Vec<u8>, bool) {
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
        Ok(merged) if merged.status.success() => {
            if !merged.stderr.is_empty() {
                eprint!("{}", String::from_utf8_lossy(&merged.stderr));
            }
            (merged.stdout, true)
        }
        Ok(merged)
            if merged
                .status
                .code()
                .is_some_and(|code| (1..=127).contains(&code))
                && !merged.stdout.is_empty() =>
        {
            if !merged.stderr.is_empty() {
                eprint!("{}", String::from_utf8_lossy(&merged.stderr));
            }
            (merged.stdout, false)
        }
        Ok(merged) => {
            eprintln!(
                "wzi merge: git merge-file failed with {}: {}",
                merged.status,
                String::from_utf8_lossy(&merged.stderr).trim()
            );
            (whole_file_markers(ours_text, theirs_text), false)
        }
        Err(error) => {
            eprintln!("wzi merge: git merge-file is unavailable: {error}");
            (whole_file_markers(ours_text, theirs_text), false)
        }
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

/// Text with a trailing newline, so a conflict marker starts its own line.
fn ending(text: &str) -> String {
    if text.ends_with('\n') {
        text.to_string()
    } else {
        format!("{text}\n")
    }
}
