use super::*;

impl Parser<'_, '_, '_> {
    /// `interface Name<Params> { fn requirement(...) -> T uses ... }`
    /// ([ADR-0133](../../../../../docs/decisions/0133-an-interface-is-conformed-to-explicitly.md)).
    pub(super) fn interface_item(&mut self) -> Result<(), CompilerError> {
        let m = self.open()?;
        self.eat(T::Pub)?;
        self.unchecked("interface")?;
        self.expect(T::Interface)?;
        self.expect(T::Ident)?;
        if self.at(T::Lt)? {
            self.generic_params()?;
        }
        self.expect(T::LBrace)?;
        loop {
            self.skip_newlines()?;
            if self.at(T::RBrace)? || self.at_eof()? {
                break;
            }
            if self.at(T::Fn)? {
                self.requirement_item()?;
            } else {
                self.err_here(
                    "expected-requirement",
                    format_args!(
                        "{}",
                        "an interface holds function signatures: `fn name(value: Self) -> Type`"
                    ),
                )?;
                self.sync_to_member()?;
            }
            if !self.at(T::Newline)? && !self.at(T::RBrace)? && !self.at_eof()? {
                self.err_here(
                    "expected",
                    format_args!("{}", "expected a newline after this requirement"),
                )?;
                self.sync_to_member()?;
            }
        }
        self.expect(T::RBrace)?;
        self.close(m, InterfaceItem)?;
        Ok(())
    }

    /// A signature with no body: what every conformance supplies.
    fn requirement_item(&mut self) -> Result<(), CompilerError> {
        let m = self.open()?;
        self.expect(T::Fn)?;
        self.expect(T::Ident)?;
        if self.at(T::Lt)? {
            self.generic_params()?;
        }
        self.param_list()?;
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
            self.err_here(
                "requirement-body",
                format_args!(
                    "{}",
                    "a requirement is a signature: each `conform` block supplies its body"
                ),
            )?;
            let body = self.open()?;
            self.block()?;
            self.close(body, ErrorTree)?;
        }
        self.close(m, RequirementItem)?;
        Ok(())
    }

    /// `conform Type<Params> to Interface<Args> { fn ... { body } }`: ordinary
    /// functions that together supply an interface's requirements.
    pub(super) fn conform_item(&mut self) -> Result<(), CompilerError> {
        let m = self.open()?;
        if self.at(T::Pub)? {
            self.err_here(
                "pub-conformance",
                format_args!(
                    "{}",
                    "a conformance has no visibility: it holds wherever its type and interface can be named"
                ),
            )?;
            self.advance()?;
        }
        self.unchecked("conform")?;
        self.expect(T::Conform)?;
        let target = self.open()?;
        self.expect(T::Ident)?;
        while self.at(T::Dot)? {
            self.advance()?;
            self.expect(T::Ident)?;
        }
        if self.at(T::Lt)? {
            self.generic_params()?;
        }
        self.close(target, ConformTarget)?;
        if self.at(T::Ident)? && self.text_is(self.cur_text()?, "to")? {
            self.advance()?;
        } else {
            self.err_here(
                "expected",
                format_args!(
                    "{}",
                    "expected `to` and the interface: `conform Point to Describe`"
                ),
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
                self.err_here(
                    "expected-implementation",
                    format_args!(
                        "{}",
                        "a `conform` block holds the functions that implement its interface's requirements"
                    ),
                )?;
                self.sync_to_member()?;
            }
            if !self.at(T::Newline)? && !self.at(T::RBrace)? && !self.at_eof()? {
                self.err_here(
                    "expected",
                    format_args!("{}", "expected a newline after this function"),
                )?;
                self.sync_to_member()?;
            }
        }
        self.expect(T::RBrace)?;
        self.close(m, ConformItem)?;
        Ok(())
    }

    /// Until the checker gives these declarations a meaning, a program that
    /// writes one must not compile with none.
    fn unchecked(&mut self, word: &str) -> Result<(), CompilerError> {
        self.err_here(
            "unchecked-interface",
            format_args!(
                "`{word}` declarations are not checked yet: G-046 delivers their checker under ADR-0133, and until it does a program that declares one does not compile"
            ),
        )
    }

    /// Recovers inside a member block: to the end of the line, without taking
    /// the `}` that closes the block, and past anything bracketed on the way.
    fn sync_to_member(&mut self) -> Result<(), CompilerError> {
        if self.at(T::Newline)? || self.at(T::RBrace)? || self.at_eof()? {
            return Ok(());
        }
        let m = self.open()?;
        while !self.at(T::Newline)? && !self.at(T::RBrace)? && !self.at_eof()? {
            if matches!(self.nth(0)?, T::LParen | T::LBracket | T::LBrace) {
                self.skip_balanced(false)?;
            } else {
                self.advance()?;
            }
        }
        self.close(m, ErrorTree)?;
        Ok(())
    }
}
