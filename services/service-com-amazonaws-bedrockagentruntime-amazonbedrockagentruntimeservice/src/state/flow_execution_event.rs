// SPDX-License-Identifier: CC0-1.0

//! The EVENTS of one flow execution: what happened during the run a start really made, which
//! is what `ListFlowExecutionEvents` reports.
//!
//! An event is never composed for this listing: it is read back from the trace the run left
//! on the execution ([`super::flow_invocation::FlowRunTrace`]), so every node name, field
//! name, declared type and expression an event carries is one the stored flow declares, and
//! every document one carries is the one the start was given.
//!
//! ## Which events a listing selects
//!
//! `eventType` picks the PLANE the events belong to ([`EventPlane`]): the flow's own input
//! and output, or the inputs and outputs of the nodes it ran. The two planes report the same
//! run from the two sides the model declares for it, so neither ever carries the other's
//! events.
//!
//! ## When an event occurred
//!
//! An event is reported only once it HAS occurred:
//!
//! * what the start did — the flow receiving its input, and the input node handing that
//!   document on — carries the instant the execution started, so it is reported from the
//!   moment it exists;
//! * what the END of the run did — an output of the flow, a node receiving the value, the
//!   failure of a node or of the flow — carries the instant the execution ended, and is
//!   reported only once the execution really has ended (`super::flow_execution`: the status
//!   the clock owes is materialised before any read answers). Nothing is reported for work
//!   the run has not finished doing.
//!
//! So the events of one execution are only ever APPENDED to as its run progresses, which is
//! what lets a cursor into them stay valid across pages.
//!
//! An execution that was stopped reports nothing past its start: its run was aborted before
//! it delivered anything, so there is no output and no failure of it to report.

use ::aws_smithy_types::DateTime;

use crate::ops::types::{
    FlowExecutionContent, FlowExecutionEvent, FlowExecutionInputEvent, FlowExecutionOutputEvent,
    FlowFailureEvent, FlowInputField, FlowOutputField, NodeExecutionContent, NodeFailureEvent,
    NodeInputEvent, NodeInputField, NodeInputSource, NodeOutputEvent, NodeOutputField,
    NodeOutputNext,
};

use super::flow_execution::{FlowExecution, FlowExecutionStatus};
use super::flow_graph::OUTPUT_NODE;
use super::flow_invocation::{FlowRunStep, FlowRunTrace};

/// The most events one page of a listing carries.
///
/// The modelled `FlowExecutionEvents` list is `@length(max: 10)`
/// (`smithy_query(query="operation",operation="ListFlowExecutionEvents")`), so a page cannot
/// hand back more than ten however large a `maxResults` asks for; a listing with more to give
/// hands out a cursor instead. It is also the page size a request that names none takes.
pub const MAX_EVENTS_PER_PAGE: usize = 10;

/// Which side of the run a listing asks for, as the modelled `FlowExecutionEventType`
/// declares it (`smithy_query(query="shape",shape="FlowExecutionEventType")` -> Node, Flow).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventPlane {
    /// The flow's own input and output, and a failure of the flow.
    Flow,
    /// The inputs and outputs of the nodes the run went through, and a failure of one.
    Node,
}

impl EventPlane {
    /// The plane an `eventType` names, or `None` for a value the enum does not declare.
    pub fn from_wire(value: &str) -> Option<Self> {
        match value {
            "Flow" => Some(Self::Flow),
            "Node" => Some(Self::Node),
            _ => None,
        }
    }

    /// The value this plane is named by, which is what a pagination cursor is scoped to: a
    /// cursor into one plane's events means nothing in the other's.
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Flow => "Flow",
            Self::Node => "Node",
        }
    }
}

/// The `NodeErrorCode` a node whose work nothing in this emulator performs earns.
///
/// The failure is the DEPENDENCY's: the model, function or other worker the node's kind
/// delegates to is what did not answer, not the request (`smithy_query(query="shape",
/// shape="NodeErrorCode")` -> VALIDATION, DEPENDENCY_FAILED, BAD_GATEWAY, INTERNAL_SERVER).
/// It is the class `StartFlowExecution` refuses an unreachable input node with, too.
const NODE_DEPENDENCY_FAILED: &str = "DEPENDENCY_FAILED";

/// The code a run whose failure is one of its DEPENDENCIES' reports for the FLOW: the node
/// that did not produce a value, or the input parameters the run was to start from that did
/// not resolve. AWS states it in this same class on both sides of the run, so the flow-level
/// and the node-level failure of one run carry the same code ([`NODE_DEPENDENCY_FAILED`]).
const FLOW_DEPENDENCY_FAILED: &str = NODE_DEPENDENCY_FAILED;

/// The code a run that failed on the flow's own wiring earns: no node of it ran at all and the
/// input it was entered with resolved, so what is invalid is the flow itself rather than any
/// node of it or anything the run depended on
/// (`smithy_query(query="shape",shape="FlowErrorCode")` -> VALIDATION, INTERNAL_SERVER,
/// NODE_EXECUTION_FAILED).
const FLOW_VALIDATION: &str = "VALIDATION";

/// The message the FLOW-level failure of a run that failed at a node states.
///
/// Fixed text for this class, as AWS words it, with the node the run failed at as its one
/// variable part: the flow's own account of the failure names WHICH node did not produce a
/// value, and what went wrong inside that node is the node-level failure's to state.
pub fn node_execution_failed_message(node_name: &str) -> String {
    format!("Node {node_name} execution failed")
}

/// The message the FLOW-level failure of a run that never got past the flow's own INPUT
/// states: the document it was entered with is not of the type the input node declares for the
/// output it entered on, so the parameters the run was to start from did not resolve and no
/// node of the flow ran.
///
/// Fixed text for this class, as AWS words it: the whole sentence is the message, with nothing
/// of the document, the node or the types interpolated into it — which of them did not match
/// is what the error of the RUN states (`super::flow_graph::mistyped_node_output_message`).
pub fn input_resolution_failed_message() -> String {
    "Error resolving flow input parameters".to_string()
}

/// The events of `execution` on `plane`, in the order they occurred.
///
/// Derived, so two readers of the same execution read the same events in the same order, and
/// an execution whose run has since finished reports the events of that ending as well.
pub fn events_of(execution: &FlowExecution, plane: EventPlane) -> Vec<FlowExecutionEvent> {
    match plane {
        EventPlane::Flow => flow_events(execution),
        EventPlane::Node => node_events(execution),
    }
}

/// The flow-level events: the input the flow was entered with, and what the flow itself came
/// to.
fn flow_events(execution: &FlowExecution) -> Vec<FlowExecutionEvent> {
    let trace = &execution.trace;
    let mut events = Vec::new();
    // The field the flow's input arrived as is the one the flow's own input schema names; a
    // definition that names none names no field for this event, and `fields` is modelled
    // `@length(min: 1)`, so there is no event to report rather than one with a field the
    // flow does not declare.
    if let Some(name) = trace.input_field.clone() {
        events.push(FlowExecutionEvent::flowInputEvent(FlowExecutionInputEvent {
            node_name: trace.input_node.clone(),
            timestamp: execution.started_at,
            fields: vec![FlowInputField {
                name,
                content: FlowExecutionContent::Document(trace.document.clone()),
            }],
        }));
    }
    let Some(ended) = ended_at(execution) else {
        return events;
    };
    match execution.status {
        // Every value the run delivered left the flow at an output node, in the field that
        // node's definition declares it arrived in.
        FlowExecutionStatus::Succeeded => {
            for step in trace.steps.iter().filter(|step| step.node_type == OUTPUT_NODE) {
                for field in &step.inputs {
                    events.push(FlowExecutionEvent::flowOutputEvent(
                        FlowExecutionOutputEvent {
                            node_name: step.node_name.clone(),
                            timestamp: ended,
                            fields: vec![FlowOutputField {
                                name: field.name.clone(),
                                content: FlowExecutionContent::Document(field.document.clone()),
                            }],
                        },
                    ));
                }
            }
        }
        FlowExecutionStatus::Failed => {
            if let Some(message) = flow_failure_message(execution) {
                events.push(FlowExecutionEvent::flowFailureEvent(FlowFailureEvent {
                    timestamp: ended,
                    error_code: flow_error_code(trace).to_string(),
                    error_message: message,
                }));
            }
        }
        // A run that was stopped, and one this emulator mints no status for, produced
        // nothing past its start: see the module docs.
        _ => {}
    }
    events
}

/// The node-level events: what the input node handed on, what each node the run went through
/// received and produced, and the failure of a node whose run did not come to a value.
fn node_events(execution: &FlowExecution) -> Vec<FlowExecutionEvent> {
    let trace = &execution.trace;
    let mut events = Vec::new();
    // The first step is the input node's, which the START did: it is reported from the moment
    // the execution exists, with the instant it started.
    if let Some(step) = trace.steps.first() {
        events.extend(outputs_of(step, execution.started_at));
    }
    let Some(ended) = ended_at(execution) else {
        return events;
    };
    // Every node the run reached after the input node, in the order it ran them: what
    // arrived, then what left.
    for step in trace.steps.iter().skip(1) {
        events.extend(inputs_of(step, ended));
        events.extend(outputs_of(step, ended));
    }
    if execution.status == FlowExecutionStatus::Failed {
        // Reported for the node the failure IS about: a run that failed on the flow's own
        // wiring, or on the document it was entered with, ran no node that failed.
        if let (Some(node_name), Some(message)) =
            (trace.failed_node.clone(), execution.failure.clone())
        {
            events.push(FlowExecutionEvent::nodeFailureEvent(NodeFailureEvent {
                node_name,
                timestamp: ended,
                error_code: NODE_DEPENDENCY_FAILED.to_string(),
                error_message: message,
            }));
        }
    }
    events
}

/// The `nodeInputEvent` of one step: the fields that arrived at the node, with the source,
/// the expression and the declared type the stored flow gives each one.
///
/// `fields` is modelled `@length(min: 1)`, so a step nothing arrived at reports no event
/// rather than one with no field.
fn inputs_of(step: &FlowRunStep, timestamp: DateTime) -> Option<FlowExecutionEvent> {
    if step.inputs.is_empty() {
        return None;
    }
    Some(FlowExecutionEvent::nodeInputEvent(NodeInputEvent {
        node_name: step.node_name.clone(),
        timestamp,
        fields: step
            .inputs
            .iter()
            .map(|field| NodeInputField {
                name: field.name.clone(),
                content: NodeExecutionContent::Document(field.document.clone()),
                source: Some(NodeInputSource {
                    node_name: field.source_node.clone(),
                    output_field_name: field.source_output.clone(),
                    expression: field.expression.clone(),
                }),
                r#type: field.r#type.clone(),
                category: field.category.clone(),
                // The execution path a node nested inside an iterator or a loop runs on:
                // nothing this emulator runs nests one, so no run has a chain to report.
                execution_chain: None,
            })
            .collect(),
    }))
}

/// The `nodeOutputEvent` of one step: the fields the node produced, and where each one goes
/// next.
fn outputs_of(step: &FlowRunStep, timestamp: DateTime) -> Option<FlowExecutionEvent> {
    if step.outputs.is_empty() {
        return None;
    }
    Some(FlowExecutionEvent::nodeOutputEvent(NodeOutputEvent {
        node_name: step.node_name.clone(),
        timestamp,
        fields: step
            .outputs
            .iter()
            .map(|field| NodeOutputField {
                name: field.name.clone(),
                content: NodeExecutionContent::Document(field.document.clone()),
                next: next_of(&field.next),
                r#type: field.r#type.clone(),
            })
            .collect(),
    }))
}

/// The instant the run ENDED, for an execution that has ended.
///
/// `None` while it is still running, which is what keeps the events of an ending out of a
/// listing until that ending has happened.
fn ended_at(execution: &FlowExecution) -> Option<DateTime> {
    execution
        .ended_at
        .filter(|_| execution.status.is_terminal())
}

/// Where one output of a node goes next: one entry per connection the flow carries it along,
/// with the input of the target it arrives at.
fn next_of(next: &[(String, String)]) -> Option<Vec<NodeOutputNext>> {
    let next: Vec<NodeOutputNext> = next
        .iter()
        .map(|(node_name, input_field_name)| NodeOutputNext {
            node_name: node_name.clone(),
            input_field_name: input_field_name.clone(),
        })
        .collect();
    (!next.is_empty()).then_some(next)
}

/// The code a failed run earns at the FLOW level: the one a failure of something the run
/// DEPENDED on carries — a node that did not produce a value, or input parameters that did not
/// resolve — else the one a run that failed on the flow's own wiring carries.
fn flow_error_code(trace: &FlowRunTrace) -> &'static str {
    if trace.failed_node.is_some() || trace.unresolved_input {
        FLOW_DEPENDENCY_FAILED
    } else {
        FLOW_VALIDATION
    }
}

/// What the FLOW-level failure of a failed run states: for a run that failed at a node, that
/// the node's execution failed ([`node_execution_failed_message`]); for one that never got
/// past the flow's own input, that those parameters did not resolve
/// ([`input_resolution_failed_message`]); and for one that failed on the flow's own wiring,
/// the sentence the run itself came to — which is what the read of the execution reports as
/// the error of its run in every case.
fn flow_failure_message(execution: &FlowExecution) -> Option<String> {
    if let Some(node_name) = execution.trace.failed_node.as_deref() {
        return Some(node_execution_failed_message(node_name));
    }
    if execution.trace.unresolved_input {
        return Some(input_resolution_failed_message());
    }
    execution.failure.clone()
}
