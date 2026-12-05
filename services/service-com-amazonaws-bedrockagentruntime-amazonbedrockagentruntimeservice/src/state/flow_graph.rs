// SPDX-License-Identifier: CC0-1.0

//! The WALK of a flow's definition: which node ran, what reached it, and what it produced.
//!
//! A flow is a graph of nodes joined by connections, and running one is walking that graph
//! from its input node: a node runs once every value it depends on has arrived, and the value
//! it produces travels on along the connections that leave it. Everything the walk reads is
//! the STORED definition — the node names, the field names, the expression each input
//! projects with, the declared IO types, the conditions a condition node routes on — so a run
//! does what the flow itself says, and nothing a request happened to word.
//!
//! ## What each node kind does here
//!
//! * `Input` hands the invocation's document on, on the output its own definition declares.
//!   The document is TYPE-CHECKED against that output's declared type first: "If the output
//!   doesn't match this type at runtime, a validation error will be thrown"
//!   (`smithy_query(query="shape",shape="FlowNodeOutput")`), so a mistyped document ends the
//!   run before any node of the flow runs.
//! * `Output` is where a value leaves the flow, in the field its own input declares.
//! * `Condition` routes: its conditions are evaluated in DECLARED ORDER against the values
//!   that arrived on its inputs ([`super::flow_condition`]) and the first one that holds is
//!   taken, else the node's fallback condition; the conditional connections carrying that
//!   condition's name are the ones the walk follows, and a node whose only conditional
//!   connections were not taken does not run.
//! * `Iterator` "takes an input that is an array and iteratively sends each item of the array
//!   as an output to the following node. The size of the array is also returned in the output"
//!   (`IteratorFlowNodeConfiguration`), so its `Number`-typed output carries that size and its
//!   other output carries the items, one at a time: every node downstream of it RUNS once per
//!   item ([`perform_iterated`]), and what it produces is the iteration of what those runs
//!   produced.
//! * `Collector` "takes an iteration of inputs and consolidates them into an array in the
//!   output" (`CollectorFlowNodeConfiguration`), in the order the items were iterated.
//! * `LambdaFunction` INVOKES the function its configuration names, through the Lambda this
//!   same emulator serves, and the function's own response is the node's output. Nothing is
//!   synthesised for it: a function that answers with an error fails the node.
//! * `InlineCode` RUNS the program its configuration carries — the one kind of work a node
//!   delegates to nothing outside the flow service — with the values that arrived at it bound
//!   under its own input names, and the value of that program's LAST EXPRESSION is what
//!   travels on ([`super::inline_code`]), type-checked against the output it leaves by exactly
//!   as the flow's input is. Code that raises, or that runs past one of the bounds its run is
//!   held to, produces no value and FAILS the node.
//! * `Prompt` runs its prompt against the model its configuration names. NO LANGUAGE MODEL
//!   RUNS IN THIS EMULATOR, so the completion it produces is the one sentence the Bedrock
//!   Runtime plane of this emulator answers every inference surface with
//!   ([`runtime_state::generation::EMULATED_COMPLETION_FLOOR`], the one place that sentence is
//!   worded), extended with the facts of the call that was really made — never prose
//!   synthesised to look like inference.
//! * every other kind — `KnowledgeBase`, `Lex`, `Agent`, `Retrieval`, `Storage`, `Loop` —
//!   has no worker in this process, so a run that reaches one FAILS at that node
//!   ([`unperformed_node`]) rather than carrying a value nothing computed.
//!
//! ## What a run records
//!
//! One [`FlowRunStep`] per node that ran, in the order they ran: the inputs that arrived with
//! the field names, sources, expressions and declared types the definition gives them, and
//! the outputs produced with where each one goes next. The EVENTS of a persisted execution are
//! read back from those steps (`super::flow_execution_event`), so every event reports a step
//! the run really took.

use std::collections::{BTreeMap, BTreeSet};

use ::aws_smithy_types::Document;
use ::serde_json::Value;

use ::service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::ops::types::{
    FlowConnection, FlowConnectionConfiguration, FlowDefinition, FlowNode, FlowNodeConfiguration,
};
use ::service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::state as runtime_state;

use super::flow_condition;
use super::inline_code;

/// The `FlowNodeType` values of the build-time model, as it spells them
/// (`smithy_query(query="shape",shape="FlowNodeType")` -> Input, Output, KnowledgeBase,
/// Condition, Lex, Prompt, LambdaFunction, Storage, Agent, Retrieval, Iterator, Collector,
/// InlineCode, Loop, LoopInput, LoopController).
pub const INPUT_NODE: &str = "Input";

/// See [`INPUT_NODE`]: the type of a node a value leaves the flow at.
pub const OUTPUT_NODE: &str = "Output";

/// See [`INPUT_NODE`].
const CONDITION_NODE: &str = "Condition";

/// See [`INPUT_NODE`].
const ITERATOR_NODE: &str = "Iterator";

/// See [`INPUT_NODE`].
const COLLECTOR_NODE: &str = "Collector";

/// See [`INPUT_NODE`].
const LAMBDA_NODE: &str = "LambdaFunction";

/// See [`INPUT_NODE`].
const PROMPT_NODE: &str = "Prompt";

/// See [`INPUT_NODE`]: the type of a node whose work is the program its own configuration
/// carries.
const INLINE_CODE_NODE: &str = "InlineCode";

/// The `FlowConnectionType` of a connection that carries a VALUE from one node to the next
/// (`smithy_query(query="shape",shape="FlowConnectionType")` -> Data, Conditional).
const DATA_CONNECTION: &str = "Data";

/// See [`DATA_CONNECTION`]: the type of a connection a condition node takes when one of its
/// conditions holds.
const CONDITIONAL_CONNECTION: &str = "Conditional";

/// The `FlowNodeIODataType` a value is declared with, as the build-time model spells the enum
/// (`smithy_query(query="shape",shape="FlowNodeIODataType")` -> String, Number, Boolean,
/// Object, Array).
const STRING_TYPE: &str = "String";
/// See [`STRING_TYPE`].
const NUMBER_TYPE: &str = "Number";
/// See [`STRING_TYPE`].
const BOOLEAN_TYPE: &str = "Boolean";
/// See [`STRING_TYPE`].
const OBJECT_TYPE: &str = "Object";
/// See [`STRING_TYPE`].
const ARRAY_TYPE: &str = "Array";

/// What a document carrying NOTHING is reported as. It is not a `FlowNodeIODataType` value —
/// the enum declares none for an absent value — so a document that carries nothing is of
/// none of the types a node can declare, and a run entered with one is told so.
const NULL_TYPE: &str = "Null";

/// The name of a condition node's fallback condition — the route taken when no other
/// condition of the node holds. AWS names that condition `default`.
const DEFAULT_CONDITION: &str = "default";

/// The root a node input's expression addresses the arriving data through
/// (`FlowNodeInput$expression`): `$.data` IS the value the connection carried, and anything
/// below it is a member or an element of that value.
const INPUT_EXPRESSION_ROOT: &str = "$.data";

/// The most nodes one walk runs, which bounds the walk whatever the stored definition
/// contains.
///
/// A definition reached the store through `CreateFlow`/`UpdateFlow`, whose modelled
/// `FlowDefinition` admits at most 40 `nodes` and 20 `connections`, and a node downstream of
/// an iterator runs once per item of the array it iterates — so the work of one walk is capped
/// by this count rather than by the request.
const MAX_NODE_RUNS: usize = 200;

/// The most items one iterator node sends downstream, which bounds the fan-out of a run.
const MAX_ITERATED_ITEMS: usize = 100;

/// One value travelling a connection.
#[derive(Debug, Clone)]
enum NodeValue {
    /// One value, which the node that received it runs once for.
    One(Document),
    /// The items an iterator node sends downstream one at a time, in order: a node that
    /// receives them runs once per item, and a collector consolidates them back into an
    /// array.
    Each(Vec<Document>),
}

impl NodeValue {
    /// The value as ONE document, which is what a trace of the step records and what a
    /// collector consolidates: the items of an iterated value travel as the array they are.
    fn as_document(&self) -> Document {
        match self {
            Self::One(document) => document.clone(),
            Self::Each(items) => Document::Array(items.clone()),
        }
    }

    /// The items of an iterated value, or the single value as the one item it is.
    fn items(&self) -> Vec<Document> {
        match self {
            Self::One(document) => vec![document.clone()],
            Self::Each(items) => items.clone(),
        }
    }

    /// Whether this value is iterated, which is what makes the node receiving it run once per
    /// item.
    fn is_each(&self) -> bool {
        matches!(self, Self::Each(_))
    }
}

/// One value a flow invocation delivers: the output node it left the flow at, and the
/// document that reached it.
#[derive(Debug, Clone)]
pub struct FlowOutputValue {
    /// The name of the flow output node the value left the flow at.
    pub node_name: String,
    /// The document that reached that node.
    pub document: Document,
    /// The OUTPUT of the source node the connection carried the value from, and the INPUT of
    /// `node_name` it carried it to, as the connection the walk followed names them
    /// (`FlowDataConnectionConfiguration`). `None` for a connection that carries no such
    /// configuration, which names neither end's field.
    pub carried_by: Option<CarriedBy>,
}

/// The two field names one data connection of a flow names: which output of its source the
/// value left by, and which input of its target it arrived at.
#[derive(Debug, Clone)]
pub struct CarriedBy {
    /// The source node's output the value left by.
    pub source_output: String,
    /// The target node's input the value arrived at.
    pub target_input: String,
}

/// What one walk of a flow's definition did: where the input entered, and one step per node
/// that ran.
#[derive(Debug, Clone)]
pub struct FlowRunTrace {
    /// The flow input node the run's input entered at.
    pub input_node: String,
    /// The field the document entered as: the input node's own declared output, which is what
    /// the flow's input schema names the value that enters there. `None` for an input node
    /// whose definition declares no output, which names no field for it.
    pub input_field: Option<String>,
    /// The declared `FlowNodeIODataType` of [`FlowRunTrace::input_field`], when there is one.
    pub input_field_type: Option<String>,
    /// The document the run entered the flow with.
    pub document: Document,
    /// One entry per node the walk ran, in the order it ran them.
    pub steps: Vec<FlowRunStep>,
    /// The node a failed walk is about: the one whose work this emulator could not perform,
    /// or whose own run failed. `None` when the failure is about the flow's own wiring or the
    /// document it was entered with, so no node of it failed.
    pub failed_node: Option<String>,
    /// Whether the walk failed RESOLVING the flow's own input: the document it was entered
    /// with is not of the type the input node declares for the output it entered on, which is
    /// decided before any node of the flow runs — so such a run reports no node at all, and
    /// its flow-level failure is the one AWS states for input parameters that did not resolve
    /// (`super::flow_execution_event`).
    pub unresolved_input: bool,
}

impl FlowRunTrace {
    /// The step of the node named, for a reader composing the events of one node.
    pub fn step_of(&self, node_name: &str) -> Option<&FlowRunStep> {
        self.steps.iter().find(|step| step.node_name == node_name)
    }
}

/// One node of a run: what arrived, and what it produced.
#[derive(Debug, Clone)]
pub struct FlowRunStep {
    /// The node that ran.
    pub node_name: String,
    /// Its `FlowNodeType`, as the stored definition declares it.
    pub node_type: String,
    /// The inputs that arrived, in the order the flow's connections carried them.
    pub inputs: Vec<FlowRunStepInput>,
    /// The outputs it produced, in the order the node declares them.
    pub outputs: Vec<FlowRunStepOutput>,
}

/// One input that arrived at a node.
#[derive(Debug, Clone)]
pub struct FlowRunStepInput {
    /// The input of the node the value arrived at.
    pub name: String,
    /// The value that arrived, after the input's own expression projected it out of what the
    /// connection carried.
    pub document: Document,
    /// The node the value came from.
    pub source_node: String,
    /// The output of that node the value left by.
    pub source_output: String,
    /// The expression this input projects its value with, as the node declares it.
    pub expression: String,
    /// The declared `FlowNodeIODataType` of this input.
    pub r#type: Option<String>,
    /// The declared `FlowNodeInputCategory` of this input, for one the node puts in a
    /// category.
    pub category: Option<String>,
}

/// One output a node produced.
#[derive(Debug, Clone)]
pub struct FlowRunStepOutput {
    /// The output of the node the value left by.
    pub name: String,
    /// The value that left.
    pub document: Document,
    /// The declared `FlowNodeIODataType` of this output.
    pub r#type: Option<String>,
    /// Where it goes next: the node each connection carries it to, and the input of that node
    /// it arrives at.
    pub next: Vec<(String, String)>,
}

/// Why a walk could not start at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryProblem {
    /// The input the request carries does not address the flow's own input node: the name it
    /// submitted, and the name of the flow's input node where the definition declares one.
    NotTheInputNode {
        submitted: String,
        input_node: Option<String>,
    },
}

/// What one walk came to, and the trace of the steps it took.
///
/// The outcome is the RUN's — the values it delivered, or the sentence saying what failed —
/// because a node this emulator cannot run, a document of the wrong type and a flow whose
/// wiring delivers nothing are all things a run CAME TO rather than refusals of the call that
/// started it; the trace is recorded either way, so the steps a failed run did take are
/// reported too.
#[derive(Debug)]
pub struct Walked {
    pub outcome: Result<Vec<FlowOutputValue>, String>,
    pub trace: FlowRunTrace,
}

/// Run `document` through `definition`, entering at the input node `input_node` on its output
/// `input_output_name` (the `nodeOutputName` the request named, where it named one).
///
/// `ctx` is what the one side effect of a run reaches another service through: a
/// `LambdaFunction` node's invocation is made through the Lambda this emulator serves.
pub async fn walk(
    definition: &FlowDefinition,
    input_node: &str,
    input_output_name: Option<&str>,
    document: &Document,
    ctx: &smithy_server_runtime::OperationContext<'_>,
) -> Result<Walked, EntryProblem> {
    let nodes = definition.nodes.as_deref().unwrap_or_default();
    let connections = definition.connections.as_deref().unwrap_or_default();
    let node_named = |name: &str| nodes.iter().find(|node| node.name == name);
    let flow_input_node = nodes
        .iter()
        .find(|node| node.r#type == INPUT_NODE)
        .map(|node| node.name.clone());
    let Some(entry) = node_named(input_node).filter(|node| node.r#type == INPUT_NODE) else {
        return Err(EntryProblem::NotTheInputNode {
            submitted: input_node.to_string(),
            input_node: flow_input_node,
        });
    };

    // The field the flow's input arrived as, read from the input node's own declared outputs:
    // the one the request named, else the single output such a node declares.
    let declared_outputs = entry.outputs.as_deref().unwrap_or_default();
    let entry_output = input_output_name
        .and_then(|named| declared_outputs.iter().find(|output| output.name == named))
        .or_else(|| declared_outputs.first());
    let mut trace = FlowRunTrace {
        input_node: input_node.to_string(),
        input_field: entry_output.map(|output| output.name.clone()),
        input_field_type: entry_output.map(|output| output.r#type.clone()),
        document: document.clone(),
        steps: Vec::new(),
        failed_node: None,
        unresolved_input: false,
    };

    // "If the output doesn't match this type at runtime, a validation error will be thrown":
    // the document a flow is entered with has to be of the type the input node declares for
    // the output it enters on, and a run that is handed another type ends before any node of
    // the flow runs.
    if let Some(output) = entry_output {
        if let Some(actual) = mismatched_type(&output.r#type, document) {
            trace.unresolved_input = true;
            return Ok(Walked {
                outcome: Err(mistyped_node_output_message(
                    &output.name,
                    input_node,
                    &output.r#type,
                    actual,
                )),
                trace,
            });
        }
    }

    // What each node has produced: the value on each of its outputs, keyed by the node and the
    // output's own name.
    let mut produced: BTreeMap<(String, String), NodeValue> = BTreeMap::new();
    let mut ran: BTreeSet<String> = BTreeSet::new();
    // The conditional connections a condition node's routing has settled: taken, or not.
    let mut routed: BTreeMap<String, bool> = BTreeMap::new();
    let mut delivered: Vec<FlowOutputValue> = Vec::new();

    if let Some(output) = entry_output {
        produced.insert(
            (input_node.to_string(), output.name.clone()),
            NodeValue::One(document.clone()),
        );
    }
    ran.insert(input_node.to_string());
    trace.steps.push(FlowRunStep {
        node_name: input_node.to_string(),
        node_type: entry.r#type.clone(),
        inputs: Vec::new(),
        outputs: entry_output
            .map(|output| FlowRunStepOutput {
                name: output.name.clone(),
                document: document.clone(),
                r#type: Some(output.r#type.clone()),
                next: carried_to(connections, input_node, &output.name),
            })
            .into_iter()
            .collect(),
    });

    // Every node that has become runnable is run, until none is left: a node runs once every
    // value it depends on has arrived and, where conditional connections lead into it, once
    // one of them has been taken. The order is the nodes' own names, so one flow and one
    // document always run the same way round.
    let mut runs = 0;
    loop {
        let mut candidates: Vec<&FlowNode> = nodes
            .iter()
            .filter(|node| !ran.contains(&node.name))
            .filter(|node| is_runnable(node, connections, &produced, &routed))
            .collect();
        candidates.sort_by(|left, right| left.name.cmp(&right.name));
        let Some(node) = candidates.first().copied() else {
            break;
        };
        runs += 1;
        if runs > MAX_NODE_RUNS {
            trace.failed_node = Some(node.name.clone());
            return Ok(Walked {
                outcome: Err(format!(
                    "this flow runs more than the {MAX_NODE_RUNS} nodes one execution of a \
                     flow carries out"
                )),
                trace,
            });
        }
        ran.insert(node.name.clone());

        // What arrived at the node: one entry per data connection leading into it, each value
        // projected by the expression the target input declares for it.
        let mut arrived: Vec<(FlowRunStepInput, NodeValue)> = Vec::new();
        for connection in connections {
            if connection.target != node.name || connection.r#type != DATA_CONNECTION {
                continue;
            }
            let Some(data) = data_configuration(connection) else {
                continue;
            };
            let Some(carried) = produced.get(&(connection.source.clone(), data.0.clone())) else {
                continue;
            };
            let declared = node
                .inputs
                .as_deref()
                .unwrap_or_default()
                .iter()
                .find(|input| input.name == data.1);
            let expression = declared
                .map(|input| input.expression.clone())
                .unwrap_or_else(|| INPUT_EXPRESSION_ROOT.to_string());
            let projected = project(&expression, carried);
            arrived.push((
                FlowRunStepInput {
                    name: data.1.clone(),
                    document: projected.as_document(),
                    source_node: connection.source.clone(),
                    source_output: data.0.clone(),
                    expression,
                    r#type: declared.map(|input| input.r#type.clone()),
                    category: declared.and_then(|input| input.category.clone()),
                },
                projected,
            ));
        }

        let step_inputs: Vec<FlowRunStepInput> =
            arrived.iter().map(|(input, _)| input.clone()).collect();
        // "If the input doesn't match this type at runtime, a validation error will be thrown"
        // (`smithy_query(query="shape",shape="FlowNodeInput")`): what the input's own
        // expression projected has to be of the type the node declares for that input, so a
        // run that would hand a node a value of another type FAILS at that node rather than
        // performing it on a value its definition does not admit. An ITERATED value is checked
        // item by item, because the declared type is the type of each item the node is handed;
        // an input the definition declares no type for is not checked, there being nothing to
        // check it against.
        let mistyped: Option<(String, String, &'static str)> =
            arrived.iter().find_map(|(input, value)| {
                let declared = input.r#type.clone()?;
                let actual = match value {
                    NodeValue::One(document) => mismatched_type(&declared, document),
                    NodeValue::Each(items) => items
                        .iter()
                        .find_map(|item| mismatched_type(&declared, item)),
                }?;
                Some((input.name.clone(), declared, actual))
            });
        if let Some((name, declared, actual)) = mistyped {
            let message = mistyped_node_input_message(&name, &node.name, &declared, actual);
            trace.steps.push(FlowRunStep {
                node_name: node.name.clone(),
                node_type: node.r#type.clone(),
                inputs: step_inputs,
                outputs: Vec::new(),
            });
            trace.failed_node = Some(node.name.clone());
            return Ok(Walked {
                outcome: Err(message),
                trace,
            });
        }
        let values: Vec<(String, NodeValue)> = arrived
            .into_iter()
            .map(|(input, value)| (input.name, value))
            .collect();

        match perform_iterated(node, &values, ctx).await {
            Ok(Performed::Values(outputs)) => {
                let mut step_outputs = Vec::new();
                for (name, value) in outputs {
                    let declared = node
                        .outputs
                        .as_deref()
                        .unwrap_or_default()
                        .iter()
                        .find(|output| output.name == name);
                    step_outputs.push(FlowRunStepOutput {
                        name: name.clone(),
                        document: value.as_document(),
                        r#type: declared.map(|output| output.r#type.clone()),
                        next: carried_to(connections, &node.name, &name),
                    });
                    produced.insert((node.name.clone(), name), value);
                }
                trace.steps.push(FlowRunStep {
                    node_name: node.name.clone(),
                    node_type: node.r#type.clone(),
                    inputs: step_inputs,
                    outputs: step_outputs,
                });
            }
            Ok(Performed::Left(value)) => {
                // An output node: the value leaves the flow here, under the field names the
                // connection that carried it names.
                let carried_by = step_inputs.first().map(|input| CarriedBy {
                    source_output: input.source_output.clone(),
                    target_input: input.name.clone(),
                });
                for item in value.items() {
                    delivered.push(FlowOutputValue {
                        node_name: node.name.clone(),
                        document: item,
                        carried_by: carried_by.clone(),
                    });
                }
                trace.steps.push(FlowRunStep {
                    node_name: node.name.clone(),
                    node_type: node.r#type.clone(),
                    inputs: step_inputs,
                    outputs: Vec::new(),
                });
            }
            Ok(Performed::Routed(taken)) => {
                for connection in connections {
                    if connection.source != node.name || connection.r#type != CONDITIONAL_CONNECTION
                    {
                        continue;
                    }
                    let condition = conditional_configuration(connection);
                    routed.insert(
                        connection.name.clone(),
                        condition.is_some_and(|named| named == taken),
                    );
                }
                trace.steps.push(FlowRunStep {
                    node_name: node.name.clone(),
                    node_type: node.r#type.clone(),
                    inputs: step_inputs,
                    outputs: Vec::new(),
                });
            }
            Err(message) => {
                trace.steps.push(FlowRunStep {
                    node_name: node.name.clone(),
                    node_type: node.r#type.clone(),
                    inputs: step_inputs,
                    outputs: Vec::new(),
                });
                trace.failed_node = Some(node.name.clone());
                return Ok(Walked {
                    outcome: Err(message),
                    trace,
                });
            }
        }
    }

    if delivered.is_empty() {
        return Ok(Walked {
            outcome: Err(format!(
                "the flow's input node {input_node} reaches no node of type {OUTPUT_NODE}, so \
                 the input this invocation carries reaches no output"
            )),
            trace,
        });
    }
    // One order for one flow: an invocation of the same flow always delivers its outputs the
    // same way round.
    delivered.sort_by(|left, right| left.node_name.cmp(&right.node_name));
    Ok(Walked {
        outcome: Ok(delivered),
        trace,
    })
}

/// What performing one node came to.
enum Performed {
    /// The values it produced, by the output each one left on.
    Values(Vec<(String, NodeValue)>),
    /// The value left the flow at this node.
    Left(NodeValue),
    /// The node routed: the name of the condition it took.
    Routed(String),
}

/// Perform one node ONCE PER ITEM of the iteration that reached it, where one did.
///
/// An iterator node sends each item of its array on its own, so every node downstream of one
/// runs once per item and what it produces is the ITERATION of what each of those runs
/// produced — which is what a collector consolidates again. Two kinds are not run per item: a
/// COLLECTOR, whose work IS consuming the whole iteration, and the input node, which takes no
/// input at all. Two more cannot take one: a CONDITION node routes the whole run rather than
/// one item of it, and an ITERATOR iterates an array rather than an iteration, so a run that
/// would hand either of them an iteration fails at that node rather than routing or splitting
/// on a value its kind does not carry.
async fn perform_iterated(
    node: &FlowNode,
    values: &[(String, NodeValue)],
    ctx: &smithy_server_runtime::OperationContext<'_>,
) -> Result<Performed, String> {
    let iterated = values
        .iter()
        .filter_map(|(_, value)| match value {
            NodeValue::Each(items) => Some(items.len()),
            NodeValue::One(_) => None,
        })
        .max();
    let (Some(items), false) = (iterated, node.r#type == COLLECTOR_NODE) else {
        return perform(node, values, ctx).await;
    };
    if node.r#type == CONDITION_NODE || node.r#type == ITERATOR_NODE {
        return Err(format!(
            "the node {} of type {} was handed the items of an iteration, which a node of \
             its kind does not take: collect them before they reach it",
            node.name, node.r#type
        ));
    }
    // One run per item, with each iterated input carrying that item and every other input the
    // one value it arrived with. The node's declared outputs are seeded empty, so a node
    // handed an EMPTY iteration still produces an empty iteration on each of them — which is
    // the empty array a collector downstream consolidates — rather than nothing at all.
    let mut produced: Vec<(String, Vec<Document>)> = declared_outputs(node)
        .into_iter()
        .map(|(name, _)| (name, Vec::new()))
        .collect();
    let mut left: Vec<Document> = Vec::new();
    for index in 0..items {
        let per_item: Vec<(String, NodeValue)> = values
            .iter()
            .map(|(name, value)| {
                let value = match value {
                    NodeValue::Each(items) => NodeValue::One(
                        items.get(index).cloned().unwrap_or(Document::Null),
                    ),
                    NodeValue::One(document) => NodeValue::One(document.clone()),
                };
                (name.clone(), value)
            })
            .collect();
        match perform(node, &per_item, ctx).await? {
            Performed::Values(outputs) => {
                for (name, value) in outputs {
                    match produced.iter_mut().find(|(held, _)| *held == name) {
                        Some((_, carried)) => carried.extend(value.items()),
                        None => produced.push((name, value.items())),
                    }
                }
            }
            Performed::Left(value) => left.extend(value.items()),
            Performed::Routed(_) => {
                return Err(format!(
                    "the node {} routed on one item of an iteration, which decides no route \
                     for the run",
                    node.name
                ))
            }
        }
    }
    if node.r#type == OUTPUT_NODE {
        return Ok(Performed::Left(NodeValue::Each(left)));
    }
    Ok(Performed::Values(
        produced
            .into_iter()
            .map(|(name, items)| (name, NodeValue::Each(items)))
            .collect(),
    ))
}

/// Perform one node of the flow on the values that arrived at it.
///
/// `Err` is the sentence a run that failed AT THIS NODE states.
async fn perform(
    node: &FlowNode,
    values: &[(String, NodeValue)],
    ctx: &smithy_server_runtime::OperationContext<'_>,
) -> Result<Performed, String> {
    match node.r#type.as_str() {
        OUTPUT_NODE => {
            let Some((_, value)) = values.first() else {
                return Err(format!(
                    "the output node {} received no value, so the flow delivers none",
                    node.name
                ));
            };
            Ok(Performed::Left(value.clone()))
        }
        CONDITION_NODE => route(node, values).map(Performed::Routed),
        ITERATOR_NODE => iterate(node, values).map(Performed::Values),
        COLLECTOR_NODE => collect(node, values).map(Performed::Values),
        LAMBDA_NODE => invoke_lambda(node, values, ctx)
            .await
            .map(Performed::Values),
        PROMPT_NODE => prompt(node, values).map(Performed::Values),
        INLINE_CODE_NODE => run_inline_code(node, values).await.map(Performed::Values),
        INPUT_NODE => Ok(Performed::Values(Vec::new())),
        _ => Err(unperformed_node(&node.name, &node.r#type)),
    }
}

/// Which condition of a condition node holds for the values that arrived at it.
///
/// The conditions are evaluated in the order the node declares them and the FIRST that holds
/// is the one taken; a condition carrying no expression, and the node's `default` condition,
/// is the fallback taken when no other holds. An expression that cannot be decided fails the
/// node rather than taking a route the flow did not choose.
fn route(node: &FlowNode, values: &[(String, NodeValue)]) -> Result<String, String> {
    let Some(FlowNodeConfiguration::Condition(configuration)) = node.configuration.as_ref() else {
        return Err(format!(
            "the condition node {} carries no conditions to route on",
            node.name
        ));
    };
    let inputs: Vec<(String, Value)> = values
        .iter()
        .map(|(name, value)| {
            (
                name.clone(),
                runtime_state::document_to_json(&value.as_document()),
            )
        })
        .collect();
    let mut fallback: Option<String> = None;
    for condition in &configuration.conditions {
        let Some(expression) = condition
            .expression
            .as_deref()
            .map(str::trim)
            .filter(|expression| !expression.is_empty())
        else {
            fallback = fallback.or_else(|| Some(condition.name.clone()));
            continue;
        };
        if condition.name == DEFAULT_CONDITION {
            fallback = fallback.or_else(|| Some(condition.name.clone()));
            continue;
        }
        match flow_condition::holds(expression, &inputs) {
            Ok(true) => return Ok(condition.name.clone()),
            Ok(false) => {}
            Err(problem) => {
                return Err(format!(
                    "the condition {} of node {} decides no route: {}",
                    condition.name,
                    node.name,
                    problem.as_detail()
                ))
            }
        }
    }
    fallback.ok_or_else(|| {
        format!(
            "no condition of node {} holds and the node declares no default condition",
            node.name
        )
    })
}

/// The values an iterator node sends on: the items of the array that arrived, and the size of
/// that array.
///
/// Which of its outputs carries which is read from the node's OWN declarations: the output the
/// ITERATION leaves by is the first one the node declares that is not a number
/// ([`value_output`]), since the array's size is the one number such a node reports, and every
/// other `Number`-typed output carries that size.
fn iterate(node: &FlowNode, values: &[(String, NodeValue)]) -> Result<Vec<(String, NodeValue)>, String> {
    let Some((name, value)) = values.first() else {
        return Err(format!(
            "the iterator node {} received no array to iterate",
            node.name
        ));
    };
    let Document::Array(items) = value.as_document() else {
        return Err(format!(
            "the input {name} of the iterator node {} carries no array to iterate",
            node.name
        ));
    };
    if items.len() > MAX_ITERATED_ITEMS {
        return Err(format!(
            "the iterator node {} was handed {} items, more than the {MAX_ITERATED_ITEMS} one \
             iteration of a flow carries",
            node.name,
            items.len()
        ));
    }
    let size = Document::Number(::aws_smithy_types::Number::PosInt(items.len() as u64));
    let outputs = declared_outputs(node);
    let carries_the_value = value_output(&outputs);
    Ok(outputs
        .into_iter()
        .enumerate()
        .map(|(position, (output, data_type))| {
            if position != carries_the_value && data_type.as_deref() == Some(NUMBER_TYPE) {
                (output, NodeValue::One(size.clone()))
            } else {
                (output, NodeValue::Each(items.clone()))
            }
        })
        .collect())
}

/// Which declared output of an iterator or a collector node carries the VALUE rather than the
/// size of the array: the first one whose declared type is not a number, else the first one
/// the node declares — a node every one of whose outputs is a number still carries its value
/// on one of them.
fn value_output(outputs: &[(String, Option<String>)]) -> usize {
    outputs
        .iter()
        .position(|(_, data_type)| data_type.as_deref() != Some(NUMBER_TYPE))
        .unwrap_or_default()
}

/// The value a collector node consolidates: the items that arrived, in the order they were
/// iterated, as the array its output carries.
fn collect(node: &FlowNode, values: &[(String, NodeValue)]) -> Result<Vec<(String, NodeValue)>, String> {
    let Some((_, value)) = values.iter().find(|(_, value)| value.is_each()) else {
        let Some((_, value)) = values.first() else {
            return Err(format!(
                "the collector node {} received no values to consolidate",
                node.name
            ));
        };
        return Ok(consolidated(node, value.items()));
    };
    Ok(consolidated(node, value.items()))
}

/// The outputs of a collector node for `items`: the array itself on the output that carries
/// its value ([`value_output`]), and the size of that array on every other `Number`-typed
/// output the node declares.
fn consolidated(node: &FlowNode, items: Vec<Document>) -> Vec<(String, NodeValue)> {
    let size = Document::Number(::aws_smithy_types::Number::PosInt(items.len() as u64));
    let outputs = declared_outputs(node);
    let carries_the_value = value_output(&outputs);
    outputs
        .into_iter()
        .enumerate()
        .map(|(position, (output, data_type))| {
            if position != carries_the_value && data_type.as_deref() == Some(NUMBER_TYPE) {
                (output, NodeValue::One(size.clone()))
            } else {
                (output, NodeValue::One(Document::Array(items.clone())))
            }
        })
        .collect()
}

/// The outputs a node declares, with each one's declared type.
fn declared_outputs(node: &FlowNode) -> Vec<(String, Option<String>)> {
    node.outputs
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|output| (output.name.clone(), Some(output.r#type.clone())))
        .collect()
}

/// The completion a prompt node produces.
///
/// NO LANGUAGE MODEL RUNS IN THIS EMULATOR: the text is the one sentence the Bedrock Runtime
/// plane answers every inference surface with, extended with the model the prompt was run
/// against and the node that ran it — facts about the call that was really made. Nothing of
/// the prompt's own text is handed back as if a model had rewritten it.
fn prompt(node: &FlowNode, values: &[(String, NodeValue)]) -> Result<Vec<(String, NodeValue)>, String> {
    let Some(FlowNodeConfiguration::Prompt(configuration)) = node.configuration.as_ref() else {
        return Err(format!(
            "the prompt node {} carries no prompt to run",
            node.name
        ));
    };
    use ::service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::ops::types::PromptFlowNodeSourceConfiguration as Source;
    let model = match &configuration.source_configuration {
        Source::Inline(inline) => inline.model_id.clone(),
        Source::Resource(resource) => resource.prompt_arn.clone(),
    };
    let completion = Document::String(format!(
        "{} {model} generated no completion for the prompt node {}, which was run with {} \
         input(s).",
        runtime_state::generation::EMULATED_COMPLETION_FLOOR,
        node.name,
        values.len()
    ));
    let outputs = declared_outputs(node);
    if outputs.is_empty() {
        return Err(format!(
            "the prompt node {} declares no output for its completion to leave on",
            node.name
        ));
    }
    // Every declared output of a prompt node carries the completion the run produced. A node
    // whose input was iterated is RUN once per item ([`perform_iterated`]), so it produces one
    // completion per item without this having to know about the iteration.
    Ok(outputs
        .into_iter()
        .map(|(name, _)| (name, NodeValue::One(completion.clone())))
        .collect())
}

/// Run the program an `InlineCode` node carries and take the value its LAST EXPRESSION came to
/// as the node's output.
///
/// The program is really executed, in the one contained interpreter this workspace holds
/// ([`inline_code`]), with the values that arrived at the node bound under the names its own
/// inputs carry. What it computed is type-checked against each output it leaves by, the same
/// check the document entering the flow is held to, so a node declaring a type its code did
/// not compute fails rather than carrying a value of another type on. Code that raises, or
/// that runs past one of the bounds its run is held to, produces nothing and FAILS the node.
async fn run_inline_code(
    node: &FlowNode,
    values: &[(String, NodeValue)],
) -> Result<Vec<(String, NodeValue)>, String> {
    let Some(FlowNodeConfiguration::inlineCode(configuration)) = node.configuration.as_ref() else {
        return Err(format!(
            "the inline code node {} carries no code to run",
            node.name
        ));
    };
    if configuration.language != inline_code::PYTHON_3 {
        return Err(format!(
            "the inline code node {} is configured for {}, which no interpreter of this \
             process runs",
            node.name, configuration.language
        ));
    }
    let outputs = declared_outputs(node);
    if outputs.is_empty() {
        return Err(format!(
            "the inline code node {} declares no output for the value its code computes to \
             leave on",
            node.name
        ));
    }
    // The values that arrived, under the node's own input names: that is what the code reads
    // them by, so a node whose definition names an input `ticket` has `ticket` bound.
    let bound: Vec<(String, Value)> = values
        .iter()
        .map(|(name, value)| {
            (
                name.clone(),
                runtime_state::document_to_json(&value.as_document()),
            )
        })
        .collect();
    let computed = inline_code::evaluate(&configuration.code, &bound)
        .await
        .map_err(|failure| match failure {
            inline_code::InlineCodeFailure::Ran => code_execution_failed_message(),
            inline_code::InlineCodeFailure::NotRun(detail) => format!(
                "the code of the inline code node {} was not run: {detail}",
                node.name
            ),
        })?;
    let document = runtime_state::json_to_document(&computed);
    for (name, data_type) in &outputs {
        let Some(declared) = data_type.as_deref() else {
            continue;
        };
        if let Some(actual) = mismatched_type(declared, &document) {
            return Err(mistyped_node_output_message(
                name, &node.name, declared, actual,
            ));
        }
    }
    // Every declared output of the node carries the value its code computed. A node whose
    // input was iterated is RUN once per item ([`perform_iterated`]), so it computes one value
    // per item without this having to know about the iteration.
    Ok(outputs
        .into_iter()
        .map(|(name, _)| (name, NodeValue::One(document.clone())))
        .collect())
}

/// The message a run whose node's own CODE came to no value states.
///
/// Fixed text for this class, as AWS words it: the whole sentence is the message and nothing
/// of the code, the node or the exception is interpolated into it. The node the failure is
/// about is named by the FLOW-level failure of the same run
/// ([`super::flow_execution_event::node_execution_failed_message`]), which is where that one
/// variable part belongs.
pub fn code_execution_failed_message() -> String {
    "Code execution failed due to runtime failure.".to_string()
}

/// Invoke the Lambda function a `LambdaFunction` node names, and take its response as the
/// node's output.
///
/// The invocation is a real one, made through the Lambda this emulator serves and signed with
/// the credentials the framework's callback hands over: the function runs its own handler and
/// what it returns is what travels on. A function that answers with an error, or that cannot
/// be invoked at all, FAILS the node — nothing is synthesised for a function that did not
/// answer.
async fn invoke_lambda(
    node: &FlowNode,
    values: &[(String, NodeValue)],
    ctx: &smithy_server_runtime::OperationContext<'_>,
) -> Result<Vec<(String, NodeValue)>, String> {
    let Some(FlowNodeConfiguration::lambdaFunction(configuration)) = node.configuration.as_ref()
    else {
        return Err(format!(
            "the Lambda function node {} names no function to invoke",
            node.name
        ));
    };
    let function = configuration.lambda_arn.clone();
    if function.is_empty() {
        return Err(format!(
            "the Lambda function node {} names no function to invoke",
            node.name
        ));
    }
    let Some(region) = ::service_common::arn::region_of(&function, LAMBDA_ARN_NAMESPACE) else {
        return Err(format!(
            "the Lambda function node {} names {function}, which is not the ARN of a function",
            node.name
        ));
    };
    let event = lambda_event(node, values);
    let payload = ::serde_json::to_vec(&event)
        .map_err(|error| format!("the event for the node {} could not be written: {error}", node.name))?;
    let client = lambda_client(ctx, region);
    let answered = client
        .invoke()
        .function_name(&function)
        // The node waits for what the function returns, so the invocation is the synchronous
        // one: "RequestResponse (default) – Invoke the function synchronously" (`Invoke`).
        .invocation_type(::aws_sdk_lambda::types::InvocationType::RequestResponse)
        .payload(::aws_sdk_lambda::primitives::Blob::new(payload))
        .send()
        .await
        .map_err(|error| {
            format!(
                "the Lambda function {function} the node {} invokes did not answer: {}",
                node.name,
                ::aws_smithy_types::error::display::DisplayErrorContext(&error)
            )
        })?;
    // "FunctionError: if present, indicates that an error occurred during function
    // execution": the function ran and raised, so the node has no value to carry on.
    if let Some(signal) = answered.function_error() {
        return Err(format!(
            "the Lambda function {function} the node {} invokes ended in a function error \
             ({signal})",
            node.name
        ));
    }
    let returned = answered
        .payload()
        .map(|blob| blob.as_ref().to_vec())
        .unwrap_or_default();
    let value: Value = if returned.is_empty() {
        Value::Null
    } else {
        ::serde_json::from_slice(&returned).map_err(|error| {
            format!(
                "the Lambda function {function} the node {} invokes answered with a body that \
                 is not JSON: {error}",
                node.name
            )
        })?
    };
    let document = runtime_state::json_to_document(&value);
    let outputs = declared_outputs(node);
    if outputs.is_empty() {
        return Err(format!(
            "the Lambda function node {} declares no output for the function's response to \
             leave on",
            node.name
        ));
    }
    Ok(outputs
        .into_iter()
        .map(|(name, _)| (name, NodeValue::One(document.clone())))
        .collect())
}

/// The ARN namespace a Lambda function's ARN carries, which is where the Region of the
/// invocation is read from.
const LAMBDA_ARN_NAMESPACE: &str = "lambda";

/// The event a `LambdaFunction` node invokes its function with: the message version, the node
/// that is invoking it with the inputs that arrived, and nothing else — the shape AWS
/// documents for a flow's Lambda node, so a function written for a real flow reads the same
/// event here.
fn lambda_event(node: &FlowNode, values: &[(String, NodeValue)]) -> Value {
    let inputs: Vec<Value> = values
        .iter()
        .map(|(name, value)| {
            let document = value.as_document();
            ::serde_json::json!({
                "name": name,
                "type": declared_input_type(node, name),
                "value": runtime_state::document_to_json(&document),
            })
        })
        .collect();
    ::serde_json::json!({
        "messageVersion": LAMBDA_EVENT_MESSAGE_VERSION,
        "node": {
            "name": node.name,
            "inputs": inputs,
        },
    })
}

/// The `messageVersion` a flow's Lambda node event carries.
const LAMBDA_EVENT_MESSAGE_VERSION: &str = "1.0";

/// The declared type of one input of a node, as the node declares it.
fn declared_input_type(node: &FlowNode, name: &str) -> Option<String> {
    node.inputs
        .as_deref()
        .unwrap_or_default()
        .iter()
        .find(|input| input.name == name)
        .map(|input| input.r#type.clone())
}

/// The Lambda client the invocation is made with.
///
/// The transport is the emulator's own, in process, so the call is served by the Lambda this
/// emulator mounts and no connection is opened; the credentials are the ones the callback
/// hands over, which sign this call and are never reported or logged.
fn lambda_client(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
) -> ::aws_sdk_lambda::Client {
    let callback = ctx.callback();
    let config = ::aws_sdk_lambda::Config::builder()
        .behavior_version(::aws_sdk_lambda::config::BehaviorVersion::latest())
        .http_client(callback.http_client())
        .credentials_provider(callback.aws_credentials_provider())
        .region(::aws_sdk_lambda::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://lambda.{region}.amazonaws.com"))
        // The transport is in-process: there is nothing to retry, time out or watch for a
        // stalled stream, and each of those would need a sleep implementation this client is
        // not given.
        .retry_config(::aws_sdk_lambda::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_lambda::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_lambda::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_lambda::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    ::aws_sdk_lambda::Client::from_conf(config)
}

/// Whether a node can run now: every data connection leading into it has its value, every
/// condition node leading into it has routed, and at least one conditional connection into it
/// was taken where any lead into it at all.
fn is_runnable(
    node: &FlowNode,
    connections: &[FlowConnection],
    produced: &BTreeMap<(String, String), NodeValue>,
    routed: &BTreeMap<String, bool>,
) -> bool {
    let mut has_data = false;
    for connection in connections {
        if connection.target != node.name {
            continue;
        }
        if connection.r#type == DATA_CONNECTION {
            let Some((source_output, _)) = data_configuration(connection) else {
                continue;
            };
            has_data = true;
            if !produced.contains_key(&(connection.source.clone(), source_output)) {
                return false;
            }
        } else if connection.r#type == CONDITIONAL_CONNECTION
            && !routed.contains_key(&connection.name)
        {
            // The condition node this connection leaves has not routed yet, so whether it
            // was taken is not decided.
            return false;
        }
    }
    let conditional: Vec<&FlowConnection> = connections
        .iter()
        .filter(|connection| {
            connection.target == node.name && connection.r#type == CONDITIONAL_CONNECTION
        })
        .collect();
    if !conditional.is_empty()
        && !conditional
            .iter()
            .any(|connection| routed.get(&connection.name) == Some(&true))
    {
        return false;
    }
    // A node nothing leads into at all is not reached by the run: only the input node starts
    // one, and it has already run.
    has_data || !conditional.is_empty()
}

/// The two field names a data connection's configuration carries: the source's output and the
/// target's input.
fn data_configuration(connection: &FlowConnection) -> Option<(String, String)> {
    match connection.configuration.as_ref()? {
        FlowConnectionConfiguration::Data(data) => {
            Some((data.source_output.clone(), data.target_input.clone()))
        }
        FlowConnectionConfiguration::Conditional(_) => None,
    }
}

/// The condition a conditional connection is taken on.
fn conditional_configuration(connection: &FlowConnection) -> Option<&str> {
    match connection.configuration.as_ref()? {
        FlowConnectionConfiguration::Conditional(conditional) => {
            Some(conditional.condition.as_str())
        }
        FlowConnectionConfiguration::Data(_) => None,
    }
}

/// Where one output of one node goes next: the node each data connection out of it carries it
/// to, and the input of that node it arrives at.
fn carried_to(
    connections: &[FlowConnection],
    node_name: &str,
    output_name: &str,
) -> Vec<(String, String)> {
    let mut next: Vec<(String, String)> = connections
        .iter()
        .filter(|connection| {
            connection.source == node_name && connection.r#type == DATA_CONNECTION
        })
        .filter_map(|connection| {
            let (source_output, target_input) = data_configuration(connection)?;
            (source_output == output_name).then(|| (connection.target.clone(), target_input))
        })
        .collect();
    next.sort();
    next
}

/// The value one input of a node receives: what the expression it declares projects out of the
/// value the connection carried.
///
/// `$.data` IS the carried value, and a path below it names a member or an element of it; a
/// path that names no place in the carried value projects nothing, which the input receives as
/// the JSON null that selection came to. An iterated value is projected item by item, so every
/// item reaches the node under the same projection.
fn project(expression: &str, carried: &NodeValue) -> NodeValue {
    match carried {
        NodeValue::One(document) => NodeValue::One(project_document(expression, document)),
        NodeValue::Each(items) => NodeValue::Each(
            items
                .iter()
                .map(|item| project_document(expression, item))
                .collect(),
        ),
    }
}

/// [`project`] for one document.
fn project_document(expression: &str, document: &Document) -> Document {
    let trimmed = expression.trim();
    let Some(rest) = trimmed.strip_prefix(INPUT_EXPRESSION_ROOT) else {
        // An expression that does not address the arriving data names no place in it. The
        // build-time plane refuses such a definition (its `MalformedNodeInputExpression`
        // finding), so no prepared flow carries one.
        return Document::Null;
    };
    if rest.is_empty() {
        return document.clone();
    }
    let value = runtime_state::document_to_json(document);
    // The ONE reference-path evaluation this tree has, which bounds the path before it
    // evaluates it (`service_common::json_reference_path`).
    match ::service_common::json_reference_path::select(&format!("${rest}"), &value) {
        Some(selected) => runtime_state::json_to_document(selected),
        None => Document::Null,
    }
}

/// The `FlowNodeIODataType` a document really is, when it is not the declared type: `None`
/// when the document IS of that type.
///
/// The names are the model's own enum values, and the comparison is the one the flow's input
/// schema states: a document of the declared type passes, and anything else is reported as
/// the type it is.
fn mismatched_type(declared: &str, document: &Document) -> Option<&'static str> {
    let actual = document_type(document);
    (actual != declared).then_some(actual)
}

/// The `FlowNodeIODataType` of a document.
fn document_type(document: &Document) -> &'static str {
    match document {
        Document::String(_) => STRING_TYPE,
        Document::Number(_) => NUMBER_TYPE,
        Document::Bool(_) => BOOLEAN_TYPE,
        Document::Array(_) => ARRAY_TYPE,
        Document::Object(_) => OBJECT_TYPE,
        Document::Null => NULL_TYPE,
    }
}

/// The message a run entered with a document of the wrong type states.
///
/// Fixed text for this class, as AWS words it: the output of the input node the document
/// entered on, the node it entered at, the type that output declares and the type the document
/// really is. The two types are named in upper case, as this class of message spells them.
pub fn mistyped_node_output_message(
    output_name: &str,
    node_name: &str,
    declared: &str,
    actual: &str,
) -> String {
    format!(
        "Expected type for Node Output {output_name} of Node {node_name} to be {}. Actual \
         type is {}.",
        declared.to_uppercase(),
        actual.to_uppercase()
    )
}

/// The message a run that would hand a node's INPUT a value of another type states — the same
/// frame as [`mistyped_node_output_message`], about the input the value arrived at: the input
/// of the node, the node, the type that input declares and the type the value really is.
pub fn mistyped_node_input_message(
    input_name: &str,
    node_name: &str,
    declared: &str,
    actual: &str,
) -> String {
    format!(
        "Expected type for Node Input {input_name} of Node {node_name} to be {}. Actual type \
         is {}.",
        declared.to_uppercase(),
        actual.to_uppercase()
    )
}

/// The sentence a run that reached a node this process performs no work for states: which node
/// it is, and what kind of node it is.
///
/// Such a node delegates to a worker outside the flow — a knowledge base, a Lex bot, an agent,
/// an Amazon S3 location — and this emulator runs none of them, so the run FAILS at that node
/// rather than carrying a value nothing computed. A node whose work is its OWN program is not
/// one of them: inline code is run here ([`run_inline_code`]).
fn unperformed_node(name: &str, node_type: &str) -> String {
    format!("The node {name} of type {node_type} could not be run.")
}
