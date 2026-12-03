// SPDX-License-Identifier: CC0-1.0

//! The EXECUTION of one run: how a workflow this emulator holds the definition of is
//! carried out, in this process, and what that performance establishes about the run.
//!
//! # What a run is
//!
//! `StartRun` names a workflow, an output location and the parameters the workflow's inputs
//! take. Carrying that out is performing the workflow's definition: its inputs are bound
//! from the run's parameters, its declarations and the tasks it calls are performed in the
//! order the document states them ([`super::workflow_tasks`]), and its `output` section is
//! carried out over what those tasks produced. The run's terminal status is read off THAT:
//! a run whose work was carried out in full is the modelled `COMPLETED` and leaves its
//! outputs at its output location; a run whose work this emulator cannot carry out is the
//! modelled failure status, with a reason that says what was not done.
//!
//! The grammar is not read here: a WDL document is parsed by `wdl-ast`, the maintained
//! tokenizer, parser and typed syntax tree of the language. What is PERFORMED over that tree
//! is the fixed, fail-closed catalog in [`super::workflow_expressions`] and
//! [`super::workflow_tasks`] — so a definition using a form outside it is a run that says
//! so, never a run reported complete for work nothing did.
//!
//! # Bounds
//!
//! The definition and the parameters are caller-supplied, so the whole performance is
//! bounded in host state the definition cannot reach: a step budget and a wall-clock
//! deadline for the run ([`MAX_RUN_STEPS`], [`MAX_RUN_TIME`]), a cap on how many tasks one
//! run performs ([`MAX_RUN_TASKS`]), a cap on how much output it may write
//! ([`MAX_RUN_OUTPUT_BYTES`]), and, inside each task, the session's own bounds.

use std::collections::BTreeMap;
use std::time::Duration;

use ::wdl_ast::v1::{Expr, WorkflowDefinition, WorkflowItem};
use ::wdl_ast::{Ast, AstToken, Document, SupportedVersion};

use super::workflow_definition::WorkflowDefinitionArchive;
use super::workflow_expressions::{Budget, Evaluator, Performed, Scope, Unperformed};
use super::workflow_tasks::{perform_task, RunTask, TASK_STATUS_FAILED};
use super::workflow_values::{document_to_json, WdlValue};

/// The `WorkflowEngine` values this emulator carries a run out for.
///
/// Source: `smithy_query(query="shape",shape="WorkflowEngine")` -> WDL | NEXTFLOW | CWL |
/// WDL_LENIENT. The two WDL dialects are the ones a definition is performed for, because the
/// language this emulator reads with a maintained grammar is WDL; a run of a workflow
/// declaring either of the others ends in the modelled failure status saying that engine is
/// not emulated, rather than in a `COMPLETED` nothing produced.
pub const PERFORMED_ENGINES: &[&str] = &["WDL", "WDL_LENIENT"];

/// The language version a definition that states none is read as.
///
/// `Document::parse` takes this as its fallback, used "if a `SupportedVersion` cannot be
/// determined from the document". A WDL document states its own `version`, and that is what
/// is used whenever it has one.
pub const FALLBACK_LANGUAGE_VERSION: SupportedVersion =
    SupportedVersion::V1(::wdl_ast::version::V1::Two);

/// How many values one run's performance may produce. The EMULATOR's bound.
pub const MAX_RUN_STEPS: u64 = 50_000;

/// How long one run's performance may take. The EMULATOR's bound, checked at every step
/// against the clock; nothing sleeps for it.
pub const MAX_RUN_TIME: Duration = Duration::from_secs(3);

/// How many bytes of VALUES one run's performance may produce in total. The EMULATOR's
/// bound: a step budget alone does not bound memory, since a few declarations can double a
/// string per step, so what this process may be asked to hold for one run is stated here.
pub const MAX_RUN_VALUE_BYTES: usize = 4 * 1024 * 1024;

/// How many tasks one run performs. The EMULATOR's bound on a definition that calls many.
pub const MAX_RUN_TASKS: usize = 32;

/// How many bytes of outputs one run may leave behind. The EMULATOR's bound: the values are
/// computed from caller-supplied text, so what one run can store is stated here.
pub const MAX_RUN_OUTPUT_BYTES: usize = 256 * 1024;

/// The first numeric id a run's tasks are minted from.
///
/// The modelled `TaskId` is `^[0-9]+$` with length 1..18, so any decimal below 10^18 is
/// admissible; starting here keeps every task id the same seven-digit width as the other
/// ids this emulator mints. Task ids are scoped to their run — `GetRunTask` names both — so
/// two runs mint the same ids and neither can reach the other's task.
pub const FIRST_TASK_ID: u64 = 1_000_000;

/// The object a completed run's outputs are stored as, under the run's output location.
///
/// The API models no shape for a run's outputs — `runOutputUri` carries only the location —
/// so this name is this service's own, stated once here.
pub const RUN_OUTPUTS_OBJECT_NAME: &str = "outputs.json";

/// `RunStatus$failureReason` for a run whose workflow this emulator holds no definition
/// content for. Inside the modelled `RunFailureReason` length (1..64).
pub const RUN_NO_DEFINITION_FAILURE_REASON: &str =
    "This emulator holds no definition for the workflow.";

/// `RunStatus$failureReason` for a run whose definition could not be read as a document of
/// its language.
pub const RUN_DEFINITION_UNREADABLE_FAILURE_REASON: &str =
    "The workflow definition could not be read.";

/// `RunStatus$failureReason` for a run of a workflow whose engine is not emulated.
pub const RUN_ENGINE_NOT_EMULATED_FAILURE_REASON: &str =
    "No engine for this workflow is emulated.";

/// `RunStatus$failureReason` for a run whose workflow needs work this emulator does not
/// carry out. What that work was is in the run's `statusMessage`, which carries no length
/// bound.
pub const RUN_NOT_CARRIED_OUT_FAILURE_REASON: &str =
    "The workflow needs work this emulator cannot do.";

/// `RunStatus$failureReason` for a run one of whose tasks did not succeed.
pub const RUN_TASK_FAILED_FAILURE_REASON: &str = "A task of the workflow did not succeed.";

/// What performing a run established: the terminal status it reaches, the tasks it really
/// performed, and the outputs a completed one leaves at its output location.
#[derive(Debug, Clone)]
pub struct RunExecution {
    /// The terminal `RunStatus` the performance established — the modelled `COMPLETED`, or
    /// the modelled `FAILED` — which the clock reveals as the run's last step.
    pub terminal_status: String,
    /// Why the run failed, inside the modelled `RunFailureReason` length; `None` for a run
    /// that completed.
    pub failure_reason: Option<String>,
    /// What is reported about the terminal status: the sentence naming what was or was not
    /// carried out.
    pub status_message: Option<String>,
    /// The tasks the run performed, keyed by their numeric id so one listing pages over them
    /// in the order they ran.
    pub tasks: BTreeMap<u64, RunTask>,
    /// The output objects a completed run wrote: each one the name it is stored under,
    /// beneath the run's own output location, and the bytes it carries.
    pub outputs: Vec<(String, Vec<u8>)>,
    /// Whether the write of those objects into the object store that owns the run's output
    /// location has been made. Set by [`super::deliver_run_outputs`].
    pub outputs_delivered: bool,
}

impl RunExecution {
    /// The outcome of a run that was never carried out: the modelled failure status with
    /// `reason` and `message` saying why, and no task and no output.
    pub fn failed(reason: &str, message: String) -> Self {
        Self {
            terminal_status: super::RUN_STATUS_FAILED.to_string(),
            failure_reason: Some(reason.to_string()),
            status_message: Some(single_line(&message)),
            tasks: BTreeMap::new(),
            outputs: Vec::new(),
            outputs_delivered: false,
        }
    }

    /// Whether this run completed, which is what makes its outputs owed.
    pub fn completed(&self) -> bool {
        self.terminal_status == super::RUN_STATUS_COMPLETED
    }
}

impl Default for RunExecution {
    /// A run nothing was carried out for, which is what a record built without an execution
    /// carries: the modelled failure status, never `COMPLETED`.
    fn default() -> Self {
        Self::failed(
            RUN_NO_DEFINITION_FAILURE_REASON,
            "This emulator carried nothing out for the run.".to_string(),
        )
    }
}

/// The text of a message with every run of whitespace collapsed to one space.
///
/// Every message member of this API targets a shape whose pattern admits letters, marks,
/// separators, symbols, numbers and punctuation and NO control characters, so a sentence
/// built around a line of a document has to be one line.
pub fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Carry out the run of a workflow: the definition `archive` holds, entered at `main`, with
/// `parameters` supplying its inputs.
///
/// `engine` is the `WorkflowEngine` the workflow declared, `None` for a workflow that
/// declared none — for which the definition's own entry point decides, since an archive
/// whose entry point is a WDL document is a WDL workflow.
pub fn execute_run(
    engine: Option<&str>,
    archive: &WorkflowDefinitionArchive,
    main: Option<&str>,
    parameters: Option<&::aws_smithy_types::Document>,
) -> RunExecution {
    if let Some(declared) = engine {
        if !PERFORMED_ENGINES.contains(&declared) {
            return RunExecution::failed(
                RUN_ENGINE_NOT_EMULATED_FAILURE_REASON,
                format!(
                    "The workflow declares the {declared} engine, which this emulator does \
                     not run, so the run was not carried out."
                ),
            );
        }
    }
    if archive.is_empty() {
        return RunExecution::failed(
            RUN_NO_DEFINITION_FAILURE_REASON,
            "The workflow was created without definition content, so this emulator holds no \
             document for the run to carry out."
                .to_string(),
        );
    }
    let Some((path, text)) = archive.main_document(main) else {
        return RunExecution::failed(
            RUN_DEFINITION_UNREADABLE_FAILURE_REASON,
            "The workflow definition carries no main document this emulator could enter it at."
                .to_string(),
        );
    };
    let (document, diagnostics) = Document::parse(text, Some(FALLBACK_LANGUAGE_VERSION));
    if !diagnostics.is_empty() {
        return RunExecution::failed(
            RUN_DEFINITION_UNREADABLE_FAILURE_REASON,
            format!(
                "The definition document {path} is not a well-formed document of its \
                 language, so the run was not carried out."
            ),
        );
    }
    let Ast::V1(ast) = document.ast() else {
        return RunExecution::failed(
            RUN_DEFINITION_UNREADABLE_FAILURE_REASON,
            format!(
                "The definition document {path} states a language version this emulator does \
                 not read."
            ),
        );
    };
    if ast.imports().next().is_some() {
        return RunExecution::failed(
            RUN_NOT_CARRIED_OUT_FAILURE_REASON,
            format!(
                "The definition document {path} imports another document, which this \
                 emulator does not resolve, so the run was not carried out."
            ),
        );
    }
    let mut workflows = ast.workflows();
    let (Some(workflow), None) = (workflows.next(), workflows.next()) else {
        return RunExecution::failed(
            RUN_DEFINITION_UNREADABLE_FAILURE_REASON,
            format!(
                "The definition document {path} does not declare exactly one workflow, so \
                 there is no run to carry out."
            ),
        );
    };
    let tasks: BTreeMap<String, ::wdl_ast::v1::TaskDefinition> = ast
        .tasks()
        .map(|task| (task.name().text().to_string(), task))
        .collect();
    let json = parameters.map(|parameters| document_to_json(parameters, 0));
    let mut performance = Performance {
        budget: Budget::new(MAX_RUN_STEPS, MAX_RUN_VALUE_BYTES, MAX_RUN_TIME),
        tasks: BTreeMap::new(),
        failed_task: None,
    };
    match performance.workflow(&workflow, &tasks, json.as_ref()) {
        Ok(outputs) => {
            let name = workflow.name().text().to_string();
            match outputs_object(&name, &outputs) {
                Some(bytes) => RunExecution {
                    terminal_status: super::RUN_STATUS_COMPLETED.to_string(),
                    failure_reason: None,
                    status_message: Some(single_line(&format!(
                        "The workflow {name} ran to completion over {} task(s); its outputs \
                         are at the run's output location.",
                        performance.tasks.len()
                    ))),
                    tasks: performance.tasks,
                    outputs: vec![(RUN_OUTPUTS_OBJECT_NAME.to_string(), bytes)],
                    outputs_delivered: false,
                },
                None => RunExecution {
                    tasks: performance.tasks,
                    ..RunExecution::failed(
                        RUN_NOT_CARRIED_OUT_FAILURE_REASON,
                        format!(
                            "The workflow {name} produced more output than one run of this \
                             emulator may store."
                        ),
                    )
                },
            }
        }
        Err(unperformed) => {
            let (reason, message) = match performance.failed_task.as_ref() {
                Some(message) => (RUN_TASK_FAILED_FAILURE_REASON, message.clone()),
                None => (
                    RUN_NOT_CARRIED_OUT_FAILURE_REASON,
                    format!(
                        "The workflow in {path} needs {}, which this emulator does not carry \
                         out, so the run did not run.",
                        unperformed.what
                    ),
                ),
            };
            RunExecution {
                tasks: performance.tasks,
                ..RunExecution::failed(reason, message)
            }
        }
    }
}

/// The outputs document a completed run stores, or `None` when it is past
/// [`MAX_RUN_OUTPUT_BYTES`].
///
/// Each output is keyed by the workflow's own name and the output's, which is how the
/// language qualifies a workflow's outputs, and the values are the JSON form of what the
/// performance computed ([`WdlValue::to_json`]).
fn outputs_object(workflow: &str, outputs: &BTreeMap<String, WdlValue>) -> Option<Vec<u8>> {
    let mut document = ::serde_json::Map::new();
    for (name, value) in outputs {
        document.insert(format!("{workflow}.{name}"), value.to_json());
    }
    let bytes = ::serde_json::to_vec(&::serde_json::Value::Object(document)).ok()?;
    (bytes.len() <= MAX_RUN_OUTPUT_BYTES).then_some(bytes)
}

/// One run's performance, carrying the state the whole of it shares.
struct Performance {
    budget: Budget,
    /// The tasks performed so far, keyed by the id each was minted with.
    tasks: BTreeMap<u64, RunTask>,
    /// The message of the task that did NOT succeed, once one has: a run stops at its first
    /// failed task, and that task is why the run failed.
    failed_task: Option<String>,
}

impl Performance {
    /// Carry out `workflow`: bind its inputs, perform its items in document order, and
    /// answer its outputs.
    fn workflow(
        &mut self,
        workflow: &WorkflowDefinition,
        tasks: &BTreeMap<String, ::wdl_ast::v1::TaskDefinition>,
        parameters: Option<&::serde_json::Value>,
    ) -> Performed<BTreeMap<String, WdlValue>> {
        let name = workflow.name().text().to_string();
        let mut scope = Scope::new();
        if let Some(inputs) = workflow.input() {
            for declaration in inputs.declarations() {
                self.budget.spend()?;
                let declared = declaration.name().text().to_string();
                if let Some(value) = supplied_parameter(parameters, &name, &declared) {
                    scope.insert(declared, value);
                    continue;
                }
                match declaration.expr() {
                    Some(expr) => {
                        let value = self.value(&expr, &scope)?;
                        scope.insert(declared, value);
                    }
                    None if declaration.ty().is_optional() => {
                        scope.insert(declared, WdlValue::None);
                    }
                    None => {
                        return Err(Unperformed::new("a workflow input no parameter supplied"));
                    }
                }
            }
        }
        for item in workflow.items() {
            self.budget.spend()?;
            match item {
                WorkflowItem::Declaration(declaration) => {
                    let value = self.value(&declaration.expr(), &scope)?;
                    scope.insert(declaration.name().text().to_string(), value);
                }
                WorkflowItem::Call(call) => {
                    let (name, outputs) = self.call(&call, tasks, &scope)?;
                    scope.insert(name, WdlValue::Object(outputs));
                }
                WorkflowItem::Conditional(_) => {
                    return Err(Unperformed::new("a conditional statement"));
                }
                WorkflowItem::Scatter(_) => return Err(Unperformed::new("a scatter statement")),
                // The sections that declare nothing to perform: the inputs are bound above,
                // the outputs are carried out below, and the metadata and hints sections
                // describe the workflow rather than doing anything.
                WorkflowItem::Input(_)
                | WorkflowItem::Output(_)
                | WorkflowItem::Metadata(_)
                | WorkflowItem::ParameterMetadata(_)
                | WorkflowItem::Hints(_) => {}
            }
        }
        let mut outputs = BTreeMap::new();
        if let Some(section) = workflow.output() {
            for declaration in section.declarations() {
                self.budget.spend()?;
                let value = self.value(&declaration.expr(), &scope)?;
                outputs.insert(declaration.name().text().to_string(), value);
            }
        }
        Ok(outputs)
    }

    /// One `call` statement: which task it names, with which inputs, and the outputs that
    /// task produced — bound in the workflow's scope under the call's own name.
    fn call(
        &mut self,
        call: &::wdl_ast::v1::CallStatement,
        tasks: &BTreeMap<String, ::wdl_ast::v1::TaskDefinition>,
        scope: &Scope,
    ) -> Performed<(String, BTreeMap<String, WdlValue>)> {
        let target_names = call.target();
        let mut names = target_names.names();
        let (Some(target), None) = (names.next(), names.next()) else {
            return Err(Unperformed::new("a call into an imported document"));
        };
        let target = target.text().to_string();
        let called = tasks
            .get(&target)
            .ok_or_else(|| Unperformed::new("a call of a task the document does not declare"))?;
        let name = match call.alias() {
            Some(alias) => alias.name().text().to_string(),
            None => target.clone(),
        };
        let mut supplied = Scope::new();
        for input in call.inputs() {
            self.budget.spend()?;
            let input_name = input.name().text().to_string();
            let value = match input.expr() {
                Some(expr) => self.value(&expr, scope)?,
                // `call t { input: x }` binds the task's `x` to the workflow's own `x`,
                // which is the language's implicit bind.
                None => scope
                    .get(&input_name)
                    .cloned()
                    .ok_or_else(|| Unperformed::new("a name declared nowhere above its use"))?,
            };
            supplied.insert(input_name, value);
        }
        if self.tasks.len() >= MAX_RUN_TASKS {
            return Err(Unperformed::new("more tasks than one run may perform"));
        }
        let id = FIRST_TASK_ID + self.tasks.len() as u64;
        let performed = perform_task(
            called,
            &supplied,
            &mut self.budget,
            id.to_string(),
            super::fresh_uuid(),
            name.clone(),
        )?;
        let failed = performed.task.settled_status == TASK_STATUS_FAILED;
        let message = performed.task.status_message.clone();
        self.tasks.insert(id, performed.task);
        if failed {
            self.failed_task = Some(single_line(&message.unwrap_or_else(|| {
                format!("Task {name} of the workflow did not succeed.")
            })));
            return Err(Unperformed::new("a task that did not succeed"));
        }
        Ok((name, performed.outputs))
    }

    /// One expression, in `scope`.
    fn value(&mut self, expr: &Expr, scope: &Scope) -> Performed<WdlValue> {
        Evaluator {
            scope,
            files: None,
            budget: &mut self.budget,
        }
        .value(expr)
    }
}

/// The parameter a run supplied for the workflow input `input`, if it supplied one.
///
/// Both spellings a run's parameters use are read: the input's own name, and the name
/// qualified by the workflow's (`<workflow>.<input>`), which is how the language writes a
/// workflow's inputs in a parameters document.
fn supplied_parameter(
    parameters: Option<&::serde_json::Value>,
    workflow: &str,
    input: &str,
) -> Option<WdlValue> {
    let members = parameters?.as_object()?;
    members
        .get(&format!("{workflow}.{input}"))
        .or_else(|| members.get(input))
        .map(WdlValue::from_json)
}
