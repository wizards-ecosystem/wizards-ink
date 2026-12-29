use crate::ast;
use crate::check::transaction::TransferredVec;
use crate::check::transaction::retire::{Retirement, prepare_diagnostic, push_diagnostic_fixit};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::diagnostics::{new_edits, push_edit};
use crate::compiler_control::materialize::text_eq;
use crate::diagnostics::{Applicability, Diagnostic, Severity};
use crate::naming::{NameClass, canonicalize_in, is_canonical_in};
use wizir::span::Span;

struct Names<'budget> {
    budget: &'budget dyn Budget,
    diagnostics: TransferredVec<Diagnostic>,
}

impl Names<'_> {
    fn module(&mut self, module: &ast::Module) -> Result<(), CompilerError> {
        for item in module.written_items() {
            self.budget.work(1)?;
            self.item(item)?;
        }
        // A generated binder is spelled so no program can write it, or copies a name checked where it is written.
        let written = module
            .generated
            .map_or(module.pats.len(), |generated| generated.pats as usize);
        for pat in module.pats.iter().take(written) {
            self.budget.work(1)?;
            self.binder(pat)?;
        }
        self.budget.poll()
    }

    fn item(&mut self, item: &ast::Item) -> Result<(), CompilerError> {
        match item {
            ast::Item::Import(import) => self.import(import),
            ast::Item::Struct(def) => {
                self.check(&def.name, NameClass::UpperCamel, "type")?;
                self.generics(&def.generics)?;
                for field in &def.fields {
                    self.budget.work(1)?;
                    self.check(&field.name, NameClass::Snake, "field")?;
                }
                Ok(())
            }
            ast::Item::Enum(def) => {
                self.check(&def.name, NameClass::UpperCamel, "type")?;
                self.generics(&def.generics)?;
                for variant in &def.variants {
                    self.budget.work(1)?;
                    self.check(&variant.name, NameClass::UpperCamel, "enum variant")?;
                    for label in &variant.labels {
                        self.budget.work(1)?;
                        self.check(label, NameClass::Snake, "field")?;
                    }
                }
                Ok(())
            }
            ast::Item::Fn(def) => {
                self.check(&def.name, NameClass::Snake, "function")?;
                self.generics(&def.generics)
            }
            ast::Item::Const(def) => self.check(&def.name, NameClass::Snake, "module value"),
            ast::Item::Effect(def) => {
                for segment in &def.path {
                    self.budget.work(1)?;
                    self.check(segment, NameClass::Snake, "effect")?;
                }
                Ok(())
            }
            ast::Item::Test(_) => Ok(()),
            ast::Item::Interface(def) => {
                self.check(&def.name, NameClass::UpperCamel, "interface")?;
                self.generics(&def.generics)?;
                for requirement in &def.requirements {
                    self.budget.work(1)?;
                    self.check(&requirement.name, NameClass::Snake, "requirement")?;
                    self.generics(&requirement.generics)?;
                }
                Ok(())
            }
            ast::Item::Conform(def) => self.generics(&def.generics),
            ast::Item::Foreign(def) => {
                self.check(&def.name, NameClass::Snake, "foreign declaration")?;
                for member in &def.members {
                    self.budget.work(1)?;
                    let class = if member.kind == ast::MemberKind::Resource {
                        NameClass::UpperCamel
                    } else {
                        NameClass::Snake
                    };
                    self.check(&member.name, class, "foreign member")?;
                    for method in &member.methods {
                        self.budget.work(1)?;
                        self.check(&method.name, NameClass::Snake, "foreign member")?;
                    }
                }
                Ok(())
            }
        }
    }

    fn binder(&mut self, pat: &ast::Pat) -> Result<(), CompilerError> {
        if let ast::PatKind::Path {
            segments,
            args: None,
        } = &pat.kind
            && let [name] = segments.as_slice()
        {
            self.budget.work(1)?;
            if !name
                .text
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_uppercase)
            {
                self.check(name, NameClass::Binder, "binding")?;
            }
        }
        Ok(())
    }

    fn import(&mut self, import: &ast::Import) -> Result<(), CompilerError> {
        let (last, prefix) = match import.path.split_last() {
            Some((last, prefix)) => (Some(last), prefix),
            None => (None, &import.path[..]),
        };
        for segment in prefix {
            self.budget.work(1)?;
            self.check(segment, NameClass::Snake, "module path")?;
        }
        let class = match last {
            Some(name) if is_canonical_in(self.budget, &name.text, NameClass::UpperCamel)? => {
                NameClass::UpperCamel
            }
            _ => NameClass::Snake,
        };
        if let Some(last) = last {
            self.check(last, class, "module path")?;
        }
        if let Some(binding) = &import.binding {
            self.check(binding, class, "import binding")?;
            if let Some(last) = last {
                self.redundant_alias(last, binding)?;
            }
        }
        Ok(())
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
            NameClass::Snake => {
                "snake_case: lowercase words joined by `_`, each starting with a letter"
            }
            NameClass::Binder => "snake_case with at most one leading underscore",
            NameClass::UpperCamel => {
                "UpperCamel starts with a capital and uses only letters and digits, with no adjacent capitals"
            }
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
}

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
    let result = names.module(module);
    match result {
        Ok(()) => Ok(names.diagnostics),
        Err(error) => Err(names.diagnostics.finish().reject_in(budget, error)),
    }
}
