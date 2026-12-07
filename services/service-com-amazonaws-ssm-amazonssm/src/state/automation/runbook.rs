// SPDX-License-Identifier: CC0-1.0

//! The Automation runbook an execution runs: the steps its content declares, the
//! variables each step's inputs are resolved against, and the choice a branch step makes.
//!
//! An Automation runbook declares its steps as `mainSteps`, each with a `name`, the
//! `action` that step performs and the `inputs` that action takes, plus the flow members
//! that say where the walk goes next (`nextStep`, `isEnd`) and what a failure does
//! (`onFailure`, `isCritical`). This module reads those declarations out of the content
//! the document store already holds and nothing else: the content is read through the ONE
//! document parser this service reads document content with
//! ([`super::super::load_single_document`]), so a runbook is the same tree every other
//! document read derives its report from, already bounded in size and nesting when it was
//! persisted.
//!
//! Everything here is PURE — a function of the content and of the execution's own
//! parameters — so the walk in [`super`] is the only place that moves a status, and the
//! reading of a runbook is pinned by this module's own tests.

use std::collections::{BTreeMap, BTreeSet};

use ::serde_json::{Map, Value};

/// How many steps of one runbook this emulator walks.
///
/// The step count comes from caller-supplied content, and every step the walk enters
/// holds a step-execution record for as long as the execution is reported, so the walk
/// needs a bound that does not depend on the content being friendly. This is the
/// emulator's own guard rather than a published quota.
pub const MAX_RUNBOOK_STEPS: usize = 200;

/// The `onFailure` a step that declares none runs with: "The action to take if the step
/// fails. The default value is `Abort`" (`StepExecution$OnFailure`).
pub const ON_FAILURE_ABORT: &str = "Abort";

/// The `onFailure` that lets the walk carry on past a failed step: "Continue will ignore
/// the failure of current step and allow automation to run the next step"
/// (`StepExecution$ValidNextSteps`).
pub const ON_FAILURE_CONTINUE: &str = "Continue";

/// The `onFailure` form that names the step to go to instead: `onFailure: "step:<name>"`.
pub const ON_FAILURE_STEP_PREFIX: &str = "step:";

/// One step of a runbook, exactly as the content declares it.
#[derive(Debug, Clone)]
pub struct RunbookStep {
    /// "The name of this execution step" (`StepExecution$StepName`), unique within the
    /// runbook, which is what `nextStep` and the `step:` form of `onFailure` name.
    pub name: String,
    /// "The action this step performs. The action determines the behavior of the step"
    /// (`StepExecution$Action`).
    pub action: String,
    /// The step's `inputs` as the content declares them, before the execution's variables
    /// are resolved into them ([`resolve`]).
    pub inputs: Map<String, Value>,
    /// "The next step after the step succeeds" (`StepExecution$NextStep`); the step
    /// declared after this one when the content names none.
    pub next_step: Option<String>,
    /// "The flag which can be used to end automation no matter whether the step succeeds
    /// or fails" (`StepExecution$IsEnd`).
    pub is_end: Option<bool>,
    /// "The action to take if the step fails" (`StepExecution$OnFailure`).
    pub on_failure: Option<String>,
    /// "The flag which can be used to help decide whether the failure of current step
    /// leads to the Automation failure" (`StepExecution$IsCritical`).
    pub is_critical: Option<bool>,
    /// "The maximum number of tries to run the action of the step"
    /// (`StepExecution$MaxAttempts`).
    pub max_attempts: Option<i32>,
    /// "The timeout seconds of the step" (`StepExecution$TimeoutSeconds`).
    pub timeout_seconds: Option<i64>,
    /// The values the step DECLARES it produces, in the content's own order: the `outputs`
    /// of a step whose action answers a document ([`StepOutput`]). Empty for a step that
    /// declares none, which produces nothing to select.
    pub outputs: Vec<StepOutput>,
}

/// ONE value a step declares it produces: the name it is known by inside the execution, the
/// place in the action's own answer it is taken from, and the type it is read as.
///
/// A step's `outputs` entry carries exactly those three members — `Name`, `Selector` and
/// `Type` — and a step's outputs are what the rest of the runbook references as
/// `{{ <step>.<Name> }}` and what the document's own `outputs` project.
#[derive(Debug, Clone)]
pub struct StepOutput {
    /// The name the output is known by within the execution.
    pub name: String,
    /// The reference path into the action's answer the value is taken from, as the content
    /// declares it (`$.Parameter.Value`).
    pub selector: String,
    /// The type the value is read as, from the set a runbook's outputs declare
    /// ([`OUTPUT_TYPE_STRING`] and its siblings). Empty where the content declares none.
    pub output_type: String,
}

/// The declared output type of a single text value.
///
/// SOURCE: the `Type` values the Systems Manager Automation documentation publishes for a
/// step's `outputs` — `String`, `Integer`, `Boolean`, `StringList`, `StringMap` and
/// `MapList` — which are the same type names a runbook's own `parameters` are declared
/// with.
pub const OUTPUT_TYPE_STRING: &str = "String";

/// The declared output type of a whole number (same source).
pub const OUTPUT_TYPE_INTEGER: &str = "Integer";

/// The declared output type of a boolean (same source).
pub const OUTPUT_TYPE_BOOLEAN: &str = "Boolean";

/// The declared output type of a list of text values (same source).
pub const OUTPUT_TYPE_STRING_LIST: &str = "StringList";

/// The declared output type of one mapping (same source).
pub const OUTPUT_TYPE_STRING_MAP: &str = "StringMap";

/// The declared output type of a list of mappings (same source).
pub const OUTPUT_TYPE_MAP_LIST: &str = "MapList";

impl RunbookStep {
    /// Whether a failure of this step fails the whole execution: `isCritical` as the step
    /// declares it, and the default a step that declares none carries.
    ///
    /// "The flag which can be used to help decide whether the failure of current step leads
    /// to the Automation failure" (`StepExecution$IsCritical`) is decided by the step's own
    /// `onFailure` where the step declares no flag of its own: a step the runbook asks the
    /// walk to CONTINUE past is one whose failure the runbook has already said to ignore
    /// ("Continue will ignore the failure of current step and allow automation to run the
    /// next step", `StepExecution$ValidNextSteps`), so such a failure is not the automation's;
    /// every other `onFailure` — `Abort`, which is the default, and the `step:` form that
    /// routes the walk — leaves the failure critical.
    pub fn critical(&self) -> bool {
        self.is_critical
            .unwrap_or(self.on_failure() != ON_FAILURE_CONTINUE)
    }

    /// What a failure of this step does to the walk: `onFailure` as the step declares it,
    /// and [`ON_FAILURE_ABORT`] for a step that declares none.
    pub fn on_failure(&self) -> &str {
        self.on_failure
            .as_deref()
            .filter(|declared| !declared.is_empty())
            .unwrap_or(ON_FAILURE_ABORT)
    }
}

/// The steps `content` declares, in the content's own order, or why that content declares
/// no runbook this service can walk.
///
/// A runbook's steps are its `mainSteps`, and a step with no `name` or no `action` is not
/// one the walk could enter or run, so content missing either declares no runnable
/// runbook rather than a step the walk would have to guess at. Two steps of one runbook
/// cannot share a name: `nextStep` names a step by it.
pub fn steps_of(content: &str) -> Result<Vec<RunbookStep>, String> {
    let tree = super::super::load_single_document(content)
        .map_err(|_| "Content could not be read as one document tree".to_string())?;
    let document = super::super::document_as_json(&tree, super::super::MAX_DOCUMENT_DEPTH)
        .ok_or_else(|| "Content could not be read as one document tree".to_string())?;
    let declared = document
        .get("mainSteps")
        .and_then(Value::as_array)
        .ok_or_else(|| "Content declares no mainSteps, so it declares no steps to run".to_string())?;
    let steps = steps_declared(declared)?;
    if steps.is_empty() {
        return Err("Content declares no steps to run".to_string());
    }
    Ok(steps)
}

/// The steps a LIST of step declarations declares, in its own order, or why that list
/// declares no steps this service can walk.
///
/// The one reading of a step declaration: a runbook's own `mainSteps` and the `Steps` an
/// `aws:loop` runs each iteration ([`loop_of`]) are declared the same way, so both are read
/// here and neither can read a flow member the other does not — and both are held to
/// [`MAX_RUNBOOK_STEPS`] HERE, where every reader of a step list goes through, so a list
/// nested inside a step is bounded like the runbook's own. What the ITERATIONS of those
/// steps may come to is bounded beside it, by the records one execution may hold
/// ([`super::MAX_STEP_RECORDS`]), so the product of body size, iteration count and nesting
/// cannot grow this store without bound.
pub fn steps_declared(declared: &[Value]) -> Result<Vec<RunbookStep>, String> {
    if declared.len() > MAX_RUNBOOK_STEPS {
        return Err(format!(
            "Content declares {} steps; a runbook this emulator runs declares at most \
             {MAX_RUNBOOK_STEPS}",
            declared.len()
        ));
    }
    let mut steps: Vec<RunbookStep> = Vec::with_capacity(declared.len());
    let mut named: BTreeSet<String> = BTreeSet::new();
    for step in declared {
        let Some(declaration) = step.as_object() else {
            return Err("Every step of mainSteps must be a mapping".to_string());
        };
        let Some(name) = text_of(declaration, "name") else {
            return Err("Every step of mainSteps must declare a name".to_string());
        };
        let Some(action) = text_of(declaration, "action") else {
            return Err(format!("Step {name} declares no action"));
        };
        if !named.insert(name.clone()) {
            return Err(format!(
                "Step {name} is declared twice; a step name is unique within a runbook"
            ));
        }
        steps.push(RunbookStep {
            name,
            action,
            inputs: declaration
                .get("inputs")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
            next_step: text_of(declaration, "nextStep"),
            is_end: declaration.get("isEnd").and_then(Value::as_bool),
            on_failure: text_of(declaration, "onFailure"),
            is_critical: declaration.get("isCritical").and_then(Value::as_bool),
            max_attempts: declaration
                .get("maxAttempts")
                .and_then(Value::as_i64)
                .and_then(|attempts| i32::try_from(attempts).ok()),
            timeout_seconds: declaration.get("timeoutSeconds").and_then(Value::as_i64),
            outputs: step_outputs(declaration),
        });
    }
    Ok(steps)
}

/// The outputs one step declares, in the content's own order.
///
/// An entry that names no `Name` or no `Selector` declares no output a value could be taken
/// from or referenced by, so it is left out rather than guessed at — the step still runs,
/// and selects the outputs it did declare.
fn step_outputs(declaration: &Map<String, Value>) -> Vec<StepOutput> {
    let declared = declaration
        .get("outputs")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut outputs: Vec<StepOutput> = Vec::new();
    for output in declared.iter().take(MAX_STEP_OUTPUTS) {
        let Some(output) = output.as_object() else {
            continue;
        };
        let (Some(name), Some(selector)) = (text_of(output, "Name"), text_of(output, "Selector"))
        else {
            continue;
        };
        outputs.push(StepOutput {
            name,
            selector,
            output_type: text_of(output, "Type").unwrap_or_default(),
        });
    }
    outputs
}

/// How many outputs of one step this emulator selects.
///
/// A step's outputs are reported as `StepExecution$Outputs`, an `AutomationParameterMap`,
/// which the model admits at most [`MAX_AUTOMATION_PARAMETER_MAP_ENTRIES`] entries of — so a
/// step that declares more than one map may hold declares more than this emulator selects.
pub const MAX_STEP_OUTPUTS: usize = MAX_AUTOMATION_PARAMETER_MAP_ENTRIES;

/// How many outputs the DOCUMENT may declare, read for the same reason: the execution's own
/// `AutomationExecution$Outputs` is an `AutomationParameterMap` too.
pub const MAX_DECLARED_OUTPUTS: usize = MAX_AUTOMATION_PARAMETER_MAP_ENTRIES;

/// How many entries an `AutomationParameterMap` carries, from the modelled shape's own
/// length constraint (`smithy_query(query="shape",shape="AutomationParameterMap")`:
/// `length {min: 1, max: 200}`).
pub const MAX_AUTOMATION_PARAMETER_MAP_ENTRIES: usize = 200;

/// The outputs the DOCUMENT declares, in the content's own order: the `outputs` member of an
/// Automation runbook, each entry naming one step's output as `<step>.<output>`.
///
/// "The list of execution outputs as defined in the Automation runbook"
/// (`AutomationExecution$Outputs`) is this list projected over what the steps produced, so
/// what a runbook declares here is read once, when the execution starts, out of the same
/// content its steps are read from. Content that declares none projects nothing.
pub fn declared_outputs(content: &str) -> Vec<String> {
    let Ok(tree) = super::super::load_single_document(content) else {
        return Vec::new();
    };
    let Some(document) = super::super::document_as_json(&tree, super::super::MAX_DOCUMENT_DEPTH)
    else {
        return Vec::new();
    };
    document
        .get("outputs")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .take(MAX_DECLARED_OUTPUTS)
        .filter_map(Value::as_str)
        .filter(|declared| !declared.is_empty())
        .map(str::to_string)
        .collect()
}

/// A non-empty string member of a declaration.
fn text_of(declaration: &Map<String, Value>, member: &str) -> Option<String> {
    declaration
        .get(member)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// The reference form a runbook's inputs carry a variable in: `{{ Name }}`, with any
/// amount of space inside the braces — the one scan every document of this service reads
/// its references through ([`crate::state::document_references`]), so a runbook's step
/// inputs and a command document's script cannot disagree about what a reference is.
use crate::state::document_references::{resolved_from_map, ReferenceProblem};

/// How many bytes of RESOLVED step inputs one execution may produce.
///
/// Resolving a reference replaces `{{ Name }}` — some seven bytes of a runbook's own
/// content — with the value the execution holds for it, which the modelled
/// `AutomationParameterValue` admits up to 512 bytes of, 50 to a parameter. The expansion
/// is therefore the PRODUCT of two values a caller chooses: how many references the
/// content carries (bounded by [`super::super::MAX_DOCUMENT_CONTENT`], which admits
/// thousands of them) and how long each resolves to. This is the cap on that product: the
/// resolved inputs one execution produces and STORES, across every step it walks, may not
/// exceed twice the content a whole document may hold, after which the step that ran over
/// it fails. Nothing else bounds the product, so it is charged here rather than per step.
pub const MAX_RESOLVED_INPUT_BYTES: usize = 2 * super::super::MAX_DOCUMENT_CONTENT;

/// `value` with every `{{ Name }}` reference in it replaced by what `variables` holds for
/// that name, or the name the execution has no value for.
///
/// "Fully-resolved values passed into the step before execution"
/// (`StepExecution$Inputs`): a step's inputs are resolved BEFORE the action runs, so a
/// reference the execution cannot resolve is a failure of the step rather than a value
/// passed on as the literal text of the reference. Strings are substituted inside, and a
/// list or a mapping is resolved member by member, so a reference resolves wherever the
/// content carries one.
///
/// Bounded by a whole [`MAX_RESOLVED_INPUT_BYTES`] budget of its own; an execution's walk
/// charges every step against ONE budget ([`resolve_inputs`]).
pub fn resolve(value: &Value, variables: &BTreeMap<String, String>) -> Result<Value, String> {
    let mut budget = MAX_RESOLVED_INPUT_BYTES;
    resolve_within(value, variables, &mut budget)
}

/// [`resolve`], charging what it produces against `budget`.
fn resolve_within(
    value: &Value,
    variables: &BTreeMap<String, String>,
    budget: &mut usize,
) -> Result<Value, String> {
    Ok(match value {
        Value::String(text) => Value::String(resolve_text(text, variables, budget)?),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| resolve_within(item, variables, budget))
                .collect::<Result<Vec<Value>, String>>()?,
        ),
        Value::Object(members) => {
            let mut resolved = Map::new();
            for (member, held) in members {
                resolved.insert(member.clone(), resolve_within(held, variables, budget)?);
            }
            Value::Object(resolved)
        }
        other => other.clone(),
    })
}

/// `text` with every reference in it resolved, or the FIRST name `variables` holds no
/// value for — or the budget it would have run over.
///
/// The scan, the measurement and the substitution are the shared ones
/// ([`crate::state::document_references::resolved_text`]); what belongs to an Automation
/// execution is the WORDING of the two failures, which is what this adds.
fn resolve_text(
    text: &str,
    variables: &BTreeMap<String, String>,
    budget: &mut usize,
) -> Result<String, String> {
    resolved_from_map(text, variables, budget).map_err(|problem| match problem {
        ReferenceProblem::Unresolved(name) => format!("Failed to resolve input parameter {name}"),
        ReferenceProblem::OverBudget => format!(
            "Resolving the inputs of this automation's steps produced more than \
             {MAX_RESOLVED_INPUT_BYTES} bytes"
        ),
    })
}

/// A step's whole `inputs` mapping with every reference in it resolved ([`resolve`]), or
/// the name the execution has no value for.
///
/// `budget` is what is LEFT of the execution's [`MAX_RESOLVED_INPUT_BYTES`]: one budget
/// spans every step an execution walks, so the resolved inputs it produces and stores are
/// bounded however many references its runbook carries and however long each resolves to.
pub fn resolve_inputs(
    inputs: &Map<String, Value>,
    variables: &BTreeMap<String, String>,
    budget: &mut usize,
) -> Result<Map<String, Value>, String> {
    let mut resolved = Map::new();
    for (member, declared) in inputs {
        resolved.insert(member.clone(), resolve_within(declared, variables, budget)?);
    }
    Ok(resolved)
}

/// One value as a step's `Inputs` reports it: "Fully-resolved values passed into the step
/// before execution" (`StepExecution$Inputs`), a map of string to STRING, so each resolved
/// value is reported as the JSON LITERAL it is — a string inside its own quotes, a number,
/// list or mapping as the JSON it was declared as.
pub fn reported(value: &Value) -> String {
    value.to_string()
}

/// One value as the WALK reads it: the text the value carries, which is what a step's own
/// action is run with — the span an `aws:sleep` waits out, the instance ids an
/// `aws:changeInstanceState` names, the sides a branch condition compares.
pub fn rendered(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The choices a branch step makes its decision from: "aws:branch" takes `Choices`, each
/// naming the step to go to when its condition holds, and an optional `Default` for when
/// none of them does.
#[derive(Debug, Clone)]
pub struct Branch {
    /// The choices in the content's own order: the first one whose condition holds is the
    /// one the branch takes.
    pub choices: Vec<Choice>,
    /// The step the branch takes when no choice holds, when the content names one.
    pub default: Option<String>,
}

/// One choice of a branch step: the step it names, and the condition that has to hold.
#[derive(Debug, Clone)]
pub struct Choice {
    /// The step this choice goes to.
    pub next_step: String,
    /// The condition as the content declares it, read by [`holds`].
    pub condition: Map<String, Value>,
}

/// The branch `inputs` declares, or why those inputs are not a branch this service can
/// decide.
pub fn branch_of(inputs: &Map<String, Value>) -> Result<Branch, String> {
    let declared = inputs
        .get("Choices")
        .and_then(Value::as_array)
        .ok_or_else(|| "The Choices of a branch step must be a list of choices".to_string())?;
    let mut choices = Vec::with_capacity(declared.len());
    for choice in declared {
        let Some(condition) = choice.as_object() else {
            return Err("Every choice of a branch step must be a mapping".to_string());
        };
        let Some(next_step) = text_of(condition, "NextStep") else {
            return Err("Every choice of a branch step must name its NextStep".to_string());
        };
        choices.push(Choice {
            next_step,
            condition: condition.clone(),
        });
    }
    Ok(Branch {
        choices,
        default: text_of(inputs, "Default"),
    })
}

/// The step input of an `aws:loop` step naming the steps ONE iteration runs: "Steps — The
/// steps to run in the loop" (`aws:loop` inputs).
pub const LOOP_STEPS_INPUT: &str = "Steps";

/// The step input naming the values a loop iterates over, one iteration each: "Iterators —
/// The list of values to iterate over" (same inputs).
pub const LOOP_ITERATORS_INPUT: &str = "Iterators";

/// The step input carrying the condition a loop iterates WHILE it holds: "LoopCondition —
/// The condition that must be true for the loop to continue" (same inputs), stated in the
/// same grammar a branch choice's condition is ([`holds`]).
pub const LOOP_CONDITION_INPUT: &str = "LoopCondition";

/// The step input naming the TYPE the values a loop iterates over are read as:
/// "IteratorDataType — The data type of the Iterators values" (same inputs). It is part of
/// the ITERATOR form of the step, so it is read together with [`LOOP_ITERATORS_INPUT`]
/// wherever the form a loop declares is decided ([`loop_inputs_conflict_message`]).
pub const LOOP_ITERATOR_DATA_TYPE_INPUT: &str = "IteratorDataType";

/// The step input bounding how many iterations a loop runs: "MaxIterations — The maximum
/// number of times the loop can run" (same inputs).
pub const LOOP_MAX_ITERATIONS_INPUT: &str = "MaxIterations";

/// The largest `MaxIterations` an `aws:loop` step may declare: "Maximum value: 100" (the
/// `aws:loop` input reference). A runbook declaring more than this declares a loop the
/// service does not run, so the document is refused when it is created rather than when it
/// is started.
pub const LOOP_MAX_ITERATIONS: usize = 100;

/// The smallest `MaxIterations` an `aws:loop` step may declare (same reference, "Minimum
/// value: 1"): a loop that may run no iteration at all runs nothing.
pub const LOOP_MIN_ITERATIONS: usize = 1;

/// The inputs an `aws:loop` step carries that are NOT resolved when the step opens: the
/// steps one iteration runs and the condition the loop is iterated while.
///
/// Both are read ONCE PER ITERATION rather than once per step: an inner step's own `inputs`
/// are resolved when that step opens, against the values the execution holds by then, and
/// the condition is what the values the previous iteration produced are judged by — so
/// resolving either at the loop's own opening would freeze them at the values of the
/// instant the loop began.
pub const LOOP_DEFERRED_INPUTS: &[&str] = &[LOOP_STEPS_INPUT, LOOP_CONDITION_INPUT];

/// What a step INSIDE a loop reads the value its iteration is running for as: the loop
/// step's own name followed by this, which is the reference the `aws:loop` action publishes
/// for it ("you can reference the value of the current iteration using
/// `{{ <loop step name>.CurrentIteratorValue }}`", the `aws:loop` action reference).
///
/// It is the loop STEP that binds it, so a step of a loop's body — and a step of a loop
/// nested inside it — resolves one such reference per enclosing loop, each under that
/// loop's own name.
pub const LOOP_ITERATOR_VALUE_VARIABLE: &str = "CurrentIteratorValue";

/// The loop an `aws:loop` step's inputs declare: the steps one iteration runs, and what
/// decides whether another iteration runs.
#[derive(Debug, Clone)]
pub struct Loop {
    /// The steps ONE iteration runs, in the content's own order.
    pub body: Vec<RunbookStep>,
    /// The values the loop iterates over, one iteration each, where `Iterators` names them;
    /// `None` for a loop that iterates on a condition instead.
    pub iterator_values: Option<Vec<String>>,
    /// The condition the loop iterates WHILE it holds, as the content DECLARES it: read
    /// again before each iteration; `None` for a loop that iterates over values.
    pub condition: Option<Map<String, Value>>,
    /// How many iterations this loop runs at most: what `MaxIterations` declares, and
    /// [`LOOP_MAX_ITERATIONS`] for a loop that declares none.
    pub max_iterations: usize,
}

/// The loop `inputs` declares, or why those inputs are not a loop this service can run.
///
/// `declared` is the step's inputs as the CONTENT declares them, because the two members
/// [`LOOP_DEFERRED_INPUTS`] names are read per iteration rather than at the step's own
/// opening; everything else is read off `inputs`, which the walk has already resolved.
pub fn loop_of(
    inputs: &Map<String, Value>,
    declared: &Map<String, Value>,
    step_name: &str,
) -> Result<Loop, String> {
    let steps = declared
        .get(LOOP_STEPS_INPUT)
        .and_then(Value::as_array)
        .ok_or_else(|| {
            format!("The {LOOP_STEPS_INPUT} of a loop step must be a list of steps")
        })?;
    let body = steps_declared(steps)?;
    if body.is_empty() {
        return Err(format!(
            "The {LOOP_STEPS_INPUT} of a loop step must declare at least one step to run"
        ));
    }
    let iterator_values = inputs.get(LOOP_ITERATORS_INPUT).map(listed);
    let condition = declared
        .get(LOOP_CONDITION_INPUT)
        .and_then(Value::as_object)
        .cloned();
    if declares_both_loop_forms(inputs, declared) {
        return Err(loop_inputs_conflict_message(step_name));
    }
    // The same completeness rule a SUPPLIED body is held to
    // ([`loop_rejection`]): a step reaching here declaring neither form completely names no
    // end to its iteration, so the start path and the create path refuse one content alike
    // rather than running the default bound over a loop nothing terminates. A body this
    // crate publishes is read through the same walk, so it is held to it too.
    if !declares_a_loop_form(inputs) && !declares_a_loop_form(declared) {
        return Err(loop_missing_inputs_message(
            step_name,
            &provided_loop_inputs(declared),
        ));
    }
    let max_iterations = match inputs.get(LOOP_MAX_ITERATIONS_INPUT) {
        None => LOOP_MAX_ITERATIONS,
        Some(declared) => {
            declared_iterations(declared).map_err(|provided| max_iterations_message(step_name, &provided))?
        }
    };
    Ok(Loop {
        body,
        iterator_values,
        condition,
        max_iterations,
    })
}

/// The values a step input that names SEVERAL of them carries: the elements of a list, and
/// the comma-separated values of one text, which is what a `StringList` parameter resolves
/// to when it is referenced ([`super::AutomationExecutionRecord::variables`]).
///
/// Read by a loop's own `Iterators` and by the `DesiredValues` of a property assertion
/// ([`super::actions::property_step`]), so a list a runbook declares inline and one it
/// references are the same values either way.
pub fn listed(value: &Value) -> Vec<String> {
    match value {
        Value::Array(items) => items.iter().map(rendered).collect(),
        Value::String(text) if text.is_empty() => Vec::new(),
        Value::String(text) => text.split(',').map(str::to_string).collect(),
        other => vec![rendered(other)],
    }
}

/// The iteration count a `MaxIterations` value names, or `Err` with the value as the
/// content wrote it when it names none this action runs.
fn declared_iterations(value: &Value) -> Result<usize, String> {
    let read = match value {
        Value::Number(number) => number.as_u64().and_then(|held| usize::try_from(held).ok()),
        Value::String(text) => text.parse::<usize>().ok(),
        _ => None,
    };
    match read.filter(|held| (LOOP_MIN_ITERATIONS..=LOOP_MAX_ITERATIONS).contains(held)) {
        Some(declared) => Ok(declared),
        None => Err(rendered(value)),
    }
}

/// How Systems Manager states that a runbook declares a loop of more iterations than the
/// `aws:loop` action runs, or of fewer than one.
///
/// The step's name and the value the content declared are the variable parts — both the
/// content's own — and the bounds are the published ones ([`LOOP_MIN_ITERATIONS`],
/// [`LOOP_MAX_ITERATIONS`]); everything else is fixed text, including the quotes around the
/// input's name and the full stop that ends each of the two sentences.
pub fn max_iterations_message(step_name: &str, provided: &str) -> String {
    format!(
        "In step {step_name}, the '{LOOP_MAX_ITERATIONS_INPUT}' input must be at least \
         {LOOP_MIN_ITERATIONS} and not greater than {LOOP_MAX_ITERATIONS}. Provided value was \
         {provided}."
    )
}

/// Whether a loop step's inputs declare ONE of the two forms a loop may take, completely.
///
/// The iterator form is the values to iterate over; the condition form is the condition to
/// iterate while TOGETHER WITH the bound on how many times it may be re-read, because a
/// condition alone names no end to the iteration. A step declaring neither form completely
/// declares no iteration at all ([`loop_missing_inputs_message`]).
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-automation-loop-document-validation` step `task#3`): a runbook whose `aws:loop` step
/// declares `MaxIterations` and its body and nothing else is refused
/// `InvalidDocumentContent` stating the two forms as
/// `Required={LoopCondition, MaxIterations} or Iterators` — which is Systems Manager's own
/// statement that the condition form is the PAIR and the iterator form the values, and the
/// grounding for pairing the two members here.
fn declares_a_loop_form(inputs: &Map<String, Value>) -> bool {
    inputs.contains_key(LOOP_ITERATORS_INPUT)
        || (inputs.contains_key(LOOP_CONDITION_INPUT)
            && inputs.contains_key(LOOP_MAX_ITERATIONS_INPUT))
}

/// The inputs a loop step DID declare, as the refusal of an incomplete one lists them:
/// every member name the step's `inputs` carries, in ascending order.
fn provided_loop_inputs(inputs: &Map<String, Value>) -> Vec<String> {
    let mut provided: Vec<String> = inputs.keys().cloned().collect();
    provided.sort();
    provided
}

/// How Systems Manager states that an `aws:loop` step declares neither of the forms a loop
/// may take completely.
///
/// The step's name and the inputs the step DID declare are the variable parts — both the
/// content's own, the inputs in ascending name order — and everything else is fixed text,
/// including the braces around the condition form's two members and the spacing of the
/// provided list.
#[must_use]
pub fn loop_missing_inputs_message(step_name: &str, provided: &[String]) -> String {
    format!(
        "In step {step_name}, missing required input names. \
         Required={{{LOOP_CONDITION_INPUT}, {LOOP_MAX_ITERATIONS_INPUT}}} or \
         {LOOP_ITERATORS_INPUT}, Provided =[ [{}] ].",
        provided.join(", ")
    )
}

/// Whether a loop step's inputs declare BOTH ways of deciding whether another iteration
/// runs: a condition to iterate while, and values to iterate over.
///
/// The two members a loop iterates OVER — the values and the type they are read as — are one
/// form, and the condition it iterates WHILE is the other, so either member of the iterator
/// form standing beside the condition is the conflict. The inputs are read from both the
/// RESOLVED map and the one the content declared, because the condition and the body are
/// deferred to each iteration ([`LOOP_DEFERRED_INPUTS`]) and so stand only in the latter.
fn declares_both_loop_forms(
    inputs: &Map<String, Value>,
    declared: &Map<String, Value>,
) -> bool {
    let holds = |member: &str| inputs.contains_key(member) || declared.contains_key(member);
    holds(LOOP_CONDITION_INPUT)
        && (holds(LOOP_ITERATORS_INPUT) || holds(LOOP_ITERATOR_DATA_TYPE_INPUT))
}

/// How Systems Manager states that an `aws:loop` step declares both of the forms a loop may
/// take at once.
///
/// The step's name is the one variable part — the content's own — and everything else is
/// fixed text, including the braces around the two members of the iterator form and the full
/// stop that ends the sentence.
#[must_use]
pub fn loop_inputs_conflict_message(step_name: &str) -> String {
    format!(
        "In step {step_name}, inputs {LOOP_CONDITION_INPUT} and \
         {{{LOOP_ITERATORS_INPUT}, {LOOP_ITERATOR_DATA_TYPE_INPUT}}} must not be provided \
         together."
    )
}

/// Why `content` declares an `aws:loop` step this service does not run, or `None` when
/// every loop it declares is one it does.
///
/// Read when a document is SUPPLIED rather than when it is started: a runbook whose loop
/// declares more iterations than the action admits is refused at the create, so a document
/// nothing would run is never stored. Content this reading cannot make sense of at all is
/// left to the readings that are about the content as a whole, so this adds no refusal of
/// its own for it.
pub fn loop_rejection(content: &str) -> Option<String> {
    let tree = super::super::load_single_document(content).ok()?;
    let document = super::super::document_as_json(&tree, super::super::MAX_DOCUMENT_DEPTH)?;
    let declared = document.get("mainSteps").and_then(Value::as_array)?;
    for step in declared.iter().take(MAX_RUNBOOK_STEPS) {
        if let Some(why) = loop_step_rejection(step) {
            return Some(why);
        }
    }
    None
}

/// The same reading of ONE step declaration, including the steps a loop runs inside it.
fn loop_step_rejection(step: &Value) -> Option<String> {
    let declaration = step.as_object()?;
    let inputs = declaration.get("inputs").and_then(Value::as_object);
    if declaration.get("action").and_then(Value::as_str) == Some(super::ACTION_LOOP) {
        let step_name = text_of(declaration, "name").unwrap_or_default();
        if let Some(declared) = inputs.and_then(|inputs| inputs.get(LOOP_MAX_ITERATIONS_INPUT)) {
            if let Err(provided) = declared_iterations(declared) {
                return Some(max_iterations_message(&step_name, &provided));
            }
        }
        // A loop iterates EITHER while a condition holds OR over a list of values, never
        // both: a step declaring the two forms at once declares no iteration this action
        // runs, so the body is refused when it is supplied rather than when it is started.
        let declared_inputs = inputs.cloned().unwrap_or_default();
        if declares_both_loop_forms(&declared_inputs, &declared_inputs) {
            return Some(loop_inputs_conflict_message(&step_name));
        }
        // And a step declaring NEITHER form completely declares no iteration either: the
        // refusal names the inputs the step did declare.
        if !declares_a_loop_form(&declared_inputs) {
            return Some(loop_missing_inputs_message(
                &step_name,
                &provided_loop_inputs(&declared_inputs),
            ));
        }
    }
    let body = inputs
        .and_then(|inputs| inputs.get(LOOP_STEPS_INPUT))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    body.iter()
        .take(MAX_RUNBOOK_STEPS)
        .find_map(loop_step_rejection)
}

/// How deep a choice's conditions may nest through `And`, `Or` and `Not`.
///
/// The conditions come from caller-supplied content, and the evaluation below descends
/// through them, so the descent carries its own bound rather than relying on the
/// content's.
const MAX_CONDITION_DEPTH: usize = 16;

/// Whether one choice's condition holds, or why the condition cannot be decided.
///
/// A condition compares one `Variable` with one operator, or composes other conditions
/// with `And`, `Or` or `Not`. The operators are the ones the Automation action reference
/// documents for `aws:branch`: `StringEquals`, `EqualsIgnoreCase`, `StartsWith`,
/// `EndsWith`, `Contains`, the five `Numeric*` comparisons and `BooleanEquals`. An
/// operator outside that set cannot be decided, so the step that declared it fails rather
/// than the branch quietly taking the next choice.
pub fn holds(condition: &Map<String, Value>, depth: usize) -> Result<bool, String> {
    if depth > MAX_CONDITION_DEPTH {
        return Err(format!(
            "A branch choice nests conditions more than {MAX_CONDITION_DEPTH} levels deep"
        ));
    }
    if let Some(all) = condition.get("And").and_then(Value::as_array) {
        return composed(all, depth, true);
    }
    if let Some(any) = condition.get("Or").and_then(Value::as_array) {
        return composed(any, depth, false);
    }
    if let Some(negated) = condition.get("Not").and_then(Value::as_object) {
        return Ok(!holds(negated, depth + 1)?);
    }
    let Some(left) = condition.get("Variable").map(rendered) else {
        return Err(
            "A branch choice must carry a Variable to compare, or And, Or or Not".to_string(),
        );
    };
    for (operator, right) in condition {
        let Some(decided) = compare(operator, &left, right)? else {
            continue;
        };
        return Ok(decided);
    }
    Err(format!(
        "A branch choice on {left:?} carries no comparison this service decides"
    ))
}

/// Whether every (`all`) or any (`!all`) of `conditions` holds.
fn composed(conditions: &[Value], depth: usize, all: bool) -> Result<bool, String> {
    let mut decided = all;
    for condition in conditions {
        let Some(condition) = condition.as_object() else {
            return Err("Every composed branch condition must be a mapping".to_string());
        };
        let held = holds(condition, depth + 1)?;
        decided = if all { decided && held } else { decided || held };
    }
    Ok(decided)
}

/// What `operator` decides about `left` and `right`, `None` when the member is not an
/// operator at all (`NextStep` and `Variable` are members of the same mapping), and `Err`
/// when it is an operator this service cannot decide for these values.
fn compare(operator: &str, left: &str, right: &Value) -> Result<Option<bool>, String> {
    let wanted = rendered(right);
    let numeric = |decide: fn(f64, f64) -> bool| -> Result<Option<bool>, String> {
        let (Ok(left), Ok(wanted)) = (left.parse::<f64>(), wanted.parse::<f64>()) else {
            return Err(format!(
                "A branch choice compares {left:?} with {wanted:?} numerically, and one of them \
                 is not a number"
            ));
        };
        Ok(Some(decide(left, wanted)))
    };
    match operator {
        "NextStep" | "Variable" => Ok(None),
        "StringEquals" => Ok(Some(left == wanted)),
        "EqualsIgnoreCase" => Ok(Some(left.eq_ignore_ascii_case(&wanted))),
        "StartsWith" => Ok(Some(left.starts_with(&wanted))),
        "EndsWith" => Ok(Some(left.ends_with(&wanted))),
        "Contains" => Ok(Some(left.contains(&wanted))),
        "NumericEquals" => numeric(|left, wanted| left == wanted),
        "NumericGreater" => numeric(|left, wanted| left > wanted),
        "NumericLesser" => numeric(|left, wanted| left < wanted),
        "NumericGreaterOrEquals" => numeric(|left, wanted| left >= wanted),
        "NumericLesserOrEquals" => numeric(|left, wanted| left <= wanted),
        "BooleanEquals" => {
            let (Ok(left), Ok(wanted)) = (left.parse::<bool>(), wanted.parse::<bool>()) else {
                return Err(format!(
                    "A branch choice compares {left:?} with {wanted:?} as booleans, and one of \
                     them is not a boolean"
                ));
            };
            Ok(Some(left == wanted))
        }
        _ => Err(format!(
            "A branch choice carries the comparison {operator:?}, which this service does not \
             decide"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A runbook's steps are read out of its content with every flow member the content
    /// declares, and content that declares no runnable step is refused rather than walked.
    #[test]
    fn a_runbooks_steps_are_read_out_of_its_content() {
        let content = r#"{
          "schemaVersion": "0.3",
          "mainSteps": [
            {"name": "decide", "action": "aws:branch", "inputs": {"Choices": [{"NextStep": "wait", "Variable": "{{ Pick }}", "StringEquals": "wait"}], "Default": "stop"}},
            {"name": "wait", "action": "aws:sleep", "inputs": {"Duration": "PT1S"}, "isEnd": true, "onFailure": "Continue", "isCritical": false, "maxAttempts": 2, "timeoutSeconds": 30},
            {"name": "stop", "action": "aws:pause", "inputs": {}, "nextStep": "wait"}
          ]
        }"#;
        let steps = steps_of(content).expect("this content declares steps");
        let names: Vec<&str> = steps.iter().map(|step| step.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["decide", "wait", "stop"],
            "case the step order: expected the content's own order, got {names:?}"
        );
        let wait = &steps[1];
        assert_eq!(
            (
                wait.action.as_str(),
                wait.is_end,
                wait.on_failure.as_deref(),
                wait.critical(),
                wait.max_attempts,
                wait.timeout_seconds
            ),
            (
                "aws:sleep",
                Some(true),
                Some("Continue"),
                false,
                Some(2),
                Some(30)
            ),
            "case the flow members of the second step: expected what the content declares, \
             got {wait:?}"
        );
        assert_eq!(
            steps[2].next_step.as_deref(),
            Some("wait"),
            "case nextStep: expected the step the content names, got {:?}",
            steps[2]
        );

        for (case, content) in [
            ("no mainSteps", r#"{"schemaVersion": "0.3"}"#),
            ("empty mainSteps", r#"{"mainSteps": []}"#),
            ("a step with no action", r#"{"mainSteps": [{"name": "one"}]}"#),
            ("a step with no name", r#"{"mainSteps": [{"action": "aws:sleep"}]}"#),
            (
                "two steps of one name",
                r#"{"mainSteps": [{"name": "one", "action": "aws:sleep"}, {"name": "one", "action": "aws:sleep"}]}"#,
            ),
        ] {
            let read = steps_of(content);
            assert!(
                read.is_err(),
                "case {case:?}: expected content with no runnable runbook to be refused, got \
                 {read:?}"
            );
        }
    }

    /// Every reference in a step's inputs is resolved before the step runs, wherever the
    /// content carries one, and a name the execution holds no value for fails the step.
    #[test]
    fn step_inputs_resolve_every_reference_they_carry() {
        let variables: BTreeMap<String, String> = [
            ("Name".to_string(), "web".to_string()),
            ("Count".to_string(), "3".to_string()),
        ]
        .into_iter()
        .collect();

        for (case, declared, expected) in [
            ("a whole value", "{{ Name }}", "web"),
            ("a value inside text", "the {{ Name }} node", "the web node"),
            ("two references", "{{ Name }}-{{ Count }}", "web-3"),
            ("no reference", "plain", "plain"),
            ("space inside the braces", "{{Name}}", "web"),
        ] {
            let resolved = resolve(&Value::String(declared.to_string()), &variables)
                .unwrap_or_else(|why| panic!("case {case:?}: expected a resolution, got {why:?}"));
            assert_eq!(
                resolved,
                Value::String(expected.to_string()),
                "case {case:?}: expected {expected:?}"
            );
        }

        let nested = ::serde_json::json!({"Values": ["{{ Name }}", 2], "Of": {"It": "{{ Count }}"}});
        assert_eq!(
            resolve(&nested, &variables).expect("every name resolves"),
            ::serde_json::json!({"Values": ["web", 2], "Of": {"It": "3"}}),
            "case a nested input: expected every reference in it resolved"
        );

        let missing = resolve(&Value::String("{{ Absent }}".to_string()), &variables);
        assert_eq!(
            missing,
            Err("Failed to resolve input parameter Absent".to_string()),
            "case an unresolvable reference: expected the name reported, got {missing:?}"
        );
    }

    /// Each documented comparison decides a choice, a composed condition decides from the
    /// conditions under it, and a comparison this service does not decide is refused.
    #[test]
    fn a_branch_choice_decides_by_its_comparison() {
        let condition = |members: ::serde_json::Value| -> Map<String, Value> {
            members
                .as_object()
                .expect("a choice is a mapping")
                .clone()
        };

        for (case, members, expected) in [
            (
                "StringEquals that holds",
                ::serde_json::json!({"NextStep": "a", "Variable": "web", "StringEquals": "web"}),
                true,
            ),
            (
                "StringEquals that does not",
                ::serde_json::json!({"NextStep": "a", "Variable": "web", "StringEquals": "db"}),
                false,
            ),
            (
                "EqualsIgnoreCase",
                ::serde_json::json!({"Variable": "WEB", "EqualsIgnoreCase": "web"}),
                true,
            ),
            (
                "StartsWith",
                ::serde_json::json!({"Variable": "webserver", "StartsWith": "web"}),
                true,
            ),
            (
                "EndsWith",
                ::serde_json::json!({"Variable": "webserver", "EndsWith": "server"}),
                true,
            ),
            (
                "Contains",
                ::serde_json::json!({"Variable": "webserver", "Contains": "bse"}),
                true,
            ),
            (
                "NumericEquals",
                ::serde_json::json!({"Variable": "3", "NumericEquals": 3}),
                true,
            ),
            (
                "NumericGreater",
                ::serde_json::json!({"Variable": "4", "NumericGreater": 3}),
                true,
            ),
            (
                "NumericLesser",
                ::serde_json::json!({"Variable": "2", "NumericLesser": 3}),
                true,
            ),
            (
                "NumericGreaterOrEquals",
                ::serde_json::json!({"Variable": "3", "NumericGreaterOrEquals": 3}),
                true,
            ),
            (
                "NumericLesserOrEquals",
                ::serde_json::json!({"Variable": "3", "NumericLesserOrEquals": 4}),
                true,
            ),
            (
                "BooleanEquals",
                ::serde_json::json!({"Variable": "true", "BooleanEquals": true}),
                true,
            ),
            (
                "And of two that hold",
                ::serde_json::json!({"And": [{"Variable": "a", "StringEquals": "a"}, {"Variable": "2", "NumericEquals": 2}]}),
                true,
            ),
            (
                "And with one that does not",
                ::serde_json::json!({"And": [{"Variable": "a", "StringEquals": "a"}, {"Variable": "2", "NumericEquals": 3}]}),
                false,
            ),
            (
                "Or with one that holds",
                ::serde_json::json!({"Or": [{"Variable": "a", "StringEquals": "b"}, {"Variable": "2", "NumericEquals": 2}]}),
                true,
            ),
            (
                "Not of one that does not hold",
                ::serde_json::json!({"Not": {"Variable": "a", "StringEquals": "b"}}),
                true,
            ),
        ] {
            let decided = holds(&condition(members), 0)
                .unwrap_or_else(|why| panic!("case {case:?}: expected a decision, got {why:?}"));
            assert_eq!(decided, expected, "case {case:?}: expected {expected}");
        }

        for (case, members) in [
            (
                "a comparison outside the documented set",
                ::serde_json::json!({"Variable": "a", "MatchesRegex": "a"}),
            ),
            (
                "no comparison at all",
                ::serde_json::json!({"NextStep": "a", "Variable": "a"}),
            ),
            (
                "no variable to compare",
                ::serde_json::json!({"NextStep": "a", "StringEquals": "a"}),
            ),
            (
                "a numeric comparison of text",
                ::serde_json::json!({"Variable": "web", "NumericEquals": 3}),
            ),
        ] {
            let decided = holds(&condition(members), 0);
            assert!(
                decided.is_err(),
                "case {case:?}: expected a choice this service cannot decide to be refused, got \
                 {decided:?}"
            );
        }
    }
}
