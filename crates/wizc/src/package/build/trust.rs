use std::collections::HashSet;

use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::foreign::native::libraries::host_triple;
use crate::sha256::sha256_hex;

use super::super::activation::member_of;
use super::super::digest::tree_digest;
use super::super::lock::{Lock, Trust, TrustedLibrary};
use super::super::operations::TOOLCHAIN;
use super::super::resolution::{Member, Resolution};
use super::super::store::{self, Files, Project};
use super::super::{LOCK_FILE, PACKAGE_FILE, refuse};
use super::{BuildStep, Determinism, PLUGIN_ENTRY, PluginDecl, inputs, step};

const BUILD_CACHE: &str = ".wzi/cache/build";

/// One trusted step: the lock row, the files to place, and what the run did.
pub(in super::super) struct Trusted {
    pub row: Trust,
    pub outputs: Files,
    pub key: String,
    pub runs: u32,
}

/// Each plugin a step names is a dependency with a `[plugin]` table and no dependencies of its own, and each `[plugin]` in the graph is named by a step.
pub(in super::super) fn check_plugins(
    request: &CompilerRequest,
    resolution: &Resolution,
) -> Result<(), CompilerError> {
    let mut named = HashSet::new();
    let mut outputs: HashSet<&str> = HashSet::new();
    for step in &resolution.root.build {
        request.work(1)?;
        for output in &step.outputs {
            if !outputs.insert(output) {
                return Err(refuse(
                    "duplicate-output",
                    PACKAGE_FILE,
                    None,
                    format_args!("`{output}` is an output of two build steps"),
                ));
            }
        }
        let (at, ..) = plugin_of(resolution, step)?;
        named.insert(at);
    }
    for (at, member) in resolution.members.iter().enumerate() {
        request.work(1)?;
        if member.file.plugin.is_some() && !named.contains(&at) {
            return Err(refuse(
                "unnamed-plugin",
                PACKAGE_FILE,
                None,
                format_args!(
                    "`{}` declares a `[plugin]` that no `[build.<step>]` of the root names: a plugin runs only for a step",
                    member.identity.name
                ),
            ));
        }
    }
    Ok(())
}

fn plugin_of<'graph>(
    resolution: &'graph Resolution,
    step: &BuildStep,
) -> Result<(usize, &'graph Member, &'graph PluginDecl), CompilerError> {
    let dependency = resolution
        .root
        .dependencies
        .iter()
        .find(|held| held.key == step.plugin)
        .expect("a step names a dependency, which the package file checked");
    let not_a_plugin = |why: &str| {
        refuse(
            "not-a-plugin",
            PACKAGE_FILE,
            Some(dependency.pos),
            format_args!("step `{}` names `{}`, which {why}", step.name, step.plugin),
        )
    };
    let at = member_of(resolution, dependency)
        .ok_or_else(|| not_a_plugin("is not in the build list"))?;
    let member = &resolution.members[at];
    let Some(decl) = &member.file.plugin else {
        return Err(not_a_plugin("declares no `[plugin]`"));
    };
    if !member.file.dependencies.is_empty() {
        return Err(not_a_plugin(
            "has dependencies: a plugin is one package that imports only `std`",
        ));
    }
    if !member
        .files
        .iter()
        .any(|(path, _)| *path == format!("src/{PLUGIN_ENTRY}.wzi"))
    {
        return Err(not_a_plugin("has no `src/main.wzi`"));
    }
    Ok((at, member, decl))
}

fn plugin_label(member: &Member) -> String {
    format!("{}@{}", member.identity.name, member.version)
}

fn plugin_root(project: &Project, member: &Member) -> std::path::PathBuf {
    project.root.join(
        member
            .path
            .clone()
            .unwrap_or_else(|| Project::cache_path(&member.tree)),
    )
}

/// The declared output files as the project holds them, or `None` while any is absent.
fn placed_outputs(
    request: &CompilerRequest,
    project: &Project,
    step: &BuildStep,
) -> Result<Option<Files>, CompilerError> {
    let mut files = Files::new();
    let mut bytes = 0;
    for output in &step.outputs {
        let (directory, name) = output.rsplit_once('/').unwrap_or(("", output));
        let opened = if directory.is_empty() {
            project.dir.try_clone()
        } else {
            project.dir.open_dir(directory)
        };
        let Ok(dir) = opened else {
            return Ok(None);
        };
        if !dir.is_file(name) {
            return Ok(None);
        }
        let content = store::read_bounded(&dir, name, files.len(), bytes, output)?;
        bytes += content.len();
        request.work(content.len() as u64 / 64 + 1)?;
        files.push((output.clone(), content));
    }
    files.sort_by(|left, right| left.0.as_bytes().cmp(right.0.as_bytes()));
    Ok(Some(files))
}

/// The native libraries a step declares, hashed from the files it produced and named for this target.
fn libraries_of(step: &BuildStep, files: &Files) -> Vec<TrustedLibrary> {
    let triple = host_triple();
    step.libraries
        .iter()
        .filter_map(|(library, path)| {
            let (_, content) = files.iter().find(|(held, _)| held == path)?;
            Some(TrustedLibrary {
                library: library.clone(),
                triple: triple.clone(),
                sha256: sha256_hex(content),
                path: path.clone(),
            })
        })
        .collect()
}

/// What a library row binds apart from the target it was built for, which a launch on another target refuses by itself.
fn library_keys(libraries: &[TrustedLibrary]) -> Vec<(&str, &str, &str)> {
    libraries
        .iter()
        .map(|row| (row.library.as_str(), row.sha256.as_str(), row.path.as_str()))
        .collect()
}

struct Facts {
    inputs: Files,
    inputs_digest: String,
    tools: Vec<String>,
    key: String,
}

fn facts(
    request: &CompilerRequest,
    project: &Project,
    step: &BuildStep,
    member: &Member,
    decl: &PluginDecl,
) -> Result<Facts, CompilerError> {
    let gathered = inputs::gather(request, project, step)?;
    let inputs_digest = tree_digest(&gathered);
    let tools = inputs::tools(request, &decl.tools)?;
    let environment = inputs::environment(&decl.environment);
    let key = inputs::key(&inputs::Key {
        plugin: &member.tree,
        inputs: &inputs_digest,
        tools: &tools,
        environment: &environment,
        outputs: &step.outputs,
        toolchain: TOOLCHAIN,
    });
    Ok(Facts {
        inputs: gathered,
        inputs_digest,
        tools,
        key,
    })
}

/// Refuses unless every step of the root has a `[[trust]]` row that still binds its plugin, inputs, tools and placed outputs.
pub(in super::super) fn verify_trust(
    request: &CompilerRequest,
    project: &Project,
    resolution: &Resolution,
    lock: Option<&Lock>,
) -> Result<(), CompilerError> {
    for step in &resolution.root.build {
        request.poll()?;
        let (_, member, decl) = plugin_of(resolution, step)?;
        let missing = |what: &str| {
            refuse(
                "missing-trust",
                LOCK_FILE,
                None,
                format_args!(
                    "step `{}` has no trust that covers {what}: review the plugin and run `wzi audit --trust`",
                    step.name
                ),
            )
        };
        let Some(row) = lock.and_then(|lock| lock.trust.iter().find(|row| row.step == step.name))
        else {
            return Err(missing("it"));
        };
        let found = facts(request, project, step, member, decl)?;
        if row.plugin != plugin_label(member) || row.artifact != member.tree {
            return Err(missing("this plugin artifact"));
        }
        if row.inputs != found.inputs_digest {
            return Err(missing("these inputs"));
        }
        if row.tools != found.tools {
            return Err(missing("these tools"));
        }
        let Some(placed) = placed_outputs(request, project, step)? else {
            return Err(missing("the outputs in the tree"));
        };
        if tree_digest(&placed) != row.outputs {
            return Err(missing("the outputs in the tree"));
        }
        if library_keys(&row.libraries) != library_keys(&libraries_of(step, &placed)) {
            return Err(missing("the libraries in the tree"));
        }
    }
    Ok(())
}

/// Runs every step that has no verified cache entry, twice when the plugin is `reproducible`, and returns what each is to be trusted with.
pub(in super::super) fn trust(
    request: &CompilerRequest,
    project: &Project,
    resolution: &Resolution,
) -> Result<Vec<Trusted>, CompilerError> {
    let mut trusted = Vec::with_capacity(resolution.root.build.len());
    for build in &resolution.root.build {
        request.poll()?;
        let (_, member, decl) = plugin_of(resolution, build)?;
        let found = facts(request, project, build, member, decl)?;
        let (outputs, runs) = match cached(request, project, &found.key, build)? {
            Some(outputs) => (outputs, 0),
            None => produce(request, project, resolution, build, &found)?,
        };
        trusted.push(Trusted {
            row: Trust {
                step: build.name.clone(),
                plugin: plugin_label(member),
                artifact: member.tree.clone(),
                inputs: found.inputs_digest,
                tools: found.tools,
                outputs: tree_digest(&outputs),
                libraries: libraries_of(build, &outputs),
            },
            outputs,
            key: found.key,
            runs,
        });
    }
    trusted.sort_by(|left, right| left.row.step.cmp(&right.row.step));
    Ok(trusted)
}

/// Runs the step and caches its verified outputs: a `reproducible` plugin must write the same bytes on a second run.
fn produce(
    request: &CompilerRequest,
    project: &Project,
    resolution: &Resolution,
    build: &BuildStep,
    found: &Facts,
) -> Result<(Files, u32), CompilerError> {
    let (_, member, decl) = plugin_of(resolution, build)?;
    let run = || {
        step::run(
            request,
            project,
            build,
            decl,
            &plugin_root(project, member),
            &found.inputs,
        )
    };
    let (first, runs) = verified(&build.name, decl.determinism, run)?;
    request.poll()?;
    let cache = project
        .dir
        .create_dir_all(BUILD_CACHE)
        .and_then(|()| project.dir.open_dir(BUILD_CACHE))
        .map_err(|error| store::cannot_write(BUILD_CACHE, &error))?;
    store::place_tree(request, &cache, &found.key, BUILD_CACHE, &first)?;
    Ok((first, runs))
}

/// The outputs of one run and the number of runs made: a `reproducible` plugin runs twice and the digests must agree.
fn verified(
    step: &str,
    determinism: Determinism,
    run: impl Fn() -> Result<Files, CompilerError>,
) -> Result<(Files, u32), CompilerError> {
    let first = run()?;
    if determinism == Determinism::ToolDependent {
        return Ok((first, 1));
    }
    if tree_digest(&run()?) != tree_digest(&first) {
        return Err(refuse(
            "nonreproducible-plugin",
            step,
            None,
            format_args!(
                "the plugin of step `{step}` declares `reproducible` and two runs on the same inputs wrote different outputs: fix it, or declare `tool_dependent`"
            ),
        ));
    }
    Ok((first, 2))
}

/// The verified output set for `key`, or `None` after removing an entry that does not hold the step's declared outputs.
fn cached(
    request: &CompilerRequest,
    project: &Project,
    key: &str,
    build: &BuildStep,
) -> Result<Option<Files>, CompilerError> {
    let path = format!("{BUILD_CACHE}/{key}");
    let Ok(dir) = project.dir.open_dir(&path) else {
        return Ok(None);
    };
    let files = step::read_all(request, &dir, &path)?;
    drop(dir);
    if files.iter().map(|(path, _)| path).eq(build.outputs.iter()) {
        return Ok(Some(files));
    }
    project
        .dir
        .remove_dir_all(&path)
        .map_err(|error| store::cannot_write(&path, &error))?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    fn counted(runs: &Cell<u32>) -> Files {
        runs.set(runs.get() + 1);
        vec![("out".to_string(), runs.get().to_string().into_bytes())]
    }

    #[test]
    fn a_reproducible_plugin_whose_runs_differ_is_refused_and_a_tool_dependent_one_runs_once() {
        let runs = Cell::new(0);
        let refusal = verified("gen", Determinism::Reproducible, || Ok(counted(&runs)))
            .expect_err("two different outputs");
        assert_eq!(refusal.code(), "nonreproducible-plugin");
        assert_eq!(runs.get(), 2);

        let runs = Cell::new(0);
        let (_, made) = verified("gen", Determinism::ToolDependent, || Ok(counted(&runs)))
            .expect("one run is enough");
        assert_eq!((made, runs.get()), (1, 1));

        let steady = || Ok(vec![("out".to_string(), b"same".to_vec())]);
        let (_, made) = verified("gen", Determinism::Reproducible, steady).expect("equal outputs");
        assert_eq!(made, 2);
    }
}
