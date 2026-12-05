// SPDX-License-Identifier: CC0-1.0

//! What a template's OUTPUTS and its intrinsic functions are evaluated against, and the
//! evaluation itself: the [`Scope`] every expression resolves in, the outputs a deployment
//! publishes from it, the export names and other stacks' outputs a body really reads, and the
//! bounded [`Resolved`] value one expression yields.
//!
//! One file of [`super`]'s own concern — the return values and identities a resource
//! publishes are computed THERE, out of this scope — split out so each file holds one of the
//! two.

use super::*;

/// Everything an intrinsic function resolves against.
#[derive(Debug, Clone, Copy)]
pub struct Scope<'a> {
    pub stack: StackScope<'a>,
    /// The parameter values in force on the stack, keyed by `ParameterKey`.
    pub parameters: &'a BTreeMap<String, String>,
    /// The TYPE each parameter was declared with, which decides whether a `Ref` to it
    /// resolves to one value or to a list of them.
    pub parameter_types: &'a BTreeMap<String, String>,
    /// The stack's resources, keyed by logical id.
    pub resources: &'a BTreeMap<String, StoredResource>,
    /// The template's `Mappings` section.
    pub mappings: &'a Value,
    /// The template's `Conditions` section.
    pub conditions: &'a Value,
    /// The exported output values a `Fn::ImportValue` resolves against, keyed by export
    /// name: "the value of an output exported by another stack". An export name this map
    /// does not carry is not exported in the account and Region the deployment runs in, so
    /// the import resolves to nothing.
    pub imports: &'a BTreeMap<String, String>,
    /// The other stacks' output values an `Fn::GetStackOutput` resolves against, keyed by
    /// the reference that reads one: "the value of an output of another stack", read by the
    /// stack and the output key rather than by an export name. A reference this map does not
    /// carry reads an output no stack of the account and Region holds, so it resolves to
    /// nothing — see [`crate::state::stack_outputs`].
    pub stack_outputs: &'a crate::state::stack_outputs::Values,
}

/// Evaluate every output a template declares, in `OutputKey` order (the protocol fixes no
/// order for `Stack$Outputs`).
///
/// One entry per output the stack HAS — an output the template declares under a
/// `Condition` that evaluates false is not one of them ("output values that are
/// conditionally created"), and a condition this module cannot evaluate leaves the output
/// reported rather than dropping it. Whether or not its value could be evaluated does not
/// change that: the output exists because the template declares it, and
/// [`StoredOutput::value`] is `None` where this module cannot compute the value rather
/// than carrying an invented one. The `budget` is the deployment's — shared with
/// [`provision`] — so the work of a whole request is bounded, not just each output's.
pub fn evaluate_outputs(
    template: &Template,
    scope: &Scope<'_>,
    budget: &mut Budget,
) -> Vec<StoredOutput> {
    let mut outputs = Vec::with_capacity(template.outputs.len());
    for declared in &template.outputs {
        if !is_declared_output_reported(declared, scope, budget) {
            continue;
        }
        outputs.push(StoredOutput {
            key: declared.key.clone(),
            value: text(&declared.value, scope, 0, budget),
            description: declared.description.clone(),
            export_name: declared
                .export_name
                .as_ref()
                .and_then(|name| text(name, scope, 0, budget)),
        });
    }
    outputs
}

/// Whether one declared output is an output the stack HAS: unconditional unless the
/// declaration names a `Condition`, and then exactly when that condition evaluates TRUE
/// ("output values that are conditionally created").
///
/// A condition this module cannot evaluate leaves the output reported, the same answer a
/// RESOURCE whose condition cannot be evaluated gets ([`is_created`]): dropping a declaration
/// the template makes would be a worse answer than keeping one a false condition would have
/// excluded. One reader, so what the outputs a deployment publishes and what the cross-stack
/// references it really makes are decided by cannot disagree.
pub(crate) fn is_declared_output_reported(
    declared: &DeclaredOutput,
    scope: &Scope<'_>,
    budget: &mut Budget,
) -> bool {
    declared.condition.as_deref().is_none_or(|condition| {
        condition_holds(condition, scope, 0, budget).unwrap_or(true)
    })
}

/// Every export name a template IMPORTS: the resolved argument of each `Fn::ImportValue`
/// its resources and its outputs name, in the order the template declares them and without
/// repeats.
///
/// This is the stack's half of the cross-stack reference index `ListImports` reports —
/// "the stacks that are importing an exported output value" — so it is computed where the
/// template is deployed, from the document that really deploys, and charged to that
/// deployment's own budget like every other pass over a caller-sized body. An argument
/// that is itself an expression is evaluated, so an import whose name a `Fn::Sub` or a
/// parameter decides is the export name it really resolved to.
///
/// DECLARATION ORDER, because a deployment that cannot resolve an import reports the FIRST
/// one it could not ([`super::StoredStack::unresolved_cross_stack_failure`]), which is the one
/// the template names first — the index the names also feed is keyed by name, so the order
/// is nothing to it.
///
/// Only what the deployment really EVALUATES is walked: a resource a false `Condition`
/// excludes ([`is_created`]) and an output a false one excludes
/// ([`is_declared_output_reported`]) are no part of the deployment, and neither is the branch
/// an `Fn::If` does not select ([`collect_imports`]) — so an import none of them reaches is
/// never resolved, exactly as the document CloudFormation deploys never reaches it.
pub fn imported_export_names(
    template: &Template,
    scope: &Scope<'_>,
    budget: &mut Budget,
) -> Vec<String> {
    let mut found = Vec::new();
    for resource in &template.resources {
        if !is_created(resource, scope, budget) {
            continue;
        }
        collect_imports(&resource.declaration, scope, 0, budget, &mut found);
    }
    for output in &template.outputs {
        if !is_declared_output_reported(output, scope, budget) {
            continue;
        }
        collect_imports(&output.value, scope, 0, budget, &mut found);
        if let Some(export_name) = &output.export_name {
            collect_imports(export_name, scope, 0, budget, &mut found);
        }
    }
    found
}

/// Collect every `Fn::ImportValue` argument inside one declaration, bounded by the
/// deployment's depth limit and its shared budget: ONE pass over the node, whatever the
/// document carries. A name already collected is not collected twice, so the walk answers
/// each imported name once, at the position it was first named.
///
/// "Fn::If returns one value if the specified condition evaluates to true and another value if
/// the specified condition evaluates to false": the value the condition does NOT select is no
/// part of what the deployment evaluates, so this walk descends into the selected branch
/// alone ([`chosen_branch`], the one reader of that choice). A condition this module cannot
/// decide selects no branch, and then both are walked — the same answer every other
/// undecidable condition gets.
pub(crate) fn collect_imports(
    value: &Value,
    scope: &Scope<'_>,
    depth: usize,
    budget: &mut Budget,
    found: &mut Vec<String>,
) {
    if depth > MAX_INTRINSIC_DEPTH || budget.spend(1).is_none() {
        return;
    }
    match value {
        Value::Array(items) => {
            for item in items {
                collect_imports(item, scope, depth + 1, budget, found);
            }
        }
        Value::Object(members) => {
            if let Some(chosen) = selected_branch(members, scope, depth, budget) {
                collect_imports(chosen, scope, depth + 1, budget, found);
                return;
            }
            for (name, argument) in members {
                if name == FN_IMPORT_VALUE {
                    if let Some(export_name) = text(argument, scope, depth + 1, budget) {
                        if !found.contains(&export_name) {
                            found.push(export_name);
                        }
                    }
                }
                collect_imports(argument, scope, depth + 1, budget, found);
            }
        }
        _ => {}
    }
}

/// The branch an `Fn::If` node SELECTS, for a walk that must read only what the deployment
/// evaluates, or `None` for a node that is no `Fn::If` and for one whose condition this
/// module cannot decide — where the caller reads the node as it stands.
fn selected_branch<'a>(
    members: &'a ::serde_json::Map<String, Value>,
    scope: &Scope<'_>,
    depth: usize,
    budget: &mut Budget,
) -> Option<&'a Value> {
    if members.len() != 1 {
        return None;
    }
    let argument = members.get(FN_IF)?;
    chosen_branch(argument, scope, depth + 1, budget)
}

/// Every other stack's output a template READS with an `Fn::GetStackOutput`, as the pair
/// (stack, output key) each reference resolves to, in the order the template declares them
/// and without repeats.
///
/// The reading stack's half of that relation: it is what the deployment resolves against
/// the Region's own table and then KEEPS ([`crate::state::stack_outputs`]), so it is
/// computed where the template is deployed, from the document that really deploys, and
/// charged to that deployment's own budget like every other pass over a caller-sized body.
/// An argument that is itself an expression is evaluated, so a reference whose stack or
/// output key a parameter decides is the pair it really names.
///
/// DECLARATION ORDER, for the reason [`imported_export_names`] is in it: a deployment that
/// cannot resolve one reports the FIRST it could not.
///
/// Only what the deployment really evaluates is walked, for the reason
/// [`imported_export_names`] states: an excluded declaration and the branch an `Fn::If` does
/// not select are no part of the document it deploys.
pub fn stack_output_reads(
    template: &Template,
    scope: &Scope<'_>,
    budget: &mut Budget,
) -> Vec<crate::state::stack_outputs::Reference> {
    let mut found = Vec::new();
    for resource in &template.resources {
        if !is_created(resource, scope, budget) {
            continue;
        }
        collect_stack_output_reads(&resource.declaration, scope, 0, budget, &mut found);
    }
    for output in &template.outputs {
        if !is_declared_output_reported(output, scope, budget) {
            continue;
        }
        collect_stack_output_reads(&output.value, scope, 0, budget, &mut found);
        if let Some(export_name) = &output.export_name {
            collect_stack_output_reads(export_name, scope, 0, budget, &mut found);
        }
    }
    found
}

/// Collect every `Fn::GetStackOutput` reference inside one declaration, bounded by the
/// deployment's depth limit and its shared budget, exactly as [`collect_imports`] is: ONE
/// pass over the node, each reference answered once, at the position it was first named.
pub(super) fn collect_stack_output_reads(
    value: &Value,
    scope: &Scope<'_>,
    depth: usize,
    budget: &mut Budget,
    found: &mut Vec<crate::state::stack_outputs::Reference>,
) {
    if depth > MAX_INTRINSIC_DEPTH || budget.spend(1).is_none() {
        return;
    }
    match value {
        Value::Array(items) => {
            for item in items {
                collect_stack_output_reads(item, scope, depth + 1, budget, found);
            }
        }
        Value::Object(members) => {
            if let Some(chosen) = selected_branch(members, scope, depth, budget) {
                collect_stack_output_reads(chosen, scope, depth + 1, budget, found);
                return;
            }
            for (name, argument) in members {
                if name == crate::state::stack_outputs::FN_GET_STACK_OUTPUT {
                    if let Some(reference) =
                        stack_output_reference(argument, scope, depth + 1, budget)
                    {
                        if !found.contains(&reference) {
                            found.push(reference);
                        }
                    }
                }
                collect_stack_output_reads(argument, scope, depth + 1, budget, found);
            }
        }
        _ => {}
    }
}

/// The stack and the output one `Fn::GetStackOutput` argument names, in either spelling the
/// function's two arguments take: the NAMED members
/// (`{"StackName": <stack>, "OutputName": <output>}`) or the POSITIONAL pair
/// (`[<stack>, <output>]`), the stack first, as every other two-argument value function
/// spells its arguments. Each argument is evaluated the way every other function's are, so
/// one spelled by an expression names what it resolves to.
///
/// `None` for an argument that is neither — which names no stack and no output, so it is no
/// reference at all, the same answer every other expression this evaluator cannot read
/// gives.
pub(crate) fn stack_output_reference(
    argument: &Value,
    scope: &Scope<'_>,
    depth: usize,
    budget: &mut Budget,
) -> Option<crate::state::stack_outputs::Reference> {
    let (stack, output) = match argument {
        Value::Object(members) => (
            members.get(crate::state::stack_outputs::STACK_NAME)?,
            members.get(crate::state::stack_outputs::OUTPUT_NAME)?,
        ),
        Value::Array(arguments) => match arguments.as_slice() {
            [stack, output] => (stack, output),
            _ => return None,
        },
        _ => return None,
    };
    let stack = text(stack, scope, depth + 1, budget)?;
    let output = text(output, scope, depth + 1, budget)?;
    Some(crate::state::stack_outputs::Reference::new(stack, output))
}

/// An evaluated expression: CloudFormation's intrinsic functions produce either a string
/// or a list of strings (`Fn::Split`, `Fn::GetAZs`), and the list form is only ever
/// consumed by another function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Resolved {
    Text(String),
    List(Vec<String>),
}

/// Evaluate an expression to the text CloudFormation substitutes for it, or `None` when
/// this module cannot evaluate it — or when the deployment's work budget is spent.
pub(crate) fn text(
    value: &Value,
    scope: &Scope<'_>,
    depth: usize,
    budget: &mut Budget,
) -> Option<String> {
    match evaluate(value, scope, depth, budget)? {
        Resolved::Text(text) => Some(text),
        // A list is not a value an output or a name can carry.
        Resolved::List(_) => None,
    }
}

/// Evaluate one expression.
pub(crate) fn evaluate(
    value: &Value,
    scope: &Scope<'_>,
    depth: usize,
    budget: &mut Budget,
) -> Option<Resolved> {
    if depth > MAX_INTRINSIC_DEPTH {
        return None;
    }
    // One unit for visiting this node, before anything it might cost: this is what makes
    // the TOTAL work of a deployment finite however the template composes its functions.
    budget.spend(1)?;
    match value {
        Value::Null => None,
        Value::String(_) | Value::Number(_) | Value::Bool(_) => scalar_text(value)
            .map(Resolved::Text)
            .and_then(|resolved| bounded(resolved, budget)),
        Value::Array(items) => {
            if items.len() > MAX_RESOLVED_LIST_LEN {
                return None;
            }
            let mut resolved = Vec::with_capacity(items.len());
            for item in items {
                resolved.push(text(item, scope, depth + 1, budget)?);
            }
            bounded(Resolved::List(resolved), budget)
        }
        Value::Object(members) => {
            // An intrinsic function is an object with exactly one member, whose name is
            // the function's.
            let mut entries = members.iter();
            let (name, argument) = entries.next()?;
            if entries.next().is_some() {
                return None;
            }
            intrinsic(name, argument, scope, depth, budget)
                .and_then(|resolved| bounded(resolved, budget))
        }
    }
}

/// Refuse an evaluated value past [`MAX_RESOLVED_TEXT_BYTES`], and charge the deployment's
/// budget for the bytes it carries, so no composition of functions grows one — or copies
/// one — without limit.
pub(crate) fn bounded(resolved: Resolved, budget: &mut Budget) -> Option<Resolved> {
    let size = match &resolved {
        Resolved::Text(text) => text.len(),
        Resolved::List(items) => items.iter().map(String::len).sum(),
    };
    budget.spend_text(size)?;
    (size <= MAX_RESOLVED_TEXT_BYTES).then_some(resolved)
}
