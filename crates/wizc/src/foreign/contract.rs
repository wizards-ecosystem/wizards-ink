use std::borrow::Cow;
use std::collections::HashSet;
use wizir::foreign::MAX_ARGUMENTS;

use wizir::language::{ForeignClass, foreign};

use crate::ast::{
    ClauseWord, ForeignClause, ForeignDef, ForeignKind, ForeignMember, MemberKind, Module, Name,
    Param, PatKind, TypeId, TypeRefKind,
};
use crate::check::world::{BuiltinType, builtin_type, reserved_type_names};
use crate::diagnostics::Diagnostic;
use crate::level::Level;
use crate::syntax::word::{Suffix, Word};
use wizir::foreign::Reason;
use wizir::span::Span;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Finding {
    pub code: &'static str,
    pub span: Span,
    pub message: String,
}

impl Finding {
    fn new(code: &'static str, span: Span, message: String) -> Self {
        Self {
            code,
            span,
            message,
        }
    }

    fn unsupported(reason: Reason, span: Span, detail: &str) -> Self {
        Self {
            code: "unsupported-boundary",
            span,
            message: format!("unsupported boundary, reason `{}`: {detail}", reason.name()),
        }
    }

    pub fn diagnostic(&self) -> Diagnostic {
        Diagnostic::error(self.code, self.span, self.message.clone())
    }
}

pub const MAX_FLOATS: usize = 2;

pub fn validate(def: &ForeignDef, module: &Module) -> Vec<Finding> {
    let mut found = Vec::new();
    match def.kind {
        ForeignKind::Binding => binding(def, module, &mut found),
        ForeignKind::Component => component(def, module, &mut found),
    }
    spliced(def, module, &mut found);
    receivers(def, module, &mut found);
    for member in &def.members {
        reject_transfer_params(member, module, &mut found);
    }
    found
}

fn reject_transfer_params(member: &ForeignMember, module: &Module, found: &mut Vec<Finding>) {
    for param in &member.params {
        if param.transfer {
            found.push(Finding::new(
                "foreign-transfer-callback",
                module.pat(param.pat).span,
                "`transfer fn` proves a Wizzy task crossing; foreign callbacks use their declared boundary contract".to_string(),
            ));
        }
    }
    for method in &member.methods {
        reject_transfer_params(method, module, found);
    }
}

/// A parameter spelled like the receiver its wrapper takes before it: a call may label both, so they cannot share a name ([ADR-0229]).
fn receivers(def: &ForeignDef, module: &Module, found: &mut Vec<Finding>) {
    for member in &def.members {
        let receiver = match (def.kind, member.kind) {
            (ForeignKind::Binding, MemberKind::Fn) => "_binding",
            (ForeignKind::Component, MemberKind::Fn) => "instance",
            _ => continue,
        };
        for param in &member.params {
            if let Some(name) = param_name(module, param)
                && name.text == receiver
            {
                found.push(Finding::new(
                    "foreign-word",
                    name.span,
                    format!("`{receiver}` names the receiver the wrapper of `{}` takes first, and a call may label either, so this parameter needs another name", member.name.text),
                ));
            }
        }
    }
    if def.kind == ForeignKind::Component {
        for member in def
            .members
            .iter()
            .filter(|member| member.kind == MemberKind::Import)
        {
            if member.name.text == "_component" {
                found.push(Finding::new(
                    "foreign-word",
                    member.name.span,
                    "`_component` names the receiver `instantiate` takes first, and a call may label either, so this import needs another name".to_string(),
                ));
            }
        }
    }
}

/// Every word a foreign declaration's wrappers are written with, each read as a [`Word`].
#[derive(Clone, Debug)]
pub struct Spliced {
    pub name: Word,
    /// The type the wrappers name after the declaration.
    pub kind: Word,
    /// A component's instance type.
    pub instance: Word,
    pub twin: Option<Word>,
    /// A binding's resources, in clause order.
    pub resources: Vec<Word>,
    /// One per member, in order.
    pub members: Vec<SplicedMember>,
}

#[derive(Clone, Debug)]
pub struct SplicedMember {
    pub name: Word,
    /// The type holding a binding callback or a component import passed to this member.
    pub holder: Word,
    pub methods: Vec<Word>,
}

impl Spliced {
    /// The words of a declaration that validates; `None` for one the checker refuses.
    pub fn read(def: &ForeignDef, module: &Module) -> Option<Self> {
        if !validate(def, module).is_empty() {
            return None;
        }
        spliced(def, module, &mut Vec::new())
    }
}

fn spliced(def: &ForeignDef, module: &Module, found: &mut Vec<Finding>) -> Option<Spliced> {
    let level = module.level;
    let name = word(&def.name.text, def.name.span, false, level, found);
    let kind = name.as_ref().and_then(|name| {
        let kind = name
            .camel(level)
            .filter(|kind| !reserved_type_names().contains(&kind.as_str()));
        if kind.is_none() {
            found.push(Finding::new(
                "foreign-word",
                def.name.span,
                format!("the wrappers of `{name}` name a type after it, and `{name}` gives no word for one that is not a built-in type"),
            ));
        }
        kind
    });
    let instance = kind
        .as_ref()
        .map(|kind| kind.suffixed(None, Suffix::Instance));
    let suffix = if def.kind == ForeignKind::Binding {
        Suffix::Callback
    } else {
        Suffix::Import
    };
    let twin = match def.clauses.iter().find(|clause| clause.key.text == "twin") {
        Some(clause) => match clause.words.first() {
            Some(twin) if twin.text == "none" => Some(None),
            Some(twin) => word(&twin.text, twin.span, false, level, found).map(Some),
            None => None,
        },
        None => Some(None),
    };
    let mut resources = Vec::new();
    for clause in def
        .clauses
        .iter()
        .filter(|clause| clause.key.text == "resource")
    {
        if let Some(resource) = clause.words.first() {
            resources.push(word(&resource.text, resource.span, true, level, found));
        }
    }
    let mut members = Vec::new();
    for member in &def.members {
        let named = word(
            &member.name.text,
            member.name.span,
            member.kind == MemberKind::Resource,
            level,
            found,
        );
        let holder = named
            .as_ref()
            .zip(kind.as_ref())
            .map(|(named, kind)| kind.suffixed(Some(named), suffix));
        let methods: Vec<Option<Word>> = member
            .methods
            .iter()
            .map(|method| word(&method.name.text, method.name.span, false, level, found))
            .collect();
        members.push(
            named
                .zip(holder)
                .map(|(name, holder)| (name, holder, methods)),
        );
    }
    let members = members
        .into_iter()
        .map(|member| {
            let (name, holder, methods) = member?;
            Some(SplicedMember {
                name,
                holder,
                methods: methods.into_iter().collect::<Option<_>>()?,
            })
        })
        .collect::<Option<_>>()?;
    let spliced = Spliced {
        name: name?,
        kind: kind?,
        instance: instance?,
        twin: twin?,
        resources: resources.into_iter().collect::<Option<_>>()?,
        members,
    };
    distinct_types(def, module, &spliced, found).then_some(spliced)
}

/// Whether the types the wrappers declare are distinct: the declaration's own, a component's instance, each
/// resource, and the holder of each member that takes or imports a callable, in that order. One that repeats an
/// earlier one is refused at the word it is named after.
fn distinct_types(
    def: &ForeignDef,
    module: &Module,
    spliced: &Spliced,
    found: &mut Vec<Finding>,
) -> bool {
    let mut declared = vec![(&spliced.kind, def.name.span)];
    if def.kind == ForeignKind::Component {
        declared.push((&spliced.instance, def.name.span));
    }
    let clauses = def
        .clauses
        .iter()
        .filter(|clause| clause.key.text == "resource")
        .filter_map(|clause| clause.words.first());
    declared.extend(spliced.resources.iter().zip(clauses.map(|word| word.span)));
    for (member, words) in def.members.iter().zip(&spliced.members) {
        if member.kind == MemberKind::Resource {
            declared.push((&words.name, member.name.span));
        }
        let holds_callable = match def.kind {
            ForeignKind::Binding => member
                .params
                .iter()
                .any(|param| matches!(module.ty(param.ty).kind, TypeRefKind::Fn { .. })),
            ForeignKind::Component => member.kind == MemberKind::Import,
        };
        if holds_callable {
            declared.push((&words.holder, member.name.span));
        }
    }
    let mut distinct = true;
    for (at, (ty, span)) in declared.iter().enumerate() {
        if declared[..at].iter().any(|(earlier, _)| earlier == ty) {
            distinct = false;
            found.push(Finding::new(
                "foreign-word",
                *span,
                format!(
                    "the wrappers of `{}` would declare the type `{ty}` twice, and this word names the second",
                    def.name.text
                ),
            ));
        }
    }
    distinct
}

/// A word the wrappers are written with, reported where it is written when it is none; a resource's is no built-in type.
fn word(
    text: &str,
    span: Span,
    resource: bool,
    level: Level,
    found: &mut Vec<Finding>,
) -> Option<Word> {
    // A word the parser could not read is empty, and the parser has reported it.
    if text.is_empty() {
        return None;
    }
    if crate::syntax::token::keyword_at(text, level).is_some() {
        found.push(Finding::new(
            "reserved-word",
            span,
            format!("`{text}` is reserved, and a foreign declaration's wrappers are Wizzy items named by it"),
        ));
        return None;
    }
    let Some(read) = Word::read(text, level) else {
        found.push(Finding::new(
            "foreign-word",
            span,
            format!("`{text}` is no Wizzy name, and a foreign declaration's wrappers are Wizzy items named by it: write letters, digits and `_`, starting with a letter or `_`"),
        ));
        return None;
    };
    if resource && reserved_type_names().contains(&text) {
        found.push(Finding::new(
            "reserved-type-name",
            span,
            format!(
                "`{text}` is a built-in type, and a foreign resource is a Wizzy type named by it"
            ),
        ));
        return None;
    }
    Some(read)
}

fn binding(def: &ForeignDef, module: &Module, found: &mut Vec<Finding>) {
    let mut seen = HashSet::new();
    let mut resources: Vec<&str> = Vec::new();
    for clause in &def.clauses {
        let key = clause.key.text.as_str();
        if !has(&foreign().header, key) {
            found.push(Finding::new(
                "foreign-unknown-clause",
                clause.key.span,
                format!(
                    "a binding has no `{key}` clause: its header takes {}",
                    spelled(&foreign().header)
                ),
            ));
            continue;
        }
        if key != "resource" && !seen.insert(key) {
            found.push(Finding::new(
                "foreign-duplicate-clause",
                clause.key.span,
                format!("`{key}` is written once per binding"),
            ));
            continue;
        }
        match key {
            "abi" => {
                closed(clause, key, &foreign().abi, found);
            }
            "trust" => {
                closed(clause, key, &foreign().trust, found);
            }
            "affinity" => {
                closed(clause, key, &foreign().affinity, found);
            }
            "twin" => one_word(clause, key, "a module name or `none`", found),
            "error" => one_word(clause, key, "the error enum's name", found),
            _ => resource_clause(clause, &mut resources, found),
        }
    }
    for key in ["abi", "trust", "affinity", "twin", "error"] {
        if !seen.contains(key) {
            found.push(Finding::new(
                "foreign-missing-clause",
                def.name.span,
                format!(
                    "`{}` needs a `{key}` clause: no field of the contract is inferred",
                    def.name.text
                ),
            ));
        }
    }
    let error = def
        .clauses
        .iter()
        .find(|clause| clause.key.text == "error")
        .and_then(|clause| clause.words.first())
        .map(|word| word.text.as_str());
    let mut names = HashSet::new();
    for member in &def.members {
        if member.kind != MemberKind::Fn {
            continue;
        }
        if !names.insert(member.name.text.as_str()) {
            found.push(Finding::new(
                "duplicate-foreign-name",
                member.name.span,
                format!("`{}` is already declared in this binding", member.name.text),
            ));
        }
        native_fn(member, module, &resources, error, found);
    }
}

fn resource_clause<'def>(
    clause: &'def ForeignClause,
    resources: &mut Vec<&'def str>,
    found: &mut Vec<Finding>,
) {
    let words = &clause.words;
    let shape = matches!(
        words.as_slice(),
        [name, cleanup, symbol, ..]
            if !name.string && cleanup.text == "cleanup" && !cleanup.string && symbol.string
    );
    if !shape {
        found.push(Finding::new(
            "foreign-clause-shape",
            clause.span,
            "a resource clause reads `resource Name cleanup \"symbol\"`, optionally ending `transfer yes`".to_string(),
        ));
        return;
    }
    check_symbol(&words[2], found);
    match &words[3..] {
        [] => {}
        [transfer, yes] if transfer.text == "transfer" && yes.text == "yes" => {}
        _ => found.push(Finding::new(
            "foreign-clause-shape",
            clause.span,
            "after its cleanup symbol a resource clause takes only `transfer yes`".to_string(),
        )),
    }
    if resources.contains(&words[0].text.as_str()) {
        found.push(Finding::new(
            "duplicate-foreign-name",
            words[0].span,
            format!("`{}` is already a resource of this binding", words[0].text),
        ));
        return;
    }
    resources.push(&words[0].text);
}

struct Signature {
    names: Vec<String>,
    arguments: usize,
    floats: usize,
    /// The C argument holding the callback's thunk; its context is the next.
    callback_at: Option<usize>,
}

fn native_fn(
    member: &ForeignMember,
    module: &Module,
    resources: &[&str],
    error: Option<&str>,
    found: &mut Vec<Finding>,
) {
    let mut clauses = Vec::new();
    let mut seen = HashSet::new();
    for clause in &member.clauses {
        let key = clause.key.text.as_str();
        if !has(&foreign().function, key) {
            let place = if has(&foreign().header, key) {
                "after a function, where only its own clauses go"
            } else {
                "in a binding function"
            };
            found.push(Finding::new(
                "foreign-unknown-clause",
                clause.key.span,
                format!(
                    "no `{key}` clause {place}: a function takes {}, and `uses`",
                    spelled(&foreign().function)
                ),
            ));
        } else if !seen.insert(key) {
            found.push(Finding::new(
                "foreign-duplicate-clause",
                clause.key.span,
                format!("`{key}` is written once per function"),
            ));
        } else {
            clauses.push(clause);
        }
    }
    for key in &foreign().function {
        if !seen.contains(&**key) {
            found.push(Finding::new(
                "foreign-missing-clause",
                member.name.span,
                format!(
                    "`{}` needs a `{key}` clause: no field of the contract is inferred",
                    member.name.text
                ),
            ));
        }
    }
    let clause = |key: &str| {
        clauses
            .iter()
            .find(|clause| clause.key.text == key)
            .copied()
    };
    if let Some(symbol) = clause("symbol") {
        match symbol.words.as_slice() {
            [word] if word.string => check_symbol(word, found),
            _ => found.push(Finding::new(
                "foreign-clause-shape",
                symbol.span,
                "`symbol` takes the C symbol as one string".to_string(),
            )),
        }
    }
    let returns =
        clause("returns").and_then(|returns| closed(returns, "returns", &foreign().returns, found));
    if let Some(reentrancy) = clause("reentrancy") {
        closed(reentrancy, "reentrancy", &foreign().reentrancy, found);
    }
    let callback = clause("callbacks").and_then(callback_param);
    let signature = native_params(member, module, resources, callback, found);
    if let Some(callbacks) = clause("callbacks") {
        native_callbacks(callbacks, &signature, member, module, found);
    }
    if signature.arguments > MAX_ARGUMENTS || signature.floats > MAX_FLOATS {
        found.push(Finding::unsupported(
            Reason::Shape,
            member.name.span,
            &format!(
                "`{}` crosses {} arguments, {} of them floating, and the table holds at most {MAX_ARGUMENTS} and {MAX_FLOATS}",
                member.name.text, signature.arguments, signature.floats
            ),
        ));
    }
    native_return(member, module, resources, error, returns, found);
}

fn native_params(
    member: &ForeignMember,
    module: &Module,
    resources: &[&str],
    callback: Option<&str>,
    found: &mut Vec<Finding>,
) -> Signature {
    let mut signature = Signature {
        names: Vec::new(),
        arguments: 0,
        floats: 0,
        callback_at: None,
    };
    for param in &member.params {
        let name = param_name(module, param);
        signature
            .names
            .push(name.map_or_else(String::new, |name| name.text.clone()));
        let ty = module.ty(param.ty);
        let (shape, text) = classify(module, param.ty);
        if param.inout && !matches!(shape, Shape::View) {
            found.push(Finding::unsupported(
                Reason::Shape,
                ty.span,
                &format!("`inout {text}` has no place in the shape table: only `inout Bytes` crosses, as a writable region"),
            ));
            continue;
        }
        let covered = signature.callback_at.is_none()
            && name.is_some_and(|name| Some(name.text.as_str()) == callback);
        let width = match shape {
            Shape::Integer => 1,
            Shape::Float => {
                signature.floats += 1;
                1
            }
            Shape::Text if param.read => 1,
            Shape::View if param.read || param.inout => 2,
            Shape::Function if covered => {
                signature.callback_at = Some(signature.arguments);
                callback_shape(module, param.ty, found);
                2
            }
            Shape::Function => {
                found.push(Finding::unsupported(
                    Reason::CallbackContext,
                    ty.span,
                    "a function parameter crosses only as the callback a `callbacks <parameter> via <n> abort <integer>` clause names, once per function",
                ));
                0
            }
            Shape::Path if resources.contains(&text.as_str()) && param.read => 1,
            Shape::Path if resources.contains(&text.as_str()) => {
                found.push(Finding::new(
                    "foreign-clause-shape",
                    ty.span,
                    format!("a `{text}` parameter is `read {text}`: only the resource's own `cleanup` consumes it"),
                ));
                0
            }
            Shape::Aggregate => {
                found.push(Finding::unsupported(
                    Reason::AggregateByValue,
                    ty.span,
                    &format!("a parameter of type `{text}` would cross by value"),
                ));
                0
            }
            _ => {
                found.push(Finding::unsupported(
                    Reason::Shape,
                    ty.span,
                    &format!(
                        "a parameter of type `{text}` has no place in the shape table: it takes a scalar, `read Bytes`, `inout Bytes`, `read String`, a resource of this binding, or a callback"
                    ),
                ));
                0
            }
        };
        signature.arguments += width;
    }
    signature
}

fn callback_param(clause: &ForeignClause) -> Option<&str> {
    match clause.words.as_slice() {
        [callback, via, _, abort, _] if via.text == "via" && abort.text == "abort" => {
            Some(callback.text.as_str())
        }
        _ => None,
    }
}

fn callback_shape(module: &Module, ty: TypeId, found: &mut Vec<Finding>) {
    let TypeRefKind::Fn {
        params,
        return_type,
        ..
    } = &module.ty(ty).kind
    else {
        return;
    };
    let mut floats = 0;
    for &param in params {
        let (shape, text) = classify(module, param);
        match shape {
            Shape::Integer => {}
            Shape::Float => floats += 1,
            Shape::Aggregate => found.push(Finding::unsupported(
                Reason::AggregateByValue,
                module.ty(param).span,
                &format!("a callback parameter of type `{text}` would cross by value"),
            )),
            _ => found.push(Finding::unsupported(
                Reason::Shape,
                module.ty(param).span,
                &format!("a callback parameter of type `{text}` has no place in the shape table: it takes a scalar"),
            )),
        }
    }
    if params.len() >= MAX_ARGUMENTS || floats > MAX_FLOATS {
        found.push(Finding::unsupported(
            Reason::Shape,
            module.ty(ty).span,
            &format!("a callback takes at most {} parameters, {MAX_FLOATS} of them floating, beside its context", MAX_ARGUMENTS - 1),
        ));
    }
    if let Some(ret) = *return_type {
        let unit = matches!(&module.ty(ret).kind, TypeRefKind::Tuple(items) if items.is_empty());
        let (shape, text) = classify(module, ret);
        if !unit && !matches!(shape, Shape::Integer | Shape::Float) {
            found.push(Finding::unsupported(
                if matches!(shape, Shape::Aggregate) {
                    Reason::AggregateByValue
                } else {
                    Reason::Shape
                },
                module.ty(ret).span,
                &format!("a callback result of type `{text}` has no place in the shape table: it returns nothing or a scalar"),
            ));
        }
    }
}

fn native_callbacks(
    clause: &ForeignClause,
    signature: &Signature,
    member: &ForeignMember,
    module: &Module,
    found: &mut Vec<Finding>,
) {
    let words = clause.words.as_slice();
    if matches!(words, [none] if none.text == "none") {
        return;
    }
    let [callback, via, position, abort, value] = words else {
        found.push(Finding::new(
            "foreign-clause-shape",
            clause.span,
            "`callbacks` reads `none` or `<parameter> via <n> abort <integer>`".to_string(),
        ));
        return;
    };
    if via.text != "via" || abort.text != "abort" {
        found.push(Finding::new(
            "foreign-clause-shape",
            clause.span,
            "`callbacks` reads `none` or `<parameter> via <n> abort <integer>`".to_string(),
        ));
        return;
    }
    let function_param = member.params.iter().enumerate().find(|(index, param)| {
        signature.names.get(*index).map(String::as_str) == Some(callback.text.as_str())
            && matches!(module.ty(param.ty).kind, TypeRefKind::Fn { .. })
    });
    if function_param.is_none() {
        found.push(Finding::unsupported(
            Reason::CallbackContext,
            callback.span,
            &format!("`{}` names no function-typed parameter of `{}`, so no callback reaches foreign code", callback.text, member.name.text),
        ));
    }
    if let Some(thunk) = signature.callback_at {
        match position.text.parse::<usize>() {
            Ok(at) if at == thunk + 1 => {}
            _ => found.push(Finding::unsupported(
                Reason::CallbackContext,
                position.span,
                &format!(
                    "`via {}` is not the context of `{}`: a callback crosses as its thunk at C argument {thunk} and its context at {}, the next",
                    position.text,
                    callback.text,
                    thunk + 1
                ),
            )),
        }
    }
    if value.string || value.text.parse::<i64>().is_err() {
        found.push(Finding::new(
            "foreign-clause-shape",
            value.span,
            "`abort` takes the integer foreign code receives when the callback fails".to_string(),
        ));
    }
}

fn native_return(
    member: &ForeignMember,
    module: &Module,
    resources: &[&str],
    error: Option<&str>,
    returns: Option<&str>,
    found: &mut Vec<Finding>,
) {
    let Some(returns) = returns else {
        return;
    };
    let Some(ty) = member.return_type else {
        if returns != "value" {
            found.push(Finding::new(
                "foreign-return-mismatch",
                member.name.span,
                format!(
                    "`returns {returns}` needs a return type on `{}`",
                    member.name.text
                ),
            ));
        }
        return;
    };
    let span = module.ty(ty).span;
    let (shape, text) = classify(module, ty);
    let fine = match returns {
        "value" => matches!(shape, Shape::Integer | Shape::Float),
        "handle" => matches!(&shape, Shape::Path if resources.contains(&text.as_str())),
        "nullable-handle" => {
            matches!(&shape, Shape::Optional(handle) if resources.contains(&handle.as_str()))
        }
        _ => {
            let Some((ok, failure)) = result_parts(module, ty) else {
                found.push(Finding::new(
                    "foreign-return-mismatch",
                    span,
                    format!("`returns {returns}` pairs with `Result<_, Error>`, not `{text}`"),
                ));
                return;
            };
            if error.is_none_or(|error| error != failure) {
                found.push(Finding::new(
                    "foreign-return-mismatch",
                    span,
                    format!("the error type `{failure}` is not the binding's `error` enum"),
                ));
            }
            let (ok_shape, _) = classify(module, ok);
            let wanted = if returns == "status" {
                matches!(module.ty(ok).kind, TypeRefKind::Tuple(ref items) if items.is_empty())
            } else {
                matches!(ok_shape, Shape::Integer)
            };
            if !wanted {
                found.push(Finding::new(
                    "foreign-return-mismatch",
                    span,
                    if returns == "status" {
                        "`returns status` pairs with `Result<(), Error>`".to_string()
                    } else {
                        "`returns size-or-error` pairs with `Result<Int, Error>`".to_string()
                    },
                ));
            }
            return;
        }
    };
    if !fine {
        match shape {
            Shape::Aggregate => found.push(Finding::unsupported(
                Reason::AggregateByValue,
                span,
                &format!("a result of type `{text}` would cross by value"),
            )),
            _ => found.push(Finding::new(
                "foreign-return-mismatch",
                span,
                format!("`returns {returns}` does not produce `{text}`"),
            )),
        }
    }
}

fn component(def: &ForeignDef, module: &Module, found: &mut Vec<Finding>) {
    let mut worlds = 0;
    for clause in &def.clauses {
        if clause.key.text == "world" {
            worlds += 1;
            match clause.words.as_slice() {
                [word] if word.string && is_world(&word.text) && worlds == 1 => {}
                _ if worlds > 1 => found.push(Finding::new(
                    "foreign-duplicate-clause",
                    clause.key.span,
                    "`world` is written once per component".to_string(),
                )),
                _ => found.push(Finding::new(
                    "component-world-form",
                    clause.span,
                    "`world` takes one string of the form `package:namespace/world`".to_string(),
                )),
            }
        } else {
            found.push(Finding::new(
                "foreign-unknown-clause",
                clause.key.span,
                format!(
                    "a component has no `{}` clause: it takes `world`",
                    clause.key.text
                ),
            ));
        }
    }
    if worlds == 0 {
        found.push(Finding::new(
            "foreign-missing-clause",
            def.name.span,
            format!(
                "`{}` needs a `world` clause naming the WIT world it implements",
                def.name.text
            ),
        ));
    }
    let resources: Vec<&str> = def
        .members
        .iter()
        .filter(|member| member.kind == MemberKind::Resource)
        .map(|member| member.name.text.as_str())
        .collect();
    let mut names = HashSet::new();
    for member in &def.members {
        if !names.insert((
            member.kind == MemberKind::Resource,
            member.name.text.as_str(),
        )) {
            found.push(Finding::new(
                "duplicate-foreign-name",
                member.name.span,
                format!(
                    "`{}` is already declared in this component",
                    member.name.text
                ),
            ));
        }
        component_member(member, module, &resources, found);
        for method in &member.methods {
            component_member(method, module, &resources, found);
        }
    }
}

fn component_member(
    member: &ForeignMember,
    module: &Module,
    resources: &[&str],
    found: &mut Vec<Finding>,
) {
    // An import takes and returns plain values, so no resource is one of its types.
    let whole: &[&str] = if member.kind == MemberKind::Import {
        &[]
    } else {
        resources
    };
    for param in &member.params {
        canonical(module, param.ty, whole, resources, found);
    }
    if let Some(ty) = member.return_type {
        canonical(module, ty, whole, resources, found);
    }
}

/// `whole` holds the resources this position may name; inside another type it is empty, because a handle crosses only as a whole parameter or result.
fn canonical(
    module: &Module,
    ty: TypeId,
    whole: &[&str],
    resources: &[&str],
    found: &mut Vec<Finding>,
) {
    let reference = module.ty(ty);
    match &reference.kind {
        TypeRefKind::Path { segments, args } => {
            let name = segments.last().map_or("", |name| name.text.as_str());
            if args.is_empty() && resources.contains(&name) && !whole.contains(&name) {
                found.push(Finding::unsupported(
                    Reason::Shape,
                    reference.span,
                    &format!("resource `{name}` crosses only as a whole parameter or result of an export"),
                ));
                return;
            }
            let known = foreign_class(name).is_some()
                || matches!(name, "String" | "Bytes")
                || whole.contains(&name);
            let generic = match name {
                "List" | "Option" => args.len() == 1,
                "Result" => args.len() == 2,
                _ => false,
            };
            if !(known && args.is_empty() || generic) {
                found.push(Finding::unsupported(
                    Reason::Shape,
                    reference.span,
                    &format!("`{}` has no canonical ABI form: values cross as numbers, `String`, `Bytes`, `List`, `Option`, `Result`, tuples and this component's resources", describe(module, ty)),
                ));
                return;
            }
            for &arg in args {
                canonical(module, arg, &[], resources, found);
            }
        }
        TypeRefKind::Tuple(items) => {
            for &item in items {
                canonical(module, item, &[], resources, found);
            }
        }
        TypeRefKind::Optional(inner) => canonical(module, *inner, &[], resources, found),
        TypeRefKind::Fn { .. } => found.push(Finding::unsupported(
            Reason::ImportKind,
            reference.span,
            "a function value does not cross the canonical ABI: a component calls only the imports its declaration lists",
        )),
        TypeRefKind::Missing => {}
    }
}

fn closed<'clause>(
    clause: &'clause ForeignClause,
    key: &str,
    vocabulary: &[Cow<'static, str>],
    found: &mut Vec<Finding>,
) -> Option<&'clause str> {
    match clause.words.as_slice() {
        [word] if !word.string && has(vocabulary, &word.text) => Some(word.text.as_str()),
        [word] if !word.string => {
            found.push(Finding::new(
                "foreign-vocabulary",
                word.span,
                format!(
                    "`{}` is not a `{key}`: the closed set is {}",
                    word.text,
                    spelled(vocabulary)
                ),
            ));
            None
        }
        _ => {
            found.push(Finding::new(
                "foreign-clause-shape",
                clause.span,
                format!("`{key}` takes one word from {}", spelled(vocabulary)),
            ));
            None
        }
    }
}

fn one_word(clause: &ForeignClause, key: &str, wanted: &str, found: &mut Vec<Finding>) {
    match clause.words.as_slice() {
        [word] if !word.string => {}
        _ => found.push(Finding::new(
            "foreign-clause-shape",
            clause.span,
            format!("`{key}` takes {wanted}"),
        )),
    }
}

fn check_symbol(word: &ClauseWord, found: &mut Vec<Finding>) {
    let text = word.text.as_str();
    let valid = text
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid {
        found.push(Finding::new(
            "foreign-symbol",
            word.span,
            format!("`{text}` is not a C symbol: letters, digits and underscores, not starting with a digit"),
        ));
    }
}

fn has(vocabulary: &[Cow<'static, str>], word: &str) -> bool {
    vocabulary.iter().any(|known| known == word)
}

/// The class a named scalar crosses a native binding as, by any of its spellings.
pub(crate) fn foreign_class(name: &str) -> Option<ForeignClass> {
    match builtin_type(name)? {
        BuiltinType::Scalar(row, _) => row.foreign,
        BuiltinType::Container(_) => None,
    }
}

fn spelled(vocabulary: &[Cow<'static, str>]) -> String {
    vocabulary
        .iter()
        .map(|word| format!("`{word}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn is_world(text: &str) -> bool {
    let part = |text: &str| {
        text.chars()
            .next()
            .is_some_and(|first| first.is_ascii_lowercase())
            && text
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    let Some((package, rest)) = text.split_once(':') else {
        return false;
    };
    let Some((namespace, world)) = rest.split_once('/') else {
        return false;
    };
    let world = world.split_once('@').map_or(world, |(world, _)| world);
    part(package) && part(namespace) && part(world)
}

enum Shape {
    Integer,
    Float,
    Text,
    View,
    Function,
    Aggregate,
    Optional(String),
    Path,
}

fn classify(module: &Module, ty: TypeId) -> (Shape, String) {
    let text = describe(module, ty);
    let shape = match &module.ty(ty).kind {
        TypeRefKind::Path { segments, args } => {
            let name = segments.last().map_or("", |name| name.text.as_str());
            match (name, args.as_slice()) {
                (name, []) if foreign_class(name) == Some(ForeignClass::Integer) => Shape::Integer,
                (name, []) if foreign_class(name) == Some(ForeignClass::Float) => Shape::Float,
                ("String", []) => Shape::Text,
                ("Bytes", []) => Shape::View,
                ("Option", [inner]) => Shape::Optional(describe(module, *inner)),
                ("List" | "Map" | "Set" | "Deque", _) => Shape::Aggregate,
                _ => Shape::Path,
            }
        }
        TypeRefKind::Optional(inner) => Shape::Optional(describe(module, *inner)),
        TypeRefKind::Tuple(items) if !items.is_empty() => Shape::Aggregate,
        TypeRefKind::Fn { .. } => Shape::Function,
        TypeRefKind::Tuple(_) | TypeRefKind::Missing => Shape::Path,
    };
    (shape, text)
}

fn result_parts(module: &Module, ty: TypeId) -> Option<(TypeId, String)> {
    match &module.ty(ty).kind {
        TypeRefKind::Path { segments, args }
            if segments.last().is_some_and(|name| name.text == "Result") && args.len() == 2 =>
        {
            Some((args[0], describe(module, args[1])))
        }
        _ => None,
    }
}

pub(crate) fn describe(module: &Module, ty: TypeId) -> String {
    match &module.ty(ty).kind {
        TypeRefKind::Path { segments, args } => {
            let path = segments
                .iter()
                .map(|name| name.text.as_str())
                .collect::<Vec<_>>()
                .join(".");
            if args.is_empty() {
                path
            } else {
                let args: Vec<_> = args.iter().map(|&arg| describe(module, arg)).collect();
                format!("{path}<{}>", args.join(", "))
            }
        }
        TypeRefKind::Tuple(items) => {
            let items: Vec<_> = items.iter().map(|&item| describe(module, item)).collect();
            format!("({})", items.join(", "))
        }
        TypeRefKind::Optional(inner) => format!("{}?", describe(module, *inner)),
        TypeRefKind::Fn { .. } => "fn(..)".to_string(),
        TypeRefKind::Missing => "?".to_string(),
    }
}

pub(crate) fn param_name<'module>(module: &'module Module, param: &Param) -> Option<&'module Name> {
    match &module.pat(param.pat).kind {
        PatKind::Path {
            segments,
            args: None,
        } if segments.len() == 1 => segments.first(),
        _ => None,
    }
}
