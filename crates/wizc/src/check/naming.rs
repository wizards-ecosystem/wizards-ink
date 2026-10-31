use crate::ast;
use crate::check::transaction::TransferredVec;
use crate::check::transaction::retire::{Retirement, prepare_diagnostic, push_diagnostic_fixit};
use crate::compiler_control::CompilerError;
use crate::compiler_control::diagnostics::{new_edits, push_edit};
use crate::compiler_control::materialize::{Budget, text_eq};
use crate::diagnostics::{Applicability, Diagnostic, Severity};
use crate::naming::{NameClass, canonicalize_in, is_canonical_in};
use crate::span::Span;

pub(super) fn check_module(
    budget: &dyn Budget,
    module: &ast::Module,
) -> Result<TransferredVec<Diagnostic>, CompilerError> {
    budget.work(1)?;
    let diagnostics = TransferredVec::new(budget)?;
    let mut names = Names {
        budget,
        diagnostics,
    };
    let result = (|| {
        for item in module.written_items() {
            budget.work(1)?;
            match item {
                ast::Item::Import(import) => {
                    let (last, prefix) = match import.path.split_last() {
                        Some((last, prefix)) => (Some(last), prefix),
                        None => (None, &import.path[..]),
                    };
                    for segment in prefix {
                        budget.work(1)?;
                        names.check(segment, NameClass::Snake, "module path")?;
                    }
                    let class = match last {
                        Some(name)
                            if is_canonical_in(budget, &name.text, NameClass::UpperCamel)? =>
                        {
                            NameClass::UpperCamel
                        }
                        _ => NameClass::Snake,
                    };
                    if let Some(last) = last {
                        names.check(last, class, "module path")?;
                    }
                    if let Some(binding) = &import.binding {
                        names.check(binding, class, "import binding")?;
                        if let Some(last) = last {
                            names.redundant_alias(last, binding)?;
                        }
                    }
                }
                ast::Item::Struct(def) => {
                    names.check(&def.name, NameClass::UpperCamel, "type")?;
                    names.generics(&def.generics)?;
                    for field in &def.fields {
                        budget.work(1)?;
                        names.check(&field.name, NameClass::Snake, "field")?;
                    }
                }
                ast::Item::Enum(def) => {
                    names.check(&def.name, NameClass::UpperCamel, "type")?;
                    names.generics(&def.generics)?;
                    for variant in &def.variants {
                        budget.work(1)?;
                        names.check(&variant.name, NameClass::UpperCamel, "enum variant")?;
                        for label in &variant.labels {
                            budget.work(1)?;
                            names.check(label, NameClass::Snake, "field")?;
                        }
                    }
                }
                ast::Item::Fn(def) => {
                    names.check(&def.name, NameClass::Snake, "function")?;
                    names.generics(&def.generics)?;
                }
                ast::Item::Const(def) => {
                    names.check(&def.name, NameClass::Snake, "module value")?;
                }
                ast::Item::Effect(def) => {
                    for segment in &def.path {
                        budget.work(1)?;
                        names.check(segment, NameClass::Snake, "effect")?;
                    }
                }
                ast::Item::Test(_) => {}
                ast::Item::Interface(def) => {
                    names.check(&def.name, NameClass::UpperCamel, "interface")?;
                    names.generics(&def.generics)?;
                    for requirement in &def.requirements {
                        budget.work(1)?;
                        names.check(&requirement.name, NameClass::Snake, "requirement")?;
                        names.generics(&requirement.generics)?;
                    }
                }
                ast::Item::Conform(def) => names.generics(&def.generics)?,
            }
        }
        for pat in &module.pats {
            budget.work(1)?;
            if let ast::PatKind::Path {
                segments,
                args: None,
            } = &pat.kind
                && let [name] = segments.as_slice()
            {
                budget.work(1)?;
                if !name
                    .text
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_uppercase)
                {
                    names.check(name, NameClass::Binder, "binding")?;
                }
            }
        }
        budget.poll()
    })();
    match result {
        Ok(()) => Ok(names.diagnostics),
        Err(error) => Err(names.diagnostics.finish().reject_in(budget, error)),
    }
}

struct Names<'budget> {
    budget: &'budget dyn Budget,
    diagnostics: TransferredVec<Diagnostic>,
}

impl Names<'_> {
    fn generics(&mut self, generics: &[ast::GenericParam]) -> Result<(), CompilerError> {
        for generic in generics {
            self.budget.work(1)?;
            self.check(&generic.name, NameClass::UpperCamel, "generic parameter")?;
        }
        Ok(())
    }

    /// `import std.fs as fs` binds what `import std.fs` already does.
    fn redundant_alias(
        &mut self,
        last: &ast::Name,
        alias: &ast::Name,
    ) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        if !text_eq(self.budget, &last.text, &alias.text)? {
            return Ok(());
        }
        let text = &alias.text;
        let mut diagnostic = prepare_diagnostic(
            self.budget,
            Severity::Warning,
            "redundant-import-alias",
            alias.span,
        )?
        .create(format_args!(
            "an import already binds its last segment, so `as {text}` repeats it: remove the alias"
        ))?;
        let mut edits = new_edits(self.budget)?;
        let mut capacity = 0;
        let pushed = push_edit(
            self.budget,
            &mut edits,
            &mut capacity,
            Span::new(last.span.end, alias.span.end),
            format_args!(""),
        );
        if let Err(error) = pushed {
            return diagnostic.finish_in(self.budget, Err(error));
        }
        if let Err(error) = push_diagnostic_fixit(
            self.budget,
            &mut diagnostic,
            &mut 0,
            format_args!("remove `as {text}`"),
            edits,
            Applicability::MachineApplicable,
        ) {
            return diagnostic.finish_in(self.budget, Err(error));
        }
        self.diagnostics.push(self.budget, diagnostic)
    }

    fn check(
        &mut self,
        name: &ast::Name,
        class: NameClass,
        role: &str,
    ) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        // A missing name was refused where the parser met it.
        if name.text.is_empty() || is_canonical_in(self.budget, &name.text, class)? {
            return Ok(());
        }
        let expected = match class {
            NameClass::Snake => "snake_case",
            NameClass::Binder => "snake_case with at most one leading underscore",
            NameClass::UpperCamel => "UpperCamel",
        };
        let canonical = canonicalize_in(self.budget, &name.text, class)?;
        let text = &name.text;
        let producer =
            prepare_diagnostic(self.budget, Severity::Error, "noncanonical-name", name.span)?;
        let diagnostic = match &canonical {
            Some(canonical) => producer.create(format_args!(
                "`{text}` is not a canonical {role} name; use `{canonical}` ({expected})"
            ))?,
            None => producer.create(format_args!(
                "`{text}` is not a canonical {role} name ({expected})"
            ))?,
        };
        let retirement = (|| {
            let retirement = canonical.retirement_work_in(self.budget)?;
            self.budget.work(retirement)?;
            self.budget.poll()
        })();
        drop(canonical);
        if let Err(error) = retirement {
            return diagnostic.finish_in(self.budget, Err(error));
        }
        self.diagnostics.push(self.budget, diagnostic)
    }
}

#[cfg(test)]
mod tests;
