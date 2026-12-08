use std::path::Path;
use std::process::ExitCode;

use wizc::api::{
    DefinitionHash, DiffCertificate, InterfaceDiff, InterfaceError, PublicInterface,
    RetireWithRequest, Session,
};
use wizc::compiler_control::{CompilerAnswer, CompilerError, CompilerProfile, CompilerRequest};

use super::{Failure, Format, compiler, console, fail, fail_request, open_session_with_request};

pub(super) fn interface(file: Option<&Path>, json: bool, offline: bool) -> ExitCode {
    run(
        json,
        offline,
        &[file],
        |request, sessions| sessions[0].public_interface_with_request(request),
        |output, interface: &PublicInterface| {
            if interface.items.is_empty() {
                return output.push_str("no public items: nothing here is marked `pub`\n");
            }
            let mut current = "";
            for item in &interface.items {
                if item.module != current {
                    current = &item.module;
                    output.push_format(format_args!("{current}\n"))?;
                }
                output.push_format(format_args!(
                    "  {} {}{}",
                    item.kind,
                    item.name,
                    flat(&item.signature)
                ))?;
                if let Some(uses) = &item.uses {
                    let ceiling = if uses.is_empty() {
                        "authority-free".to_string()
                    } else {
                        format!("uses {}", uses.join(", "))
                    };
                    output.push_format(format_args!("; {ceiling}"))?;
                }
                if let Some(fip) = item.fip {
                    output.push_str(if fip { "; fip" } else { "; not fip" })?;
                }
                output.push_format(format_args!(
                    "; {}:{}\n",
                    item.def_hash.scheme, item.def_hash.sha256
                ))?;
            }
            Ok(())
        },
    )
}

pub(super) fn interface_diff(base: &Path, file: &Path, json: bool, offline: bool) -> ExitCode {
    run(
        json,
        offline,
        &[Some(base), Some(file)],
        |request, sessions| {
            wizc::api::interface_diff_with_request(request, &sessions[0], &sessions[1])
        },
        |output, diff: &InterfaceDiff| {
            output.push_format(format_args!("verdict: {}\n", diff.verdict))?;
            for change in &diff.changes {
                output.push_format(format_args!(
                    "  {} {}.{}: {:?} {:?}: {} -> {}",
                    change.kind,
                    change.module,
                    change.name,
                    change.clause,
                    change.direction,
                    flat(change.before.as_deref().unwrap_or_default()),
                    flat(change.after.as_deref().unwrap_or_default())
                ))?;
                match change.verdict {
                    Some(verdict) => output.push_format(format_args!("     {verdict}\n"))?,
                    None => output.push_str("     displayed only\n")?,
                }
            }
            Ok(())
        },
    )
}

pub(super) fn diff_certificate(base: &Path, file: &Path, json: bool, offline: bool) -> ExitCode {
    run(
        json,
        offline,
        &[Some(base), Some(file)],
        |request, sessions| {
            wizc::api::diff_certificate_with_request(request, &sessions[0], &sessions[1])
        },
        |output, certificate: &DiffCertificate| {
            output.push_format(format_args!("{}\n", certificate.sentence))
        },
    )
}

pub(super) fn def_hash(file: Option<&Path>, json: bool, offline: bool) -> ExitCode {
    run(
        json,
        offline,
        &[file],
        |request, sessions| sessions[0].def_hashes_with_request(request),
        |output, rows: &Vec<DefinitionHash>| {
            for row in rows {
                output.push_format(format_args!(
                    "{}.{} {}:{}\n",
                    row.module, row.name, row.def_hash.scheme, row.def_hash.sha256
                ))?;
            }
            Ok(())
        },
    )
}

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn run<T: serde::Serialize + RetireWithRequest>(
    json: bool,
    offline: bool,
    files: &[Option<&Path>],
    query: impl FnOnce(&CompilerRequest, &[Session]) -> Result<T, InterfaceError>,
    render: impl FnOnce(&mut CompilerAnswer<'_>, &T) -> Result<(), CompilerError>,
) -> ExitCode {
    let request = CompilerRequest::new(CompilerProfile::default());
    let format = Format::of(json);
    let prepared = (|| {
        let mut sessions = Vec::new();
        for file in files {
            sessions.push(open_session_with_request(&request, *file, offline)?);
        }
        let value = match query(&request, &sessions) {
            Ok(value) => value,
            Err(InterfaceError::Compiler(error)) => return Err(Failure::Compiler(error)),
            Err(error) => {
                return Err(Failure::Message {
                    code: "invalid-interface",
                    message: error.to_string(),
                });
            }
        };
        let mut output = compiler::Output::new(&request)?;
        if json {
            output.stdout().push_json_pretty(&value)?;
            output.stdout().push_str("\n")?;
        } else {
            render(output.stdout(), &value)?;
        }
        value.retire_with_request(&request)?;
        Ok(output.finish()?)
    })();
    let output = match prepared {
        Ok(output) => output,
        Err(failure) => return fail_request(format, &request, failure),
    };
    if let Err(error) = request.try_publish() {
        return fail(format, error);
    }
    console::exit(output.print(), ExitCode::SUCCESS)
}
