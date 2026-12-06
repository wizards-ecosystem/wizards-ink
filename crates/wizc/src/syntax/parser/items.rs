use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::diagnostics::Applicability;
use crate::span::Span;
use crate::syntax::kind::NodeKind::{
    ConformItem, ConformTarget, ConstItem, EffectItem, EnumItem, ErrorTree, FieldDef,
    ImportBinding, ImportItem, InterfaceItem, Module, RequirementItem, StructItem, TestItem,
    VariantDef,
};

use super::driver::Rule;
use super::{Parser, T};

impl<M: Budget> Parser<'_, '_, M> {
    pub(super) fn module(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        loop {
            self.skip_newlines()?;
            if self.at_eof()? {
                break;
            }
            let before = self.position;
            self.item()?;
            if !self.at(T::Newline)? && !self.at_eof()? {
                if !self.at_rejected()? {
                    self.error_here(
                        "expected",
                        format_args!("expected a newline after this item"),
                    )?;
                }
                self.sync_to_newline()?;
            }
            if self.position == before {
                self.advance_with_error("expected-item", format_args!("expected an item"))?;
                if self.position == before {
                    self.advance()?;
                }
            }
        }
        self.close(mark, Module)?;
        Ok(())
    }

    fn item(&mut self) -> Result<(), CompilerError> {
        let after_pub = usize::from(self.at(T::Pub)?);
        let opaque = self.nth(after_pub)? == T::Opaque;
        let kind = self.nth(after_pub + usize::from(opaque))?;
        if opaque && !matches!(kind, T::Struct | T::Resource | T::Enum) {
            self.error_here(
                "opaque-item",
                format_args!("`opaque` seals a `struct`, `enum`, or `resource` representation"),
            )?;
            self.sync_to_newline()?;
            return Ok(());
        }
        if after_pub == 1 && matches!(kind, T::Import | T::Test) {
            self.error_here(
                "expected-item",
                format_args!("`pub` marks a declaration; an `import` or a `test` takes none"),
            )?;
            let visibility = self.open()?;
            self.advance()?;
            self.close(visibility, ErrorTree)?;
        }
        if let Some(boundary) = self.foreign_head(after_pub)? {
            return self.foreign_item(boundary);
        }
        match kind {
            T::Import => self.import_item()?,
            T::Struct | T::Resource => self.struct_item()?,
            T::Enum => self.enum_item()?,
            T::Fn => self.fn_item()?,
            T::Let => self.const_item()?,
            T::Test => self.test_item()?,
            T::Effect => self.effect_item()?,
            T::Interface => self.interface_item()?,
            T::Conform => self.conform_item()?,
            // A reserved word here names a whole construct Wizzy does not have, so the whole construct is refused.
            T::Reserved => {
                let visibility = if after_pub == 1 {
                    let mark = self.open()?;
                    self.advance()?;
                    Some(mark)
                } else {
                    None
                };
                let diagnostic = self.reserved_diagnostic()?;
                self.push_diagnostic(diagnostic)?;
                let mark = match visibility {
                    Some(mark) => mark,
                    None => self.open()?,
                };
                self.advance()?;
                while !self.at(T::Newline)? && !self.at(T::LBrace)? && !self.at_eof()? {
                    self.advance()?;
                }
                if self.at(T::LBrace)? {
                    self.skip_balanced(false)?;
                }
                self.close(mark, ErrorTree)?;
            }
            // The string this marker closes was already refused where it opened.
            T::HoleRejected | T::StringRejected => self.sync_to_newline()?,
            _ => {
                self.error_here(
                    "expected-item",
                    format_args!(
                        "expected an item: `import`, `struct`, `enum`, `interface`, \
                         `conform`, `fn`, `let`, or `test`"
                    ),
                )?;
                self.sync_to_newline()?;
            }
        }
        Ok(())
    }

    fn sync_to_newline(&mut self) -> Result<(), CompilerError> {
        if self.at(T::Newline)? || self.at_eof()? {
            return Ok(());
        }
        let mark = self.open()?;
        while !self.at(T::Newline)? && !self.at_eof()? {
            self.advance()?;
        }
        self.close(mark, ErrorTree)?;
        Ok(())
    }

    fn import_item(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.expect(T::Import)?;
        self.expect(T::Ident)?;
        while self.at(T::Dot)? {
            self.path_colons()?;
            if matches!(self.nth(1)?, T::Star | T::LBrace) {
                self.import_list()?;
                break;
            }
            self.advance()?;
            self.expect(T::Ident)?;
        }
        if self.at(T::As)? {
            let binding = self.open()?;
            self.advance()?;
            self.expect(T::Ident)?;
            self.close(binding, ImportBinding)?;
        }
        self.close(mark, ImportItem)?;
        Ok(())
    }

    fn struct_item(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.eat(T::Pub)?;
        self.eat(T::Opaque)?;
        if !self.eat(T::Resource)? {
            self.expect(T::Struct)?;
        }
        self.expect(T::Ident)?;
        self.optional_generic_params()?;
        self.expect(T::LBrace)?;
        loop {
            self.skip_separators()?;
            if self.at(T::RBrace)? || self.at_eof()? {
                break;
            }
            self.field_def()?;
            self.end_field(format_args!("expected a newline or `,` between fields"))?;
        }
        self.expect(T::RBrace)?;
        self.close(mark, StructItem)?;
        Ok(())
    }

    fn enum_item(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.eat(T::Pub)?;
        self.eat(T::Opaque)?;
        self.expect(T::Enum)?;
        self.expect(T::Ident)?;
        self.optional_generic_params()?;
        self.expect(T::LBrace)?;
        loop {
            self.skip_separators()?;
            if self.at(T::RBrace)? || self.at_eof()? {
                break;
            }
            let variant = self.open()?;
            self.expect(T::Ident)?;
            if self.at(T::LParen)? {
                self.variant_fields()?;
            }
            self.close(variant, VariantDef)?;
            self.end_field(format_args!("expected a newline or `,` between variants"))?;
        }
        self.expect(T::RBrace)?;
        self.close(mark, EnumItem)?;
        Ok(())
    }

    fn const_item(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.eat(T::Pub)?;
        self.expect(T::Let)?;
        self.expect(T::Ident)?;
        if self.annotation_colon()? {
            self.type_ref()?;
        }
        self.expect(T::Eq)?;
        self.skip_newlines()?;
        self.parse_rule(Rule::Expression(0))?;
        self.close(mark, ConstItem)?;
        Ok(())
    }

    fn test_item(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.expect(T::Test)?;
        if self.at(T::StringOpen)? {
            self.string_expr()?;
        } else {
            self.error_here("expected", format_args!("expected a test name string"))?;
        }
        if self.at(T::LParen)? {
            self.parse_rule(Rule::Parameters)?;
        }
        if self.at_past_newlines(T::LBrace)? {
            self.skip_newlines()?;
        }
        self.block()?;
        self.close(mark, TestItem)?;
        Ok(())
    }

    /// `effect ai`: a module declaring an effect its primitives carry.
    fn effect_item(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.eat(T::Pub)?;
        self.expect(T::Effect)?;
        self.effect_path()?;
        self.close(mark, EffectItem)?;
        Ok(())
    }

    /// `interface Name<Params> { fn requirement(...) -> T uses ... }` ([ADR-0133]).
    fn interface_item(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.eat(T::Pub)?;
        self.expect(T::Interface)?;
        self.expect(T::Ident)?;
        self.optional_generic_params()?;
        self.expect(T::LBrace)?;
        loop {
            self.skip_newlines()?;
            if self.at(T::RBrace)? || self.at_eof()? {
                break;
            }
            if self.at(T::Fn)? {
                self.requirement_item()?;
            } else {
                self.error_here(
                    "expected-requirement",
                    format_args!(
                        "an interface holds function signatures: `fn name(value: Self) -> Type`"
                    ),
                )?;
                self.sync_to_member()?;
            }
            self.end_member(format_args!("expected a newline after this requirement"))?;
        }
        self.expect(T::RBrace)?;
        self.close(mark, InterfaceItem)?;
        Ok(())
    }

    /// `conform Type<Params> to Interface<Args> { fn ... { body } }`.
    fn conform_item(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        if self.at(T::Pub)? {
            self.error_here(
                "pub-conformance",
                format_args!(
                    "a conformance has no visibility: it holds wherever its type \
                     and interface can be named"
                ),
            )?;
            self.advance()?;
        }
        self.expect(T::Conform)?;
        let target = self.open()?;
        self.expect(T::Ident)?;
        self.path_rest()?;
        self.optional_generic_params()?;
        self.close(target, ConformTarget)?;
        if self.at(T::Ident)? && self.spelled(self.current_text()?, "to")? {
            self.advance()?;
        } else {
            self.error_here(
                "expected",
                format_args!("expected `to` and the interface: `conform Point to Describe`"),
            )?;
        }
        self.type_ref()?;
        self.expect(T::LBrace)?;
        loop {
            self.skip_newlines()?;
            if self.at(T::RBrace)? || self.at_eof()? {
                break;
            }
            if self.at(T::Fn)? || (self.at(T::Pub)? && self.nth(1)? == T::Fn) {
                self.fn_item()?;
            } else {
                self.error_here(
                    "expected-implementation",
                    format_args!(
                        "a `conform` block holds the functions that implement its \
                         interface's requirements"
                    ),
                )?;
                self.sync_to_member()?;
            }
            self.end_member(format_args!("expected a newline after this function"))?;
        }
        self.expect(T::RBrace)?;
        self.close(mark, ConformItem)?;
        Ok(())
    }

    /// `.*` or `.{a, b}` after an import path; removing the list leaves the import of the path.
    fn import_list(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        let start = self.current_span()?.start;
        self.advance()?;
        let glob = self.at(T::Star)?;
        if glob {
            self.advance()?;
        } else {
            self.skip_balanced(false)?;
        }
        let end = self.previous_token_end()?;
        let span = Span::new(start, end);
        let mut diagnostic = if glob {
            self.meter.diagnostic(
                "no-glob-imports",
                span,
                format_args!(
                    "Wizzy has no glob imports: import the module and qualify what \
                     it declares, `import std.fs` and then `fs.read_text(path)`"
                ),
            )?
        } else {
            self.meter.diagnostic(
                "no-glob-imports",
                span,
                format_args!(
                    "Wizzy has no selective imports: import the module and qualify \
                     what it declares, `import std.fs` and then \
                     `fs.read_text(path)`"
                ),
            )?
        };
        self.meter.fixit(
            &mut diagnostic,
            &mut 0,
            format_args!("import the module"),
            [(span, String::new())],
            Applicability::MaybeIncorrect,
        )?;
        self.push_diagnostic(diagnostic)?;
        self.close(mark, ErrorTree)?;
        Ok(())
    }

    fn field_def(&mut self) -> Result<(), CompilerError> {
        let field = self.open()?;
        self.expect(T::Ident)?;
        self.expect_annotation_colon()?;
        self.type_ref()?;
        self.external_name()?;
        self.close(field, FieldDef)?;
        Ok(())
    }

    fn end_field(&mut self, missing: std::fmt::Arguments<'_>) -> Result<(), CompilerError> {
        if !self.at(T::Newline)? && !self.at(T::Comma)? && !self.at(T::RBrace)? {
            self.error_here("expected", missing)?;
            self.sync_to_newline()?;
        }
        Ok(())
    }

    fn variant_fields(&mut self) -> Result<(), CompilerError> {
        self.advance()?;
        let saved = self.set_newlines(false)?;
        loop {
            self.skip_newlines()?;
            if self.at(T::RParen)? || self.at_eof()? {
                break;
            }
            if self.at(T::Ident)? && (self.nth(1)? == T::Colon || self.colons_at(1)?) {
                self.field_def()?;
            } else {
                self.type_ref()?;
            }
            self.skip_newlines()?;
            if !self.eat(T::Comma)? {
                break;
            }
        }
        self.expect(T::RParen)?;
        self.restore_newlines(saved)
    }

    /// A signature with no body: what every conformance supplies.
    fn requirement_item(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.expect(T::Fn)?;
        self.expect(T::Ident)?;
        self.optional_generic_params()?;
        self.parse_rule(Rule::Parameters)?;
        if self.at_past_newlines(T::Arrow)? {
            self.skip_newlines()?;
            self.advance()?;
            self.type_ref()?;
        }
        if self.at_past_newlines(T::Uses)? {
            self.skip_newlines()?;
            self.uses_clause()?;
        }
        if self.at(T::LBrace)? {
            self.error_here(
                "requirement-body",
                format_args!(
                    "a requirement is a signature: each `conform` block supplies its body"
                ),
            )?;
            let body = self.open()?;
            self.block()?;
            self.close(body, ErrorTree)?;
        }
        self.close(mark, RequirementItem)?;
        Ok(())
    }

    /// Recovers to the end of the line without taking the block's `}`, skipping anything bracketed.
    pub(super) fn sync_to_member(&mut self) -> Result<(), CompilerError> {
        if self.at_member_end()? {
            return Ok(());
        }
        let mark = self.open()?;
        while !self.at_member_end()? {
            if matches!(self.nth(0)?, T::LParen | T::LBracket | T::LBrace) {
                self.skip_balanced(false)?;
            } else {
                self.advance()?;
            }
        }
        self.close(mark, ErrorTree)?;
        Ok(())
    }

    pub(super) fn end_member(
        &mut self,
        missing: std::fmt::Arguments<'_>,
    ) -> Result<(), CompilerError> {
        if !self.at_member_end()? {
            self.error_here("expected", missing)?;
            self.sync_to_member()?;
        }
        Ok(())
    }

    /// `as "key"` after a field's type: the name a format writes it under.
    fn external_name(&mut self) -> Result<(), CompilerError> {
        if !self.eat(T::As)? {
            return Ok(());
        }
        if self.at(T::StringOpen)? {
            self.string_expr()?;
        } else {
            self.error_here(
                "expected",
                format_args!("expected the field's external name as a string after `as`"),
            )?;
        }
        Ok(())
    }

    pub(super) fn at_member_end(&self) -> Result<bool, CompilerError> {
        Ok(self.at(T::Newline)? || self.at(T::RBrace)? || self.at_eof()?)
    }
}
