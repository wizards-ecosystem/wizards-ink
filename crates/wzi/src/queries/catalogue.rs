use std::fmt;

use serde_json::{Map, Value};
use wizc::compiler_control::{CompilerError, CompilerRequest};

use super::answers::{QueryError, request_error};

pub(crate) const QUERIES: &[Query] = &[
    Query {
        kind: QueryKind::Open,
        name: "open",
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
            position("line", "zero-based line"),
            position("column", "zero-based column"),
        ],
    },
    Query {
        kind: QueryKind::ExpectedType,
        name: "expectedType",
        summary: "The type a value written at this position has to have, including \
                  between tokens, where nothing is written yet.",
        params: &[
            text("file", ParamRule::Required, "path"),
            position("line", "zero-based line"),
            position("column", "zero-based column"),
        ],
    },
    Query {
        kind: QueryKind::AllowedEffects,
        name: "allowedEffects",
        summary: "What a function may do here: the enclosing `uses` clause.",
        params: &[
            text("file", ParamRule::Required, "path"),
            position("line", "zero-based line"),
            position("column", "zero-based column"),
        ],
    },
    Query {
        kind: QueryKind::Symbols,
        name: "symbols",
        summary: "Everything nameable at a position, with types.",
        params: &[
            text("file", ParamRule::Required, "path"),
            position("line", "zero-based line"),
            position("column", "zero-based column"),
        ],
    },
    Query {
        kind: QueryKind::Members,
        name: "members",
        summary: "What can follow a member or path access here: public module items, \
                  legal fields or variants, and receiver-callable functions.",
        params: &[
            text("file", ParamRule::Required, "path"),
            position("line", "zero-based line"),
            position("column", "zero-based column"),
        ],
    },
    Query {
        kind: QueryKind::Hover,
        name: "hover",
        summary: "What the compiler knows about the thing at a position.",
        params: &[
            text("file", ParamRule::Required, "path"),
            position("line", "zero-based line"),
            position("column", "zero-based column"),
        ],
    },
    Query {
        kind: QueryKind::Definition,
        name: "definition",
        summary: "Where the name at a position was written.",
        params: &[
            text("file", ParamRule::Required, "path"),
            position("line", "zero-based line"),
            position("column", "zero-based column"),
        ],
    },
    Query {
        kind: QueryKind::Rename,
        name: "rename",
        summary: "A revision-stamped semantic workspace rename, including file renames.",
        params: &[
            text("file", ParamRule::Required, "path"),
            position("line", "zero-based line"),
            position("column", "zero-based column"),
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
            position("line", "zero-based line"),
            position("column", "zero-based column"),
        ],
    },
    Query {
        kind: QueryKind::ContextFor,
        name: "contextFor",
        summary: "Everything that bears on the gap at a position: the type that belongs                   there, what is in scope, what would fit, and the declarations a reader                   needs: the expected type's own, and every candidate's.",
        params: &[
            text("file", ParamRule::Required, "path"),
            position("line", "zero-based line"),
            position("column", "zero-based column"),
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
            position("line", "zero-based line"),
            position("column", "zero-based column"),
            position(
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
            position("expectedRevision", "actual published source revision"),
            position("beforeLine", "zero-based declaration-name line"),
            position("beforeColumn", "zero-based UTF-16 declaration-name column"),
            position("afterLine", "zero-based candidate declaration-name line"),
            position(
                "afterColumn",
                "zero-based UTF-16 candidate declaration-name column",
            ),
        ],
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParamType {
    String,
    Position,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParamRule {
    Required,
    ExactlyOne(&'static str),
}

pub(crate) struct Param {
    pub name: &'static str,
    pub kind: ParamType,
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
    Format,
    Explain,
    Explained,
    Sarif,
}

pub(crate) struct Query {
    pub(super) kind: QueryKind,
    pub name: &'static str,
    pub summary: &'static str,
    pub params: &'static [Param],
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

pub(super) fn required_text<'value>(
    request: &CompilerRequest,
    params: &'value Value,
    name: &str,
    missing: fmt::Arguments<'_>,
) -> Result<&'value str, QueryError> {
    let value = params
        .get(name)
        .ok_or_else(|| request_error(request, missing))?;
    value_text(request, value, name)
}

pub(super) fn value_text<'value>(
    request: &CompilerRequest,
    value: &'value Value,
    name: &str,
) -> Result<&'value str, QueryError> {
    request.work(1)?;
    request.lookup(wire_len(request, name.len())?)?;
    value
        .as_str()
        .ok_or_else(|| request_error(request, format_args!("`{name}` must be a string")))
}

pub(super) fn number(
    request: &CompilerRequest,
    value: &Value,
    name: &str,
) -> Result<u32, QueryError> {
    // Truncating to `u32` would answer for a different position.
    request.work(1)?;
    request.lookup(wire_len(request, name.len())?)?;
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
        kind: ParamType::String,
        rule,
        about,
    }
}

const fn position(name: &'static str, about: &'static str) -> Param {
    Param {
        name,
        kind: ParamType::Position,
        rule: ParamRule::Required,
        about,
    }
}

fn find_query(request: &CompilerRequest, method: &str) -> Result<&'static Query, QueryError> {
    for query in QUERIES {
        request.work(1)?;
        request.lookup(wire_len(request, method.len())?)?;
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
        request.lookup(wire_len(request, name.len())?)?;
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
            request.lookup(wire_len(request, param.name.len())?)?;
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
        request.lookup(wire_len(request, param.name.len())?)?;
        let Some(value) = object.get(param.name) else {
            continue;
        };
        let valid = match param.kind {
            ParamType::String => value.is_string(),
            ParamType::Position => value.as_u64().is_some(),
        };
        if !valid {
            let expected = match param.kind {
                ParamType::String => "a string",
                ParamType::Position => "a non-negative integer",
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
                request.lookup(wire_len(request, member.name.len())?)?;
                supplied = supplied
                    .checked_add(usize::from(object.contains_key(member.name)))
                    .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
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

fn wire_len(request: &CompilerRequest, value: usize) -> Result<u64, QueryError> {
    u64::try_from(value)
        .map_err(|_| QueryError::Compiler(request.fail(CompilerError::AllocationFailed)))
}
