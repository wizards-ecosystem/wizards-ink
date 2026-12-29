use std::fmt;

use crate::compiler_control::CompilerRequest;
use serde_json::{Map, Value};

use crate::admission::{charge_lookup, checked_capacity};

use super::answers::{QueryError, request_error};

/// The query that opens a program, which every program query answers about.
pub const OPEN: &str = "open";

pub const QUERIES: &[Query] = &[
    Query {
        kind: QueryKind::Open,
        name: OPEN,
        summary: "Open an entry file and everything it imports, or a project directory.",
        params: &[
            text(
                "file",
                ParamRule::ExactlyOne("target"),
                "path to an entry .wzi file",
            ),
            text(
                "root",
                ParamRule::ExactlyOne("target"),
                "path to a project directory instead",
            ),
        ],
    },
    Query {
        kind: QueryKind::Edit,
        name: "edit",
        summary: "Replace one file's text and re-check the program.",
        params: &[
            text("file", ParamRule::Required, "path of the open file"),
            text("source", ParamRule::Required, "its new full text"),
        ],
    },
    Query {
        kind: QueryKind::Diagnostics,
        name: "diagnostics",
        summary: "Every diagnostic in the program, with machine-applicable fixes.",
        params: &[],
    },
    Query {
        kind: QueryKind::TypeAt,
        name: "typeAt",
        summary: "The type of the expression at a position.",
        params: &[
            text("file", ParamRule::Required, "path"),
            integer("line", "zero-based line"),
            integer("column", "zero-based Unicode scalar column"),
        ],
    },
    Query {
        kind: QueryKind::ExpectedType,
        name: "expectedType",
        summary: "The type a value written at this position has to have, including \
                  between tokens, where nothing is written yet.",
        params: &[
            text("file", ParamRule::Required, "path"),
            integer("line", "zero-based line"),
            integer("column", "zero-based Unicode scalar column"),
        ],
    },
    Query {
        kind: QueryKind::AllowedEffects,
        name: "allowedEffects",
        summary: "What a function may do here: the enclosing `uses` clause.",
        params: &[
            text("file", ParamRule::Required, "path"),
            integer("line", "zero-based line"),
            integer("column", "zero-based Unicode scalar column"),
        ],
    },
    Query {
        kind: QueryKind::Symbols,
        name: "symbols",
        summary: "Everything nameable at a position, with types.",
        params: &[
            text("file", ParamRule::Required, "path"),
            integer("line", "zero-based line"),
            integer("column", "zero-based Unicode scalar column"),
        ],
    },
    Query {
        kind: QueryKind::Members,
        name: "members",
        summary: "What can follow a member or path access here: public module items, \
                  legal fields or variants, and receiver-callable functions.",
        params: &[
            text("file", ParamRule::Required, "path"),
            integer("line", "zero-based line"),
            integer("column", "zero-based Unicode scalar column"),
        ],
    },
    Query {
        kind: QueryKind::Hover,
        name: "hover",
        summary: "What the compiler knows about the thing at a position.",
        params: &[
            text("file", ParamRule::Required, "path"),
            integer("line", "zero-based line"),
            integer("column", "zero-based Unicode scalar column"),
        ],
    },
    Query {
        kind: QueryKind::Definition,
        name: "definition",
        summary: "Where the name at a position was written.",
        params: &[
            text("file", ParamRule::Required, "path"),
            integer("line", "zero-based line"),
            integer("column", "zero-based Unicode scalar column"),
        ],
    },
    Query {
        kind: QueryKind::Rename,
        name: "rename",
        summary: "A revision-stamped semantic workspace rename, including file renames.",
        params: &[
            text("file", ParamRule::Required, "path"),
            integer("line", "zero-based line"),
            integer("column", "zero-based Unicode scalar column"),
            text(
                "new_name",
                ParamRule::Required,
                "the canonical replacement name",
            ),
        ],
    },
    Query {
        kind: QueryKind::Holes,
        name: "holes",
        summary: "Every `???` in the program: the type that belongs there, what a \
                  function here may do, what is in scope, and ranked ways to fill it.",
        params: &[],
    },
    Query {
        kind: QueryKind::Fits,
        name: "fits",
        summary: "The same, for the position under a cursor, whether or not a `???` \
                  is written there. A cursor is a hole.",
        params: &[
            text("file", ParamRule::Required, "path"),
            integer("line", "zero-based line"),
            integer("column", "zero-based Unicode scalar column"),
        ],
    },
    Query {
        kind: QueryKind::ContextFor,
        name: "contextFor",
        summary: "Everything that bears on the gap at a position: the type that belongs \
                  there, what is in scope, what would fit, and the declarations a reader \
                  needs: the expected type's own, and every candidate's.",
        params: &[
            text("file", ParamRule::Required, "path"),
            integer("line", "zero-based line"),
            integer("column", "zero-based Unicode scalar column"),
        ],
    },
    Query {
        kind: QueryKind::PrefixTypability,
        name: "prefixTypability",
        summary: "Whether the file's text before a position can still extend to a well-typed \
                  program: possible with a completion witness, impossible with a sound \
                  argument, or unknown with its reason.",
        params: &[
            text("file", ParamRule::Required, "path"),
            integer("line", "zero-based line"),
            integer("column", "zero-based Unicode scalar column"),
            integer(
                "expectedRevision",
                "the published source revision the answer must hold for",
            ),
        ],
    },
    Query {
        kind: QueryKind::Effects,
        name: "effects",
        summary: "What every function in the program can do.",
        params: &[],
    },
    Query {
        kind: QueryKind::Capabilities,
        name: "capabilities",
        summary: "The derived authority manifest of the program containing a file: inferred \
                  requirements and each declaration's inferred authority beside its declared \
                  ceiling.",
        params: &[text(
            "file",
            ParamRule::Required,
            "path of a file in the program",
        )],
    },
    Query {
        kind: QueryKind::AuthorityTransition,
        name: "authorityTransition",
        summary: "Compare a source declaration with a noncommitting candidate; authority, capture facts and uncertainty remain distinct.",
        params: &[
            text(
                "file",
                ParamRule::Required,
                "path of exactly one retained ordinary source",
            ),
            text(
                "source",
                ParamRule::Required,
                "complete replacement source; never published",
            ),
            integer("expectedRevision", "actual published source revision"),
            integer("beforeLine", "zero-based declaration-name line"),
            integer("beforeColumn", "zero-based UTF-16 declaration-name column"),
            integer("afterLine", "zero-based candidate declaration-name line"),
            integer(
                "afterColumn",
                "zero-based UTF-16 candidate declaration-name column",
            ),
        ],
    },
    Query {
        kind: QueryKind::PublicInterface,
        name: "publicInterface",
        summary: "Every `pub` item of the program containing a file: its signature, declared \
                  `uses` ceiling, conformances, inferred `fip` clause and definition hash.",
        params: &[text(
            "file",
            ParamRule::Required,
            "path of a file in the program",
        )],
    },
    Query {
        kind: QueryKind::InterfaceDiff,
        name: "interfaceDiff",
        summary: "How the public interface of one open program differs from another's: one \
                  verdict (additive, compatible, clause-breaking or breaking) and, per changed \
                  item, which clause moved and in which direction.",
        params: &[
            text(
                "base",
                ParamRule::Required,
                "path of a file in the earlier program",
            ),
            text(
                "file",
                ParamRule::Required,
                "path of a file in the later program",
            ),
        ],
    },
    Query {
        kind: QueryKind::DiffCertificate,
        name: "diffCertificate",
        summary: "A bound, never a proof, on what the change from one open program to another \
                  can do: the effects its changed functions can perform and how many public \
                  signatures changed.",
        params: &[
            text(
                "base",
                ParamRule::Required,
                "path of a file in the earlier program",
            ),
            text(
                "file",
                ParamRule::Required,
                "path of a file in the later program",
            ),
        ],
    },
    Query {
        kind: QueryKind::VersionCheck,
        name: "versionCheck",
        summary: "Whether a proposed version over the previous release is large enough for the \
                  interface diff from one open program to another: the diff when it is, a \
                  `mislabelled-version` refusal naming the changed items, the version required \
                  and the diff certificate when it is not.",
        params: &[
            text(
                "base",
                ParamRule::Required,
                "path of a file in the previous release",
            ),
            text(
                "file",
                ParamRule::Required,
                "path of a file in the proposed release",
            ),
            text(
                "previous",
                ParamRule::Required,
                "the previous release's MAJOR.MINOR.PATCH version",
            ),
            text(
                "proposed",
                ParamRule::Required,
                "the proposed MAJOR.MINOR.PATCH version",
            ),
        ],
    },
    Query {
        kind: QueryKind::DefHash,
        name: "defHash",
        summary: "The content hash of every declaration in the program containing a file: the \
                  sha256 of its canonical formatted text, tagged with the scheme that formats it.",
        params: &[text(
            "file",
            ParamRule::Required,
            "path of a file in the program",
        )],
    },
    Query {
        kind: QueryKind::GraphHash,
        name: "graphHash",
        summary: "The checked program's graph-1 content hash, covering its declarations and resolved function targets. Combine it with toolchain and external input identities for a result cache.",
        params: &[text(
            "file",
            ParamRule::Required,
            "path of a file in the program",
        )],
    },
    Query {
        kind: QueryKind::Format,
        name: "format",
        summary: "One file in canonical style.",
        params: &[text("file", ParamRule::Required, "path")],
    },
    Query {
        kind: QueryKind::Explain,
        name: "explain",
        summary: "The long-form explanation of a diagnostic code.",
        params: &[text(
            "code",
            ParamRule::Required,
            "a diagnostic code, such as missing-effect",
        )],
    },
    Query {
        kind: QueryKind::Explained,
        name: "explained",
        summary: "Every diagnostic code that has a long-form explanation.",
        params: &[],
    },
    Query {
        kind: QueryKind::Sarif,
        name: "sarif",
        summary: "The diagnostics as SARIF 2.1.0, for code scanning and CI interop.",
        params: &[],
    },
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ParamKind {
    String,
    UnsignedInteger,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ParamRule {
    Required,
    ExactlyOne(&'static str),
}

#[derive(Debug)]
pub struct Param {
    pub name: &'static str,
    pub kind: ParamKind,
    pub rule: ParamRule,
    pub about: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum QueryKind {
    Open,
    Edit,
    Diagnostics,
    TypeAt,
    ExpectedType,
    AllowedEffects,
    Symbols,
    Members,
    Hover,
    Definition,
    Rename,
    Holes,
    Fits,
    ContextFor,
    PrefixTypability,
    Effects,
    Capabilities,
    AuthorityTransition,
    PublicInterface,
    InterfaceDiff,
    DiffCertificate,
    VersionCheck,
    DefHash,
    GraphHash,
    Format,
    Explain,
    Explained,
    Sarif,
}

#[derive(Debug)]
pub struct Query {
    pub(super) kind: QueryKind,
    pub name: &'static str,
    pub summary: &'static str,
    pub params: &'static [Param],
}

impl Query {
    pub fn needs_program(&self) -> bool {
        !matches!(
            self.kind,
            QueryKind::Open | QueryKind::Explain | QueryKind::Explained
        )
    }
}

struct ExclusiveNames<'query> {
    query: &'query Query,
    group: &'static str,
}

impl fmt::Display for ExclusiveNames<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut separator = "";
        for member in self
            .query
            .params
            .iter()
            .filter(|member| member.rule == ParamRule::ExactlyOne(self.group))
        {
            write!(formatter, "{separator}`{}`", member.name)?;
            separator = " or ";
        }
        Ok(())
    }
}

pub(super) fn validate_query(
    request: &CompilerRequest,
    method: &str,
    params: &Value,
    transport_params: &[&str],
) -> Result<QueryKind, QueryError> {
    let query = find_query(request, method)?;
    let object = params.as_object().ok_or_else(|| {
        request_error(
            request,
            format_args!("`{method}` parameters must be an object"),
        )
    })?;
    reject_unknown_params(request, method, query, object, transport_params)?;
    require_params(request, method, query, object)?;
    check_param_types(request, method, query, object)?;
    check_exclusive_groups(request, method, query, object)?;
    Ok(query.kind)
}

pub(super) fn value_text<'value>(
    request: &CompilerRequest,
    value: &'value Value,
    name: &str,
) -> Result<&'value str, QueryError> {
    request.work(1)?;
    charge_lookup(request, name.len())?;
    value
        .as_str()
        .ok_or_else(|| request_error(request, format_args!("`{name}` must be a string")))
}

pub(super) fn position_number(
    request: &CompilerRequest,
    value: &Value,
    name: &str,
) -> Result<u32, QueryError> {
    // Truncating to `u32` would answer for a different position.
    request.work(1)?;
    charge_lookup(request, name.len())?;
    value
        .as_u64()
        .and_then(|position| u32::try_from(position).ok())
        .ok_or_else(|| {
            request_error(
                request,
                format_args!("`{name}` must be a number that fits a file"),
            )
        })
}

const fn text(name: &'static str, rule: ParamRule, about: &'static str) -> Param {
    Param {
        name,
        kind: ParamKind::String,
        rule,
        about,
    }
}

const fn integer(name: &'static str, about: &'static str) -> Param {
    Param {
        name,
        kind: ParamKind::UnsignedInteger,
        rule: ParamRule::Required,
        about,
    }
}

fn find_query(request: &CompilerRequest, method: &str) -> Result<&'static Query, QueryError> {
    for query in QUERIES {
        request.work(1)?;
        charge_lookup(request, method.len())?;
        if query.name == method {
            return Ok(query);
        }
    }
    if method.is_empty() {
        Err(request_error(
            request,
            format_args!("a request needs a `method`"),
        ))
    } else {
        Err(request_error(request, format_args!("no query `{method}`")))
    }
}

fn reject_unknown_params(
    request: &CompilerRequest,
    method: &str,
    query: &Query,
    object: &Map<String, Value>,
    transport_params: &[&str],
) -> Result<(), QueryError> {
    for name in object.keys() {
        request.work(1)?;
        charge_lookup(request, name.len())?;
        let mut known = false;
        for param in query.params {
            request.work(1)?;
            if param.name == name {
                known = true;
                break;
            }
        }
        if !known {
            for transport in transport_params {
                request.work(1)?;
                if *transport == name {
                    known = true;
                    break;
                }
            }
        }
        if !known {
            return Err(request_error(
                request,
                format_args!("`{method}` has no `{name}` parameter"),
            ));
        }
    }
    Ok(())
}

fn require_params(
    request: &CompilerRequest,
    method: &str,
    query: &Query,
    object: &Map<String, Value>,
) -> Result<(), QueryError> {
    for param in query.params {
        request.work(1)?;
        if param.rule == ParamRule::Required {
            charge_lookup(request, param.name.len())?;
            if !object.contains_key(param.name) {
                return Err(request_error(
                    request,
                    format_args!("`{method}` needs `{}`", param.name),
                ));
            }
        }
    }
    Ok(())
}

fn check_param_types(
    request: &CompilerRequest,
    method: &str,
    query: &Query,
    object: &Map<String, Value>,
) -> Result<(), QueryError> {
    for param in query.params {
        request.work(1)?;
        charge_lookup(request, param.name.len())?;
        let Some(value) = object.get(param.name) else {
            continue;
        };
        let valid = match param.kind {
            ParamKind::String => value.is_string(),
            ParamKind::UnsignedInteger => value.as_u64().is_some(),
        };
        if !valid {
            let expected = match param.kind {
                ParamKind::String => "a string",
                ParamKind::UnsignedInteger => "a non-negative integer",
            };
            return Err(request_error(
                request,
                format_args!("`{method}` parameter `{}` must be {expected}", param.name),
            ));
        }
    }
    Ok(())
}

fn check_exclusive_groups(
    request: &CompilerRequest,
    method: &str,
    query: &Query,
    object: &Map<String, Value>,
) -> Result<(), QueryError> {
    for (index, param) in query.params.iter().enumerate() {
        request.work(1)?;
        let ParamRule::ExactlyOne(group) = param.rule else {
            continue;
        };
        let mut seen_group = false;
        for earlier in &query.params[..index] {
            request.work(1)?;
            if earlier.rule == ParamRule::ExactlyOne(group) {
                seen_group = true;
                break;
            }
        }
        if seen_group {
            continue;
        }
        let mut supplied = 0usize;
        for member in query.params {
            request.work(1)?;
            if member.rule == ParamRule::ExactlyOne(group) {
                charge_lookup(request, member.name.len())?;
                supplied = checked_capacity(
                    request,
                    supplied,
                    usize::from(object.contains_key(member.name)),
                )?;
            }
        }
        if supplied != 1 {
            return Err(request_error(
                request,
                format_args!(
                    "{method} needs exactly one of {}",
                    ExclusiveNames { query, group }
                ),
            ));
        }
    }
    Ok(())
}
