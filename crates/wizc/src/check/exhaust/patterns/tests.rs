use super::*;

use std::collections::HashMap;

use crate::ast;
use crate::check::types::ModuleId;
use crate::check::world::{STD_MODULES, World};
use crate::compiler_control::{CompilerControl, CompilerProfile};
use crate::span::Span;

fn push(module: &mut ast::Module, kind: PatKind) -> PatId {
    let id = PatId(module.pats.len() as u32);
    module.pats.push(ast::Pat {
        kind,
        span: Span::new(0, 0),
    });
    id
}

#[test]
fn nested_patterns_normalize_and_retire_on_an_ordinary_stack() {
    std::thread::spawn(|| {
        let world = World::new();
        let mut ast = ast::Module::default();
        let mut pat_resolutions = HashMap::new();
        let leaf = push(&mut ast, PatKind::LitBool(true));
        let mut pat = leaf;
        for index in 0..20_000 {
            let kind = match index % 3 {
                0 => PatKind::Tuple(vec![pat]),
                1 => PatKind::Or(vec![pat]),
                _ => PatKind::Path {
                    segments: Vec::new(),
                    args: Some(ast::PatArgs {
                        args: vec![ast::PatArg { label: None, pat }],
                        rest: false,
                    }),
                },
            };
            let inner = pat;
            pat = push(&mut ast, kind);
            if index % 3 == 2 {
                pat_resolutions.insert(
                    pat,
                    PatRes::Variant {
                        enumeration: world.option,
                        variant: 0,
                        fields: vec![(0, inner)],
                    },
                );
            }
        }
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut workspace = Workspace::new(&budget).unwrap();
        let normalized = {
            let context = Context {
                world: &world,
                module: ModuleId(STD_MODULES as u32),
                ast: &ast,
                pat_resolutions: &pat_resolutions,
            };
            assert!(!context.marked(&budget, &mut workspace, pat).unwrap());
            context.normalize(&budget, &mut workspace, pat).unwrap()
        };
        let mut cursor = normalized;
        for index in (0..20_000).rev() {
            cursor = match (index % 3, *workspace.pattern(cursor)) {
                (0, Pattern::Ctor(Constructor::Product, fields))
                | (2, Pattern::Ctor(Constructor::Variant(0), fields))
                | (1, Pattern::Or(fields)) => {
                    assert_eq!(fields.len, 1);
                    workspace.pattern_edge(fields, 0)
                }
                _ => panic!("normalization changed a pattern constructor"),
            };
        }
        assert!(matches!(
            workspace.pattern(cursor),
            Pattern::Ctor(Constructor::Bool(true), fields) if fields.len == 0
        ));
        retire::finish(&budget, workspace, Ok(())).unwrap();
        ast.pats[leaf.0 as usize].kind = PatKind::Missing(Vec::new());
        let context = Context {
            world: &world,
            module: ModuleId(STD_MODULES as u32),
            ast: &ast,
            pat_resolutions: &pat_resolutions,
        };
        let mut workspace = Workspace::new(&budget).unwrap();
        assert!(context.marked(&budget, &mut workspace, pat).unwrap());
        retire::finish(&budget, workspace, Ok(())).unwrap();
    })
    .join()
    .expect("pattern construction and lifecycle fit the ordinary stack");
}

#[test]
fn variant_normalization_retains_declared_arity_and_ignores_extra_arguments() {
    let world = World::new();
    let mut ast = ast::Module::default();
    let mut pat_resolutions = HashMap::new();
    let yes = push(&mut ast, PatKind::LitBool(true));
    let ignored = push(
        &mut ast,
        PatKind::LitInt(crate::numeric::Exact::from_i64(7)),
    );
    let mut patterns = Vec::new();
    for fields in [vec![], vec![yes], vec![yes, ignored]] {
        let resolved = fields.iter().take(1).map(|pat| (0, *pat)).collect();
        let pat = push(
            &mut ast,
            PatKind::Path {
                segments: Vec::new(),
                args: Some(ast::PatArgs {
                    args: fields
                        .into_iter()
                        .map(|pat| ast::PatArg { label: None, pat })
                        .collect(),
                    rest: false,
                }),
            },
        );
        pat_resolutions.insert(
            pat,
            PatRes::Variant {
                enumeration: world.option,
                variant: 0,
                fields: resolved,
            },
        );
        patterns.push(pat);
    }
    let budget = CompilerControl::new(CompilerProfile::default());
    let context = Context {
        world: &world,
        module: ModuleId(STD_MODULES as u32),
        ast: &ast,
        pat_resolutions: &pat_resolutions,
    };
    let mut workspace = Workspace::new(&budget).unwrap();
    for (index, pat) in patterns.into_iter().enumerate() {
        let normalized = context.normalize(&budget, &mut workspace, pat).unwrap();
        let Pattern::Ctor(Constructor::Variant(0), fields) = *workspace.pattern(normalized) else {
            panic!("the Some constructor is retained");
        };
        assert_eq!(fields.len, 1);
        let field = workspace.pattern_edge(fields, 0);
        if index == 0 {
            assert!(matches!(workspace.pattern(field), Pattern::Wild));
        } else {
            assert!(matches!(
                workspace.pattern(field),
                Pattern::Ctor(Constructor::Bool(true), fields) if fields.len == 0
            ));
        }
    }
    retire::finish(&budget, workspace, Ok(())).unwrap();
}
