import re
from pathlib import Path

root = Path.cwd()
patterns = root / "crates/wizc/src/check/infer/patterns.rs"
walk_patterns = root / "crates/wizc/src/check/infer/walk/patterns.rs"
original = patterns.read_text(encoding="utf-8")
walk = walk_patterns.read_text(encoding="utf-8")
owned = {"refutable_binder", "mark_pattern", "current_scope_bindings", "bind_name", "bind_path_pattern", "variant_qualification", "bind_variant_pattern", "bind_selected_variant_pattern", "bind_selected_struct_pattern", "struct_pattern_shape", "bind_struct_pattern"}


def translate(text):
    text = text.replace("        walk: &mut walk::Walk<'a>,\n", "")
    text = re.sub(r"^\s*walk,\n", "", text, flags=re.M)
    text = text.replace("walk.pattern(", "self.pattern(")
    text = text.replace("walk.struct_pattern(walk::StructPattern", "self.struct_pattern(StructPattern")
    text = text.replace("self.binder.is_some()", "matches!(self.mode, Mode::Binder { .. })")
    text = text.replace("self.binder.is_none()", "matches!(self.mode, Mode::Match)")
    text = text.replace("self.binder.unwrap_or((false, false))", "self.mode.flags()")
    text = re.sub(r"self\.(\w+)", lambda match: match.group() if match[1] in owned | {"pattern", "struct_pattern", "mode"} else "self.checker." + match[1], text)
    return text


nominal = original[original.index("    pub(super) fn bind_path_pattern"):].rsplit("\n}", 1)[0]
nominal = translate(nominal)
nominal = nominal.replace("pub(super) fn struct_pattern_shape", "fn struct_pattern_shape")
refutable = original[original.index("    pub(super) fn refutable_binder"):original.index("    pub(super) fn bind_binder_pattern")]
refutable = translate(refutable).replace("pub(super) fn", "fn")
marked = original[original.index("    /// Binds every name"):original.index("    pub(super) fn bind_path_pattern")]
marked = translate(marked).replace("pub(super) fn", "fn")
binder = original[original.index("        let direct_name ="):original.index("    /// Binds every name")]
binder = binder[:binder.index("        let previous =")]
binder = translate(binder)
binder += "        self.bind(pat, ty, None);\n    }\n"

pattern_body = walk[walk.index("            checker.pat_tys.push"):walk.index("    pub(in super::super) fn struct_pattern")]
pattern_body = pattern_body.rsplit("        });\n    }", 1)[0]
pattern_body = pattern_body.replace("checker.", "self.checker.")
for name in owned:
    pattern_body = pattern_body.replace("self.checker." + name, "self." + name)
pattern_body = pattern_body.replace("walk.pattern(", "self.pattern(")
pattern_body = re.sub(r"^\s*walk,\n", "", pattern_body, flags=re.M)
start = pattern_body.index("                ast::PatKind::Or(alts) => {")
end = pattern_body.index("                ast::PatKind::Path", start)
pattern_body = pattern_body[:start] + '''                ast::PatKind::Or(alts) => {
                    self.refutable_binder(span);
                    let mut alternatives = alts.into_iter();
                    if let Some(first) = alternatives.next() {
                        self.pending.push(Step::Alternatives {
                            before: self.current_scope_bindings(),
                            alternatives,
                            expected: expected.clone(),
                        });
                        self.pattern(first, expected, shared);
                    }
                }
''' + pattern_body[end:]

fields = walk[walk.index("            while let Some(arg)"):].rsplit("        });\n    }\n}", 1)[0]
fields = fields.replace("checker.", "self.checker.")
fields = fields.replace("walk.struct_fields(input, next, mapping, covered);", "self.pending.push(Step::Fields { input, next, mapping, covered });")
fields = fields.replace("walk.pattern(", "self.pattern(")

header = '''use super::*;

mod nominal;
#[cfg(test)]
mod tests;

type Shared = Option<std::rc::Rc<Vec<(String, u32)>>>;

struct PatternInput {
    pat: PatId,
    shared: Shared,
}

#[derive(Clone, Copy)]
enum Mode {
    Match,
    Binder { mutable: bool, is_param: bool },
}

impl Mode {
    fn flags(self) -> (bool, bool) {
        match self {
            Self::Match => (false, false),
            Self::Binder { mutable, is_param } => (mutable, is_param),
        }
    }
}

struct StructPattern {
    pat: PatId,
    id: StructId,
    name: String,
    fields: Vec<(String, Ty)>,
    args: ast::PatArgs,
    shared: Shared,
    span: Span,
}

enum Step {
    Pattern { pat: PatId, expected: Ty, shared: Shared },
    Alternatives { before: Vec<(String, u32)>, alternatives: std::vec::IntoIter<PatId>, expected: Ty },
    Fields { input: StructPattern, next: usize, mapping: Vec<(u32, PatId)>, covered: HashSet<usize> },
}

struct Patterns<'c, 'a> {
    checker: &'c mut Checker<'a>,
    mode: Mode,
    pending: Vec<Step>,
}

impl<'c, 'a> Patterns<'c, 'a> {
    fn new(checker: &'c mut Checker<'a>, mode: Mode) -> Self {
        Self { checker, mode, pending: Vec::new() }
    }

    fn bind(&mut self, pat: PatId, expected: &Ty, shared: Option<&[(String, u32)]>) {
        let shared = shared.map(|bindings| std::rc::Rc::new(bindings.to_vec()));
        self.pattern(pat, expected.clone(), shared);
        while self.step() {}
    }

    fn step(&mut self) -> bool {
        let Some(step) = self.pending.pop() else { return false };
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("check.infer");
        match step {
            Step::Pattern { pat, expected, shared } => self.check(pat, expected, shared),
            Step::Alternatives { before, alternatives, expected } => {
                let after = self.current_scope_bindings();
                let shared = Some(std::rc::Rc::new(after.into_iter().filter(|binding| !before.contains(binding)).collect()));
                for pat in alternatives.rev() {
                    self.pattern(pat, expected.clone(), shared.clone());
                }
            }
            Step::Fields { input, next, mapping, covered } => self.struct_fields(input, next, mapping, covered),
        }
        true
    }

    fn pattern(&mut self, pat: PatId, expected: Ty, shared: Shared) {
        self.pending.push(Step::Pattern { pat, expected, shared });
    }

    fn bind_binder(&mut self, pat: PatId, ty: &Ty, root: Option<u32>) {
'''

facade = '''
impl Checker<'_> {
    pub(super) fn bind_pattern(&mut self, pat: PatId, expected: &Ty, shared: Option<&[(String, u32)]>) {
        Patterns::new(self, Mode::Match).bind(pat, expected, shared);
    }

    pub(super) fn bind_binder_pattern(&mut self, pat: PatId, ty: &Ty, mutable: bool, is_param: bool, root: Option<u32>) {
        Patterns::new(self, Mode::Binder { mutable, is_param }).bind_binder(pat, ty, root);
    }

    #[cfg(test)]
    pub(super) fn mark_pattern(&mut self, pat: PatId, shared: Option<&[(String, u32)]>) {
        Patterns::new(self, Mode::Match).mark_pattern(pat, shared);
    }

    #[cfg(test)]
    pub(super) fn current_scope_bindings(&mut self) -> Vec<(String, u32)> {
        Patterns::new(self, Mode::Match).current_scope_bindings()
    }
}
'''

result = header + binder + refutable + marked
result += "    fn check(&mut self, pat: PatId, expected: Ty, shared: Shared) {\n" + pattern_body + "\n    }\n"
result += "    fn struct_pattern(&mut self, input: StructPattern) {\n        self.pending.push(Step::Fields { input, next: 0, mapping: Vec::new(), covered: HashSet::new() });\n    }\n"
result += "    fn struct_fields(&mut self, input: StructPattern, mut next: usize, mut mapping: Vec<(u32, PatId)>, mut covered: HashSet<usize>) {\n" + fields + "\n    }\n}\n" + facade
patterns.write_text(result, encoding="utf-8", newline="\n")
(patterns.parent / "patterns").mkdir(exist_ok=True)
(patterns.parent / "patterns/nominal.rs").write_text("use super::*;\n\nimpl Patterns<'_, '_> {\n" + nominal + "\n}\n", encoding="utf-8", newline="\n")
(patterns.parent / "patterns/tests.rs").write_text("", encoding="utf-8")
walk_patterns.unlink()
path = root / "crates/wizc/src/check/infer/walk.rs"
text = path.read_text(encoding="utf-8").replace("mod patterns;\n", "").replace("pub(super) use patterns::StructPattern;\n", "")
text = text.replace("    pub(super) fn run_empty", "    #[cfg(test)]\n    pub(super) fn run_empty")
path.write_text(text, encoding="utf-8", newline="\n")
path = root / "crates/wizc/src/check/infer.rs"
text = path.read_text(encoding="utf-8").replace("        binder: Option<(bool, bool)> => Cloned,\n", "").replace("            binder: None,\n", "")
path.write_text(text, encoding="utf-8", newline="\n")
path = root / "crates/wizc/src/check/infer_tests.rs"
text = path.read_text(encoding="utf-8").replace("            checker.binder = Some((true, true));\n", "")
path.write_text(text, encoding="utf-8", newline="\n")
