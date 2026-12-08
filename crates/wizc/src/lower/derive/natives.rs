//! The wrappers of every `binding` declaration, as tree nodes: each function is one guarded primitive call and the mapping of its result ([ADR-0195], [ADR-0229]).

use crate::ast::{
    ForeignCall, ForeignDef, ForeignKind, ForeignMember, Item, Module, Param, Stmt, TypeId,
    TypeRefKind, UsesClause,
};
use crate::compiler_control::CompilerError;
use crate::foreign::binding;
use crate::foreign::contract::{Spliced, SplicedMember, param_name};
use wizir::expr::BinOp;
use wizir::foreign::binding::{Binding, Function as Contract, Returns};
use wizir::ids::ExprId;

use super::tree::{Function, Tree};

pub(super) fn build(tree: &mut Tree<'_, '_, '_, '_>) -> Result<(), CompilerError> {
    let mut declarations = Vec::new();
    for (item, def) in tree.module().items.iter().enumerate() {
        tree.meter().work(1)?;
        let Item::Foreign(def) = def else {
            continue;
        };
        if def.kind != ForeignKind::Binding {
            continue;
        }
        let module = tree.module();
        let (Some(binding), Some(words)) = (binding::read(def, module), Spliced::read(def, module))
        else {
            continue;
        };
        let item = u32::try_from(item).map_err(|_| tree.meter().overflow_error())?;
        declarations.push((item, def.clone(), binding, words, from_code(module, def)));
    }
    for (item, def, binding, words, failure) in declarations {
        let start = tree.start_wrapper()?;
        wrap(tree, (&def, &binding, &words, failure.as_slice()), item)?;
        tree.finish_wrapper(start, item)?;
    }
    Ok(())
}

type Declared<'declared> = (
    &'declared ForeignDef,
    &'declared Binding,
    &'declared Spliced,
    &'declared [String],
);

fn wrap(
    tree: &mut Tree<'_, '_, '_, '_>,
    (def, binding, words, failure): Declared<'_>,
    item: u32,
) -> Result<(), CompilerError> {
    let public = def.public;
    tree.place(def.name.span);
    let int = tree.path_type(&["Int"], Vec::new())?;
    tree.structure(
        words.kind.as_str(),
        vec![("tag", int)],
        (public, false, false),
    )?;
    let zero = tree.int(0)?;
    let tag = tree.labeled("tag", zero)?;
    let value = tree.call_path(&[words.kind.as_str()], vec![tag])?;
    tree.constant(words.name.as_str(), value, public)?;
    let clauses = def
        .clauses
        .iter()
        .filter(|clause| clause.key.text == "resource")
        .filter_map(|clause| clause.words.first());
    for (index, (name, clause)) in words.resources.iter().zip(clauses).enumerate() {
        tree.place(clause.span);
        let at = def
            .members
            .len()
            .checked_add(index)
            .and_then(|at| u32::try_from(at).ok())
            .ok_or_else(|| tree.meter().overflow_error())?;
        let int = tree.path_type(&["Int"], Vec::new())?;
        tree.structure(name.as_str(), vec![("handle", int)], (public, public, true))?;
        close(tree, name.as_str(), (item, at), public)?;
    }
    let members = def
        .members
        .iter()
        .zip(&binding.functions)
        .zip(&words.members);
    for (at, ((member, contract), spliced)) in members.enumerate() {
        let at = u32::try_from(at).map_err(|_| tree.meter().overflow_error())?;
        function(
            tree,
            (def, binding, words, failure),
            (member, contract, spliced),
            (item, at),
        )?;
    }
    Ok(())
}

/// `close(owner)`: the resource's cleanup, simulated or called.
fn close(
    tree: &mut Tree<'_, '_, '_, '_>,
    name: &str,
    (item, at): (u32, u32),
    public: bool,
) -> Result<(), CompilerError> {
    let handle = tree.bind("handle")?;
    let status = tree.bind("status")?;
    let owner_type = tree.path_type(&[name], Vec::new())?;
    let owner = tree.param("owner", owner_type, (false, false))?;
    let operands = vec![
        tree.int(item.into())?,
        tree.int(at.into())?,
        tree.local(&handle)?,
    ];
    let simulated = tree.primitive("native_twin", operands, None)?;
    let operands = vec![
        tree.int(item.into())?,
        tree.int(at.into())?,
        tree.local(&handle)?,
    ];
    let reach = ForeignCall {
        item,
        member: at,
        method: None,
    };
    let call = tree.primitive("native_call", operands, Some(reach))?;
    let status = tree.binder(&status)?;
    let int = tree.path_type(&["Int"], Vec::new())?;
    let bound = tree.let_(status, Some(int), call);
    let unit = tree.unit()?;
    let real = tree.block(vec![bound], Some(unit))?;
    let unit = tree.unit()?;
    let guarded = tree.choose(simulated, unit, real)?;
    let handle = tree.binder(&handle)?;
    let pattern = tree.constructor_pat(&[name], vec![(Some("handle"), handle)])?;
    let arm = tree.wrapped(guarded)?;
    let owner_value = tree.local("owner")?;
    let matched = tree.matching(owner_value, vec![Tree::arm(pattern, arm)])?;
    let body = tree.block(Vec::new(), Some(matched))?;
    let name = tree.name("close")?;
    tree.function(Function {
        name,
        params: vec![owner],
        return_type: None,
        uses: None,
        body,
        public,
        conformance: None,
    })
}

fn function(
    tree: &mut Tree<'_, '_, '_, '_>,
    (def, binding, words, failure): Declared<'_>,
    (member, contract, spliced): (&ForeignMember, &Contract, &SplicedMember),
    (item, at): (u32, u32),
) -> Result<(), CompilerError> {
    tree.place(member.name.span);
    let public = def.public;
    let Parameters {
        params,
        arguments,
        uses,
    } = parameters(tree, (words, member, spliced), public)?;
    let return_type = member
        .return_type
        .map(|ty| tree.copy_type(ty, false))
        .transpose()?;
    let simulated = match words.twin {
        Some(_) => None,
        None => Some(tree.bind("simulated")?),
    };
    let raw = tree.bind("raw")?;
    let mut views = Vec::new();
    for (param, argument) in member.params.iter().zip(&arguments) {
        if param.inout {
            views.push((argument.clone(), tree.bind("region")?));
        }
    }
    let call = Call {
        binding,
        member,
        spliced,
        arguments: &arguments,
        item,
        at,
    };
    let twin_operands = call.operands(tree)?;
    let twin_check = tree.primitive("native_twin", twin_operands, None)?;
    let operands = call.operands(tree)?;
    let reach = ForeignCall {
        item,
        member: at,
        method: None,
    };
    let primitive = tree.primitive("native_call", operands, Some(reach))?;
    let real = real_call(tree, (member, contract), primitive, &raw, &views)?;
    let mapped = result(tree, (words, member, failure), &contract.returns, &raw)?;
    let body = match (&words.twin, simulated) {
        (Some(twin), _) => {
            let mut passed = Vec::new();
            for (param, argument) in member.params.iter().zip(&arguments) {
                let value = tree.local(argument)?;
                passed.push(if param.inout {
                    Tree::lent(value)
                } else if call.is_handle(tree.module(), param) {
                    Tree::arg(tree.field(value, "handle")?)
                } else {
                    Tree::arg(value)
                });
            }
            let simulated = tree.call_path(&[twin.as_str(), spliced.name.as_str()], passed)?;
            let simulated = if matches!(contract.returns, Returns::Handle | Returns::NullableHandle)
            {
                let target = tree.binder(&raw)?;
                let int = tree.path_type(&["Int"], Vec::new())?;
                let bound = tree.let_(target, Some(int), simulated);
                let made = result(tree, (words, member, failure), &contract.returns, &raw)?;
                tree.block(vec![bound], Some(made))?
            } else {
                simulated
            };
            let real = tree.block(real, Some(mapped))?;
            let guarded = tree.choose(twin_check, simulated, real)?;
            tree.block(Vec::new(), Some(guarded))?
        }
        (None, Some(simulated)) => {
            let target = tree.binder(&simulated)?;
            let boolean = tree.path_type(&["Bool"], Vec::new())?;
            let mut statements = vec![tree.let_(target, Some(boolean), twin_check)];
            statements.extend(real);
            tree.block(statements, Some(mapped))?
        }
        (None, None) => return Err(tree.meter().stop_error(CompilerError::Invalidated)),
    };
    let name = tree.name(spliced.name.as_str())?;
    tree.function(Function {
        name,
        params,
        return_type,
        uses,
        body,
        public,
        conformance: None,
    })
}

/// A binding function's parameters, the name each argument is passed by, and its row.
struct Parameters {
    params: Vec<Param>,
    arguments: Vec<String>,
    uses: Option<UsesClause>,
}

/// The binding read first, then each parameter as written, its argument's name, and the row of the
/// member and of each callback it takes; each callback's holder is built before the function.
fn parameters(
    tree: &mut Tree<'_, '_, '_, '_>,
    (words, member, spliced): (&Spliced, &ForeignMember, &SplicedMember),
    public: bool,
) -> Result<Parameters, CompilerError> {
    let kind = tree.path_type(&[words.kind.as_str()], Vec::new())?;
    let mut params = vec![tree.param("_binding", kind, (false, true))?];
    let mut arguments = Vec::new();
    let mut rows: Vec<String> = member
        .uses
        .iter()
        .flat_map(|uses| uses.effects.iter().map(crate::ast::EffectPath::text))
        .collect();
    for param in &member.params {
        tree.meter().work(1)?;
        let written = param_name(tree.module(), param).map(|name| name.text.clone());
        let name = match written {
            Some(name) => name,
            None => tree.bind("argument")?,
        };
        if let TypeRefKind::Fn {
            uses: Some(uses), ..
        } = &tree.module().ty(param.ty).kind
        {
            rows.extend(uses.effects.iter().map(crate::ast::EffectPath::text));
        }
        if is_callable(tree.module(), param.ty) {
            let call = tree.copy_type(param.ty, true)?;
            tree.structure(
                spliced.holder.as_str(),
                vec![("call", call)],
                (public, false, false),
            )?;
        }
        let ty = tree.copy_type(param.ty, true)?;
        params.push(tree.param(&name, ty, (param.inout, param.read))?);
        arguments.push(name);
    }
    rows.sort();
    rows.dedup();
    let uses = if rows.is_empty() {
        None
    } else {
        Some(tree.effects(&rows)?)
    };
    Ok(Parameters {
        params,
        arguments,
        uses,
    })
}

/// The primitive call bound to `raw`, with a region for each `inout` view written back to it.
fn real_call(
    tree: &mut Tree<'_, '_, '_, '_>,
    (member, contract): (&ForeignMember, &Contract),
    primitive: ExprId,
    raw: &str,
    views: &[(String, String)],
) -> Result<Vec<Stmt>, CompilerError> {
    let raw_type = match contract.returns {
        Returns::Value(_) => match member.return_type {
            Some(ty) => tree.copy_type(ty, false)?,
            None => tree.tuple_type(Vec::new())?,
        },
        _ => tree.path_type(&["Int"], Vec::new())?,
    };
    let mut real = Vec::new();
    if views.is_empty() {
        let target = tree.binder(raw)?;
        real.push(tree.let_(target, Some(raw_type), primitive));
    } else {
        let mut targets = vec![tree.binder(raw)?];
        let mut shape = vec![raw_type];
        for (_, region) in views {
            targets.push(tree.binder(region)?);
            shape.push(tree.path_type(&["Bytes"], Vec::new())?);
        }
        let target = tree.tuple_pat(targets)?;
        let shape = tree.tuple_type(shape)?;
        real.push(tree.let_(target, Some(shape), primitive));
    }
    for (view, region) in views {
        let target = tree.local(view)?;
        let value = tree.local(region)?;
        real.push(tree.assign(target, value));
    }
    Ok(real)
}

/// What a binding function passes its primitive call.
struct Call<'call> {
    binding: &'call Binding,
    member: &'call ForeignMember,
    spliced: &'call SplicedMember,
    arguments: &'call [String],
    item: u32,
    at: u32,
}

impl Call<'_> {
    /// The declaration, the member, then each argument: a callable in its holder, a resource as its handle.
    fn operands(&self, tree: &mut Tree<'_, '_, '_, '_>) -> Result<Vec<ExprId>, CompilerError> {
        let mut operands = vec![tree.int(self.item.into())?, tree.int(self.at.into())?];
        for (param, argument) in self.member.params.iter().zip(self.arguments) {
            tree.meter().work(1)?;
            let value = tree.local(argument)?;
            let operand = if is_callable(tree.module(), param.ty) {
                let call = tree.labeled("call", value)?;
                tree.call_path(&[self.spliced.holder.as_str()], vec![call])?
            } else if self.is_handle(tree.module(), param) {
                tree.field(value, "handle")?
            } else {
                value
            };
            operands.push(operand);
        }
        Ok(operands)
    }

    fn is_handle(&self, module: &Module, param: &Param) -> bool {
        self.binding
            .resources
            .iter()
            .any(|resource| is_path(module, param.ty, &resource.name))
    }
}

/// The expression that makes the function's result from `raw`, the C result, where `failure` makes an error.
fn result(
    tree: &mut Tree<'_, '_, '_, '_>,
    (words, member, failure): (&Spliced, &ForeignMember, &[String]),
    returns: &Returns,
    raw: &str,
) -> Result<ExprId, CompilerError> {
    match returns {
        Returns::Value(_) => tree.local(raw),
        Returns::Status => {
            let value = tree.local(raw)?;
            let zero = tree.int(0)?;
            let condition = tree.binary(BinOp::Eq, value, zero)?;
            let unit = tree.unit()?;
            let ok = tree.call_prelude("Ok", vec![Tree::arg(unit)])?;
            let err = error(tree, failure, raw)?;
            tree.choose(condition, ok, err)
        }
        Returns::SizeOrError => {
            let value = tree.local(raw)?;
            let zero = tree.int(0)?;
            let condition = tree.binary(BinOp::Lt, value, zero)?;
            let err = error(tree, failure, raw)?;
            let value = tree.local(raw)?;
            let ok = tree.call_prelude("Ok", vec![Tree::arg(value)])?;
            tree.choose(condition, err, ok)
        }
        Returns::Handle => {
            let Some(path) = member
                .return_type
                .and_then(|ty| type_path(tree.module(), ty))
            else {
                return Err(tree.meter().stop_error(CompilerError::Invalidated));
            };
            handle(tree, &path, raw)
        }
        Returns::NullableHandle => {
            let path = member
                .return_type
                .and_then(|ty| inner(tree.module(), ty))
                .and_then(|ty| type_path(tree.module(), ty))
                .or_else(|| words.resources.first().map(|name| vec![name.to_string()]));
            let Some(path) = path else {
                return Err(tree.meter().stop_error(CompilerError::Invalidated));
            };
            let value = tree.local(raw)?;
            let zero = tree.int(0)?;
            let condition = tree.binary(BinOp::Eq, value, zero)?;
            let none = tree.prelude("None")?;
            let made = handle(tree, &path, raw)?;
            let some = tree.call_prelude("Some", vec![Tree::arg(made)])?;
            tree.choose(condition, none, some)
        }
    }
}

/// `Path(handle: raw)`.
fn handle(
    tree: &mut Tree<'_, '_, '_, '_>,
    path: &[String],
    raw: &str,
) -> Result<ExprId, CompilerError> {
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    let value = tree.local(raw)?;
    let handle = tree.labeled("handle", value)?;
    tree.call_path(&path, vec![handle])
}

/// `Err(from_code(raw))`.
fn error(
    tree: &mut Tree<'_, '_, '_, '_>,
    failure: &[String],
    raw: &str,
) -> Result<ExprId, CompilerError> {
    let failure: Vec<&str> = failure.iter().map(String::as_str).collect();
    let value = tree.local(raw)?;
    let code = tree.call_path(&failure, vec![Tree::arg(value)])?;
    tree.call_prelude("Err", vec![Tree::arg(code)])
}

fn is_callable(module: &Module, ty: TypeId) -> bool {
    matches!(module.ty(ty).kind, TypeRefKind::Fn { .. })
}

fn type_path(module: &Module, ty: TypeId) -> Option<Vec<String>> {
    match &module.ty(ty).kind {
        TypeRefKind::Path { segments, args } if args.is_empty() => Some(
            segments
                .iter()
                .map(|segment| segment.text.clone())
                .collect(),
        ),
        _ => None,
    }
}

fn inner(module: &Module, ty: TypeId) -> Option<TypeId> {
    match &module.ty(ty).kind {
        TypeRefKind::Optional(inner) => Some(*inner),
        TypeRefKind::Path { segments, args }
            if segments.last()?.text == "Option" && args.len() == 1 =>
        {
            Some(args[0])
        }
        _ => None,
    }
}

fn is_path(module: &Module, ty: TypeId, name: &str) -> bool {
    matches!(&module.ty(ty).kind, TypeRefKind::Path { segments, args }
        if args.is_empty() && segments.last().is_some_and(|last| last.text == name))
}

/// The path of the `error` enum's `from_code`: local to this module, or behind the module an import of the enum names.
fn from_code(module: &Module, def: &ForeignDef) -> Vec<String> {
    let error = def.header("error").unwrap_or_default();
    let imported = module.items.iter().find_map(|item| match item {
        Item::Import(import) if import.bound_name().is_some_and(|name| name.text == error) => {
            import
                .path
                .len()
                .checked_sub(2)
                .map(|at| import.path[at].text.clone())
        }
        _ => None,
    });
    match imported {
        Some(qualifier) => vec![qualifier, "from_code".to_string()],
        None => vec!["from_code".to_string()],
    }
}
