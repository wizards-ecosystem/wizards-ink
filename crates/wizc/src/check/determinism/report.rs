use std::cmp::Ordering;
use std::fmt;

use crate::ast::ExprId;
use crate::check::transaction::retire;
use crate::check::transaction::retire::Transferred;
use crate::check::types::{FnId, ModuleId};
use crate::check::world::World;
use crate::compiler_control::CompilerError;
use crate::compiler_control::diagnostics as controlled_diagnostics;
use crate::diagnostics::{Applicability, Diagnostic, Severity};

use super::storage::{ChannelId, ChannelRole, PathId, UnknownKind, ValueListId};
use super::{Checker, ScopeFacts, Site, TaskOwner};

struct SiteName<'world> {
    world: &'world World,
    site: Site,
}

impl fmt::Display for SiteName<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}@{}",
            self.world.module(ModuleId(self.site.module)).name,
            self.site.start,
        )
    }
}

fn repeat_name(owner: TaskOwner) -> &'static str {
    match owner {
        TaskOwner::SpawnRecursive { .. } => "call",
        _ => "turn",
    }
}

struct TaskOwnerName<'world> {
    world: &'world World,
    owner: TaskOwner,
}

impl fmt::Display for TaskOwnerName<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.owner {
            TaskOwner::Scope(_) => formatter.write_str("the scope body"),
            TaskOwner::Spawn { site, .. } => write!(
                formatter,
                "spawn `{}`",
                SiteName {
                    world: self.world,
                    site,
                },
            ),
            TaskOwner::SpawnMany { site, .. } => write!(
                formatter,
                "every loop turn's spawn `{}`",
                SiteName {
                    world: self.world,
                    site,
                },
            ),
            TaskOwner::SpawnRecursive { site, .. } => write!(
                formatter,
                "every recursive call's spawn `{}`",
                SiteName {
                    world: self.world,
                    site,
                },
            ),
        }
    }
}

pub(super) struct ChannelName<'world> {
    world: &'world World,
    channel: ChannelId,
}

impl fmt::Display for ChannelName<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.channel {
            ChannelId::Created { site, .. } => write!(
                formatter,
                "channel `{}`",
                SiteName {
                    world: self.world,
                    site,
                },
            ),
            ChannelId::External { site, .. } => write!(
                formatter,
                "channel parameter `{}`",
                SiteName {
                    world: self.world,
                    site,
                },
            ),
        }
    }
}

impl<'budget> Checker<'budget, '_> {
    pub(super) fn report(&mut self, mut facts: ScopeFacts) -> Result<(), CompilerError> {
        self.workspace.canonicalize_facts(self.budget, &mut facts)?;
        self.report_drivers(facts)?;
        self.report_channels(facts)?;
        self.report_retirements(facts)?;
        self.report_unknowns(facts)?;
        self.budget.poll()
    }

    pub(super) fn channel_name(&self, channel: ChannelId) -> ChannelName<'budget> {
        ChannelName {
            world: self.world,
            channel,
        }
    }

    pub(super) fn add_label(
        &self,
        diagnostic: Transferred<Diagnostic>,
        module: ModuleId,
        site: Site,
        message: fmt::Arguments<'_>,
    ) -> Result<Transferred<Diagnostic>, CompilerError> {
        if site.module != module.0 {
            self.budget.work(1)?;
            self.budget.poll()?;
            return Ok(diagnostic);
        }
        let mut capacity = 0;
        diagnostic.try_continue(self.budget, |diagnostic| {
            controlled_diagnostics::push_label(
                self.budget,
                diagnostic,
                &mut capacity,
                site.span(),
                message,
            )
        })
    }

    pub(super) fn check_channel_aliasing(
        &mut self,
        module: ModuleId,
        call: ExprId,
        callee: FnId,
        actuals: ValueListId,
    ) -> Result<(), CompilerError> {
        if !self.actuals_alias(actuals)? {
            return Ok(());
        }
        let span = self.ast(module).expr(call).span;
        let name = &self.world.fn_info(callee).name;
        let diagnostic = retire::diagnostic(
            self.budget,
            Severity::Error,
            "deterministic-channel-aliased",
            span,
            format_args!(
                "this call gives `{name}` one channel identity through two of its parameter paths, and its deterministic scope needs them distinct"
            ),
        )?;
        let edits = controlled_diagnostics::new_edits(self.budget)?;
        let mut capacity = 0;
        let diagnostic = diagnostic.try_continue(self.budget, |diagnostic| {
            controlled_diagnostics::push_fixit(
                self.budget,
                diagnostic,
                &mut capacity,
                format_args!(
                    "pass distinct channels, or restructure so one parameter carries the channel"
                ),
                edits,
                Applicability::MaybeIncorrect,
            )
        })?;
        self.push_diagnostic(module, diagnostic)
    }

    fn report_drivers(&mut self, facts: ScopeFacts) -> Result<(), CompilerError> {
        let mut plural = None;
        for index in 0..facts.drivers.len {
            self.budget.work(1)?;
            let fact = self.workspace.driver_fact(facts, index);
            if matches!(
                fact.owner,
                TaskOwner::SpawnMany { .. } | TaskOwner::SpawnRecursive { .. }
            ) {
                plural = Some(fact);
                break;
            }
        }
        if let Some(fact) = plural {
            let owner = self.owner_name(fact.owner);
            self.read_site_names();
            let repeat = repeat_name(fact.owner);
            return self.push_scope_error(
                facts,
                "nondeterministic-driver",
                format_args!("runtime-driver operations belong to {owner}, one task per {repeat}"),
                &[(
                    fact.operation,
                    format_args!("each {repeat}'s task crosses the runtime driver here"),
                )],
            );
        }
        if facts.drivers.len <= 1 {
            return Ok(());
        }
        let first = self.workspace.driver_fact(facts, 0);
        let second = self.workspace.driver_fact(facts, 1);
        let first_owner = self.owner_name(first.owner);
        let second_owner = self.owner_name(second.owner);
        self.read_site_names();
        self.push_scope_error(
            facts,
            "nondeterministic-driver",
            format_args!(
                "runtime-driver operations belong to both {first_owner} and {second_owner}"
            ),
            &[
                (
                    first.operation,
                    format_args!("the first task owner crosses the runtime driver here"),
                ),
                (
                    second.operation,
                    format_args!("the second task owner crosses the runtime driver here"),
                ),
            ],
        )
    }

    fn report_channels(&mut self, facts: ScopeFacts) -> Result<(), CompilerError> {
        let mut index = 0;
        while index < facts.channels.len {
            self.budget.work(1)?;
            let first = self.workspace.channel_fact(facts, index);
            let mut end = index
                .checked_add(1)
                .ok_or_else(|| self.budget.overflow_error())?;
            while end < facts.channels.len {
                self.budget.work(1)?;
                let next = self.workspace.channel_fact(facts, end);
                if self
                    .workspace
                    .channel_cmp(self.budget, first.channel, next.channel)?
                    != Ordering::Equal
                    || first.role != next.role
                {
                    break;
                }
                end += 1;
            }
            self.report_channel_role(facts, first.channel, first.role, index, end)?;
            index = end;
        }
        Ok(())
    }

    fn report_unknowns(&mut self, facts: ScopeFacts) -> Result<(), CompilerError> {
        for (kind, code, message, label) in [
            (
                UnknownKind::Channel,
                "deterministic-channel-unknown",
                "the checker cannot prove which channel identity this operation uses",
                "the channel identity becomes unknown here",
            ),
            (
                UnknownKind::Call,
                "deterministic-owner-unknown",
                "a call through a structural function value hides its task ownership",
                "the unknown call is here",
            ),
            (
                UnknownKind::Cleanup,
                "deterministic-cleanup-unknown",
                "the checker cannot resolve this generic value's implicit cleanup",
                "the unresolved cleanup leaves this scope here",
            ),
        ] {
            self.budget.work(1)?;
            if let Some(site) = self.first_unknown(facts, kind)? {
                self.push_scope_error(
                    facts,
                    code,
                    format_args!("{message}"),
                    &[(site, format_args!("{label}"))],
                )?;
            }
        }
        Ok(())
    }

    fn actuals_alias(&self, actuals: ValueListId) -> Result<bool, CompilerError> {
        let count = actuals.len();
        for left_index in 0..count {
            self.budget.work(1)?;
            let left = self
                .workspace
                .value_list_get(self.budget, actuals, left_index)?
                .flatten();
            for (left_path, left_id) in self.workspace.value_known_entries(left) {
                for right_index in left_index..count {
                    self.budget.work(1)?;
                    let right = self
                        .workspace
                        .value_list_get(self.budget, actuals, right_index)?
                        .flatten();
                    for (right_path, right_id) in self.workspace.value_known_entries(right) {
                        self.budget.work(1)?;
                        if self.workspace.channel_cmp(self.budget, left_id, right_id)?
                            != Ordering::Equal
                        {
                            continue;
                        }
                        if left_index != right_index || !self.paths_nest(left_path, right_path)? {
                            return Ok(true);
                        }
                    }
                }
            }
        }
        Ok(false)
    }

    fn owner_name(&self, owner: TaskOwner) -> TaskOwnerName<'budget> {
        TaskOwnerName {
            world: self.world,
            owner,
        }
    }

    fn push_scope_error(
        &mut self,
        facts: ScopeFacts,
        code: &'static str,
        message: fmt::Arguments<'_>,
        labels: &[(Site, fmt::Arguments<'_>)],
    ) -> Result<(), CompilerError> {
        let mut diagnostic = retire::diagnostic(
            self.budget,
            Severity::Error,
            code,
            facts.scope.span(),
            message,
        )?;
        for &(site, label) in labels {
            diagnostic = self.add_label(diagnostic, facts.module, site, label)?;
        }
        self.push_diagnostic(facts.module, diagnostic)
    }

    fn report_channel_role(
        &mut self,
        facts: ScopeFacts,
        channel: ChannelId,
        role: ChannelRole,
        start: usize,
        end: usize,
    ) -> Result<(), CompilerError> {
        let role = match role {
            ChannelRole::Send => "send or close",
            ChannelRole::Receive => "receive",
        };
        let channel_name = self.channel_name(channel);
        let mut plural = None;
        for index in start..end {
            self.budget.work(1)?;
            let fact = self.workspace.channel_fact(facts, index);
            if !self
                .workspace
                .fresh_per_task(self.budget, channel, fact.owner)?
            {
                plural = Some(fact);
                break;
            }
        }
        if let Some(fact) = plural {
            let owner = self.owner_name(fact.owner);
            self.read_site_names();
            let repeat = repeat_name(fact.owner);
            return self.push_scope_error(
                facts,
                "nondeterministic-channel",
                format_args!(
                    "{channel_name} has {role} operations from {owner}, one task per {repeat}"
                ),
                &[(
                    fact.operation,
                    format_args!("each {repeat}'s task performs the {role} here"),
                )],
            );
        }
        if end
            .checked_sub(start)
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?
            < 2
        {
            return Ok(());
        }
        let first = self.workspace.channel_fact(facts, start);
        let second = self.workspace.channel_fact(facts, start + 1);
        let first_owner = self.owner_name(first.owner);
        let second_owner = self.owner_name(second.owner);
        self.read_site_names();
        self.push_scope_error(
            facts,
            "nondeterministic-channel",
            format_args!(
                "{channel_name} has two {role} task owners: {first_owner} and {second_owner}"
            ),
            &[
                (
                    first.operation,
                    format_args!("the first {role} owner operates here"),
                ),
                (
                    second.operation,
                    format_args!("the second {role} owner operates here"),
                ),
            ],
        )
    }

    fn first_unknown(
        &self,
        facts: ScopeFacts,
        kind: UnknownKind,
    ) -> Result<Option<Site>, CompilerError> {
        for index in 0..facts.unknown.len {
            self.budget.work(1)?;
            let fact = self.workspace.unknown_fact(facts, index);
            if fact.kind == kind {
                return Ok(Some(fact.site));
            }
        }
        Ok(None)
    }

    fn paths_nest(&self, left: PathId, right: PathId) -> Result<bool, CompilerError> {
        Ok(self.workspace.path_starts_with(self.budget, left, right)?
            || self.workspace.path_starts_with(self.budget, right, left)?)
    }
}
