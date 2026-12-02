// SPDX-License-Identifier: CC0-1.0

//! The tools a gateway target backed by a BUILT-IN CONNECTOR contributes to its gateway's
//! MCP surface, and the AWS call a `tools/call` on one of them makes.
//!
//! # Where the tools come from
//!
//! Such a target names a connector and what of it to expose:
//! `ConnectorTargetConfiguration` is `source` (the `connectorId`, "the identifier for the
//! connector integration", and an optional `version`) + `enabled` ("a list of tool names to
//! enable from this connector. If absent, all tools provided by the connector are enabled")
//! + `configurations`, "a list of per-tool configurations for the connector", each naming
//! "the tool or operation name" with the `parameterValues` to "set as fixed or default
//! values when provisioning this tool", an agent-facing `description` override and
//! `parameterOverrides`, "parameters to expose to the agent at runtime, with optional
//! description overrides".
//!
//! A connector is a PRE-BUILT integration with one AWS service, so the tools it provides are
//! that service's own operations, and the tools of such a target are the ones its
//! configuration selects, each listed under `<targetName>___<OperationName>`
//! ([`crate::state::qualified_tool_name`]):
//!
//! * `enabled`, where it names any, is the selection — the member AWS documents as exactly
//!   that;
//! * otherwise the operations `configurations` PROVISIONS are, for a configuration that
//!   provisions any: what a per-tool configuration carries is what that tool is
//!   "provisioned" with, and the recorded surface of such a target is one tool per
//!   CONFIGURED operation;
//! * otherwise every operation the connector provides, which is what the documented default
//!   of `enabled` leaves.
//!
//! A name outside the connector's own operation set selects nothing, and a `connectorId`
//! naming no connector this emulator carries contributes no tool at all: nothing is listed
//! that a call could not reach.
//!
//! A tool's `inputSchema` is the AGENT-SUPPLIED members of its operation ([`Member`]), typed
//! and constrained as that operation's own model declares them, MINUS every member the
//! target's configuration pins a value for: a pinned value is the target's, not the agent's,
//! so it is not a property a call may carry. Its `description` is the one the configuration
//! states for that tool, and absent for a tool the configuration describes nowhere: MCP
//! leaves a tool's description optional and nothing is invented for one.
//!
//! Nothing of this is stored on the target: the tools are projected from the configuration
//! `CreateGatewayTarget` persisted whenever the gateway is asked, so an update that rewrites
//! the enabled set or a pin is reflected by the next `tools/list`. The projection is a READ:
//! it writes nothing here and nothing in the connected service.
//!
//! # What a call of one of them does
//!
//! A `tools/call` on such a tool is THAT OPERATION OF THAT SERVICE, called over the
//! in-process transport into this same emulator ([`invoke`]): the connected service's own
//! wire protocol, with the operation named the way that protocol names it, and a request
//! body carrying the members the tool advertises and the values the configuration pins.
//!
//! The PIN WINS: a member the configuration fixes is sent as the configuration fixed it, and
//! an argument naming a member the tool does not advertise is not sent at all — so an agent
//! cannot steer a call away from the resource its target pinned.
//!
//! It is made AS THE GATEWAY'S ROLE, through the one in-process caller every call a gateway
//! makes on a target's behalf goes out by ([`super::role_signed_call`]): which resources the
//! call may reach is the CALLED service's own authorization decision, and its answer —
//! refusal included — is what the tool reports.

use ::aws_smithy_types::{Document, Number};
use ::serde_json::{json, Map, Value};
use ::smithy_server_runtime::OperationContext;

use crate::ops::types::ConnectorTargetConfiguration;

/// The media type an `awsJson1_0` request body travels under.
const AWS_JSON_1_0_CONTENT_TYPE: &str = "application/x-amz-json-1.0";

/// The header an `awsJson` protocol names the called operation in.
const TARGET_HEADER: &str = "x-amz-target";

/// The JSON Schema types a connector tool's properties carry, each the schema form of the
/// modelled member's own type.
const STRING_SCHEMA_TYPE: &str = "string";
/// See [`STRING_SCHEMA_TYPE`].
const INTEGER_SCHEMA_TYPE: &str = "integer";
/// See [`STRING_SCHEMA_TYPE`].
const BOOLEAN_SCHEMA_TYPE: &str = "boolean";

/// The JSON Schema type a tool's `inputSchema` is: an object of its properties.
const OBJECT_SCHEMA_TYPE: &str = "object";

/// How deep a pinned value is read out of the stored document. `parameterValues` is a
/// free-form `Document` arriving as the JSON body of `CreateGatewayTarget`, whose own parser
/// bounds nesting well below this; the bound is here so this walk stays total whatever a
/// target holds.
const MAX_PINNED_DEPTH: usize = 32;

/// One member of a connector operation an agent supplies.
#[derive(Debug)]
struct Member {
    /// The member's name, as the operation's model declares it, which is both the property
    /// a call carries it in and the member the request body sends it as.
    name: &'static str,
    /// The JSON Schema type of the member's own modelled type.
    schema_type: &'static str,
    /// Whether the operation declares the member `@required`, which is what the tool's
    /// `inputSchema` requires of a call.
    required: bool,
    /// The values the member's modelled type admits, for a member whose target is an enum;
    /// empty for every other member.
    values: &'static [&'static str],
}

/// One operation a connector provides as a tool.
#[derive(Debug)]
struct Operation {
    /// The operation's own shape name, which is the tool's name and the name the called
    /// service's protocol addresses it by.
    name: &'static str,
    /// The members an agent supplies, in the order the operation's model declares them.
    members: &'static [Member],
}

/// One built-in connector: the service it integrates, and how that service is called.
#[derive(Debug)]
struct Connector {
    /// The `connectorId` a target names this connector by.
    id: &'static str,
    /// The connected service's SigV4 signing name, which is what routes a call of it inside
    /// this emulator and what its request is signed under.
    signing_name: &'static str,
    /// The prefix the connected service's `awsJson` protocol names an operation under in
    /// [`TARGET_HEADER`].
    target_prefix: &'static str,
    /// The operations it provides as tools, in the order they are listed.
    operations: &'static [Operation],
}

/// A `string` member of an operation.
const fn text(name: &'static str, required: bool) -> Member {
    Member {
        name,
        schema_type: STRING_SCHEMA_TYPE,
        required,
        values: &[],
    }
}

/// An `integer` member of an operation.
const fn integer(name: &'static str) -> Member {
    Member {
        name,
        schema_type: INTEGER_SCHEMA_TYPE,
        required: false,
        values: &[],
    }
}

/// A `boolean` member of an operation.
const fn flag(name: &'static str) -> Member {
    Member {
        name,
        schema_type: BOOLEAN_SCHEMA_TYPE,
        required: false,
        values: &[],
    }
}

/// An enum member of an operation, with the values its target admits.
const fn choice(name: &'static str, values: &'static [&'static str]) -> Member {
    Member {
        name,
        schema_type: STRING_SCHEMA_TYPE,
        required: false,
        values,
    }
}

/// `ExecutionStatus`'s full value list
/// (`smithy_query shape=ExecutionStatus` on the Step Functions model).
const EXECUTION_STATUS: &[&str] = &[
    "RUNNING",
    "SUCCEEDED",
    "FAILED",
    "TIMED_OUT",
    "ABORTED",
    "PENDING_REDRIVE",
];

/// `IncludedData`'s full value list (`smithy_query shape=IncludedData`).
const INCLUDED_DATA: &[&str] = &["ALL_DATA", "METADATA_ONLY"];

/// `ExecutionRedriveFilter`'s full value list
/// (`smithy_query shape=ExecutionRedriveFilter`).
const EXECUTION_REDRIVE_FILTER: &[&str] = &["REDRIVEN", "NOT_REDRIVEN"];

/// The operations the Step Functions connector provides as tools, and the members an agent
/// supplies for each.
///
/// Every member, its type, its requirement and its value list are the operation's own
/// (`smithy_query query=operation
/// operation="StartExecution,StartSyncExecution,StopExecution,DescribeExecution,DescribeStateMachine,GetExecutionHistory,ListExecutions,SendTaskSuccess,SendTaskFailure,SendTaskHeartbeat"`
/// on the Step Functions model). What is left out is what AWS's own caller supplies rather
/// than the agent: the `traceHeader` a caller propagates its trace in, and the execution
/// `name` a caller chooses — the recorded connector tool for a pinned `StartExecution`
/// advertises the execution's DATA beside its state machine and nothing else.
const STEP_FUNCTIONS_OPERATIONS: &[Operation] = &[
    Operation {
        name: "DescribeExecution",
        members: &[
            text("executionArn", true),
            choice("includedData", INCLUDED_DATA),
        ],
    },
    Operation {
        name: "DescribeStateMachine",
        members: &[
            text("stateMachineArn", true),
            choice("includedData", INCLUDED_DATA),
        ],
    },
    Operation {
        name: "GetExecutionHistory",
        members: &[
            text("executionArn", true),
            integer("maxResults"),
            flag("reverseOrder"),
            text("nextToken", false),
            flag("includeExecutionData"),
        ],
    },
    Operation {
        name: "ListExecutions",
        members: &[
            text("stateMachineArn", false),
            choice("statusFilter", EXECUTION_STATUS),
            integer("maxResults"),
            text("nextToken", false),
            text("mapRunArn", false),
            choice("redriveFilter", EXECUTION_REDRIVE_FILTER),
        ],
    },
    Operation {
        name: "SendTaskFailure",
        members: &[
            text("taskToken", true),
            text("error", false),
            text("cause", false),
        ],
    },
    Operation {
        name: "SendTaskHeartbeat",
        members: &[text("taskToken", true)],
    },
    Operation {
        name: "SendTaskSuccess",
        members: &[text("taskToken", true), text("output", true)],
    },
    Operation {
        name: "StartExecution",
        members: &[text("stateMachineArn", true), text("input", false)],
    },
    Operation {
        name: "StartSyncExecution",
        members: &[
            text("stateMachineArn", true),
            text("input", false),
            choice("includedData", INCLUDED_DATA),
        ],
    },
    Operation {
        name: "StopExecution",
        members: &[
            text("executionArn", true),
            text("error", false),
            text("cause", false),
        ],
    },
];

/// The built-in connectors this emulator carries, keyed by the `connectorId` a target names
/// one by.
///
/// The Step Functions connector is addressed as that service is: SigV4 signing name and
/// endpoint prefix `states`, `awsJson1_0`, with each operation named
/// `AWSStepFunctions.<OperationName>` in [`TARGET_HEADER`]
/// (`smithy_query query=service_info` on the Step Functions model).
const CONNECTORS: &[Connector] = &[Connector {
    id: "states",
    signing_name: "states",
    target_prefix: "AWSStepFunctions",
    operations: STEP_FUNCTIONS_OPERATIONS,
}];

/// One tool a connector target contributes to its gateway's MCP surface.
#[derive(Debug)]
pub(super) struct ConnectorTool {
    /// `<targetName>___<OperationName>`, the name the gateway reports and a caller calls.
    pub(super) qualified_name: String,
    /// The agent-facing description the target's configuration states for this tool; absent
    /// for one it describes nowhere.
    pub(super) description: Option<String>,
    /// The connector the tool belongs to, which is how its call is addressed.
    connector: &'static Connector,
    /// The operation the tool calls.
    operation: &'static Operation,
    /// The members the tool ADVERTISES: the operation's agent-supplied ones the
    /// configuration neither pins nor hides, each with the description the configuration
    /// states for it.
    advertised: Vec<Advertised>,
    /// The values the configuration fixes for this tool, sent as it fixed them.
    pinned: Map<String, Value>,
}

/// One member a tool advertises as a property of its input.
#[derive(Debug)]
struct Advertised {
    member: &'static Member,
    /// The description the configuration's `parameterOverrides` states for this parameter;
    /// absent for one it describes nowhere.
    description: Option<String>,
}

impl ConnectorTool {
    /// The tool's `inputSchema`: one property per advertised member, typed as the
    /// operation's model types it and carrying the values its type admits, with the
    /// required ones listed in the order the operation declares them.
    pub(super) fn input_schema(&self) -> Value {
        let mut properties = Map::new();
        for advertised in &self.advertised {
            let mut property = Map::new();
            property.insert("type".to_string(), json!(advertised.member.schema_type));
            if !advertised.member.values.is_empty() {
                property.insert("enum".to_string(), json!(advertised.member.values));
            }
            if let Some(description) = &advertised.description {
                property.insert("description".to_string(), json!(description));
            }
            properties.insert(
                advertised.member.name.to_string(),
                Value::Object(property),
            );
        }
        let required: Vec<&str> = self
            .advertised
            .iter()
            .filter(|advertised| advertised.member.required)
            .map(|advertised| advertised.member.name)
            .collect();
        json!({
            "type": OBJECT_SCHEMA_TYPE,
            "properties": Value::Object(properties),
            "required": required,
        })
    }

    /// The members `arguments` leaves out of the ones this tool's schema REQUIRES, in the
    /// order the schema declares them.
    pub(super) fn missing_required(&self, arguments: &Value) -> Vec<String> {
        let carried = arguments.as_object();
        self.advertised
            .iter()
            .filter(|advertised| advertised.member.required)
            .filter(|advertised| {
                carried.is_none_or(|carried| !carried.contains_key(advertised.member.name))
            })
            .map(|advertised| advertised.member.name.to_string())
            .collect()
    }

    /// The call a `tools/call` carrying `arguments` makes: the operation this tool names,
    /// with the advertised members the call carried and then the values the configuration
    /// pins — so a pin is what is sent whatever the call said about it, and a member the
    /// tool does not advertise is not sent at all.
    pub(super) fn call(&self, arguments: &Value) -> ConnectorCall {
        let carried = arguments.as_object();
        let mut body = Map::new();
        for advertised in &self.advertised {
            if let Some(value) = carried.and_then(|carried| carried.get(advertised.member.name)) {
                body.insert(advertised.member.name.to_string(), value.clone());
            }
        }
        for (name, value) in &self.pinned {
            body.insert(name.clone(), value.clone());
        }
        ConnectorCall {
            connector: self.connector,
            operation: self.operation.name,
            body: Value::Object(body),
        }
    }
}

/// The ONE request a `tools/call` on a connector tool makes.
#[derive(Debug, Clone)]
pub(super) struct ConnectorCall {
    /// The connector the call is of, which decides how the request is signed, which service
    /// of this emulator it is therefore routed to, and how its protocol names an operation.
    connector: &'static Connector,
    /// The operation it calls, by the name its own model gives it.
    operation: &'static str,
    /// The request body: the members the call carried and the values the target pins.
    body: Value,
}

impl ConnectorCall {
    /// The service this call is made at, named as AWS names it in a request's credential
    /// scope and in its ARNs — which is the name a report of a failure of it carries.
    pub(super) fn service(&self) -> &'static str {
        self.connector.signing_name
    }

    /// The operation this call is of.
    pub(super) fn operation(&self) -> &'static str {
        self.operation
    }

    /// What [`TARGET_HEADER`] names: the operation, under its protocol's prefix.
    fn target(&self) -> String {
        format!("{}.{}", self.connector.target_prefix, self.operation)
    }
}

/// The tools the target `target_name` contributes, for a target backed by a connector.
///
/// Empty for a configuration naming a connector this emulator does not carry, and for one
/// whose selection names no operation of it.
pub(super) fn projected_tools(
    target_name: &str,
    configuration: &ConnectorTargetConfiguration,
) -> Vec<ConnectorTool> {
    let Some(connector) = CONNECTORS
        .iter()
        .find(|connector| connector.id == configuration.source.connector_id)
    else {
        return Vec::new();
    };
    let configurations = configuration.configurations.as_deref().unwrap_or(&[]);
    let enabled = configuration.enabled.as_deref().unwrap_or(&[]);
    let mut tools = Vec::new();
    for operation in connector.operations {
        if !selects(enabled, configurations, operation.name) {
            continue;
        }
        let configured = configurations
            .iter()
            .find(|configured| configured.name == operation.name);
        let pinned = configured
            .and_then(|configured| configured.parameter_values.as_ref())
            .map(pinned_values)
            .unwrap_or_default();
        let overrides = configured
            .and_then(|configured| configured.parameter_overrides.as_deref())
            .unwrap_or(&[]);
        let advertised = operation
            .members
            .iter()
            .filter(|member| !pinned.contains_key(member.name))
            .filter_map(|member| {
                let overridden = overrides
                    .iter()
                    .find(|over| names_parameter(&over.path, member.name));
                // "Parameters to expose to the agent at runtime": one the configuration
                // states is not visible is not a property of the tool's input.
                if overridden.is_some_and(|over| over.visible == Some(false)) {
                    return None;
                }
                Some(Advertised {
                    member,
                    description: overridden.and_then(|over| over.description.clone()),
                })
            })
            .collect();
        tools.push(ConnectorTool {
            qualified_name: crate::state::qualified_tool_name(target_name, operation.name),
            description: configured.and_then(|configured| configured.description.clone()),
            connector,
            operation,
            advertised,
            pinned,
        });
    }
    tools
}

/// Whether the target's configuration selects the operation `name` of its connector: the
/// `enabled` list where it names any, else the operations `configurations` provisions where
/// it provisions any, else every operation the connector provides.
fn selects(
    enabled: &[String],
    configurations: &[crate::ops::types::ConnectorConfiguration],
    name: &str,
) -> bool {
    if !enabled.is_empty() {
        return enabled.iter().any(|tool| tool == name);
    }
    if !configurations.is_empty() {
        return configurations
            .iter()
            .any(|configured| configured.name == name);
    }
    true
}

/// Whether a `parameterOverrides` path names the top-level member `member`: the member's own
/// name, as the configuration's own tool parameter names it, with the pointer forms a path
/// may be written in stripped.
fn names_parameter(path: &str, member: &str) -> bool {
    let named = path
        .trim_start_matches("$.")
        .trim_start_matches('/')
        .trim_start_matches('.');
    named == member
}

/// The values a tool's configuration pins, as the JSON they are sent as.
///
/// `parameterValues` is a free-form document, so a pin is read as the value it holds; a
/// document that is not an object pins nothing, because a pin is a member of the request.
fn pinned_values(values: &Document) -> Map<String, Value> {
    match pinned_json(values, 0) {
        Value::Object(members) => members,
        _ => Map::new(),
    }
}

/// One stored document as the JSON it is sent as. The walk stops at [`MAX_PINNED_DEPTH`],
/// past which a branch becomes a null, so a deeply nested document cannot grow the stack.
fn pinned_json(document: &Document, depth: usize) -> Value {
    if depth > MAX_PINNED_DEPTH {
        return Value::Null;
    }
    match document {
        Document::Object(members) => Value::Object(
            members
                .iter()
                .map(|(name, member)| (name.clone(), pinned_json(member, depth + 1)))
                .collect(),
        ),
        Document::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| pinned_json(item, depth + 1))
                .collect(),
        ),
        Document::Number(Number::PosInt(value)) => Value::from(*value),
        Document::Number(Number::NegInt(value)) => Value::from(*value),
        Document::Number(Number::Float(value)) => {
            ::serde_json::Number::from_f64(*value).map_or(Value::Null, Value::Number)
        }
        Document::String(value) => Value::String(value.clone()),
        Document::Bool(value) => Value::Bool(*value),
        Document::Null => Value::Null,
    }
}

/// Make the call `call` describes at the connected service, as a session of `role_arn`, and
/// report what that service answered.
pub(super) async fn invoke<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    region: &str,
    role_arn: &str,
    call: &ConnectorCall,
) -> super::role_signed_call::Answer {
    let request = ::http::Request::builder()
        .method("POST")
        .uri(format!(
            "{}/",
            ctx.endpoint().as_str().trim_end_matches('/')
        ))
        .header(::http::header::CONTENT_TYPE, AWS_JSON_1_0_CONTENT_TYPE)
        .header(TARGET_HEADER, call.target())
        .body(call.body.to_string().into_bytes());
    let request = match request {
        Ok(request) => request,
        Err(error) => {
            return super::role_signed_call::Answer::Unreached(format!(
                "the call does not render a request ({error})"
            ))
        }
    };
    super::role_signed_call::send(
        engine,
        ctx,
        call.service(),
        region,
        role_arn,
        request,
        super::role_signed_call::CALL_TIMEOUT,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::ops::types::{ConnectorConfiguration, ConnectorParameterOverride, ConnectorSource};

    /// A connector configuration naming `connector_id`, enabling `enabled` and carrying
    /// `configurations`.
    fn configuration(
        connector_id: &str,
        enabled: Option<Vec<&str>>,
        configurations: Option<Vec<ConnectorConfiguration>>,
    ) -> ConnectorTargetConfiguration {
        ConnectorTargetConfiguration {
            source: ConnectorSource {
                connector_id: connector_id.to_string(),
                version: None,
            },
            enabled: enabled
                .map(|tools| tools.into_iter().map(ToString::to_string).collect()),
            configurations,
        }
    }

    /// One per-tool configuration of `name`, pinning `parameter_values`.
    fn configured(name: &str, parameter_values: Option<Value>) -> ConnectorConfiguration {
        ConnectorConfiguration {
            name: name.to_string(),
            description: None,
            parameter_values: parameter_values.map(|values| document_of(&values)),
            parameter_overrides: None,
        }
    }

    /// One JSON value as the stored document a pin arrives as.
    fn document_of(value: &Value) -> Document {
        match value {
            Value::Null => Document::Null,
            Value::Bool(flag) => Document::Bool(*flag),
            Value::Number(number) => Document::Number(Number::Float(
                number.as_f64().unwrap_or_default(),
            )),
            Value::String(text) => Document::String(text.clone()),
            Value::Array(items) => Document::Array(items.iter().map(document_of).collect()),
            Value::Object(members) => Document::Object(
                members
                    .iter()
                    .map(|(name, member)| (name.clone(), document_of(member)))
                    .collect(),
            ),
        }
    }

    /// The tool names a configuration contributes, in the order they are listed.
    fn names(configuration: &ConnectorTargetConfiguration) -> Vec<String> {
        projected_tools("wf", configuration)
            .into_iter()
            .map(|tool| tool.qualified_name)
            .collect()
    }

    /// RULE: the tools of a connector target are the operations its configuration selects —
    /// `enabled` where it names any, else the operations `configurations` provisions, else
    /// every operation the connector provides — and a name outside the connector's own
    /// operation set selects nothing.
    #[test]
    fn a_connector_target_contributes_the_operations_its_configuration_selects() {
        let every: Vec<String> = STEP_FUNCTIONS_OPERATIONS
            .iter()
            .map(|operation| format!("wf___{}", operation.name))
            .collect();
        // The rows differ along which member states the selection, how many operations it
        // names, and whether the names are ones the connector provides.
        let rows: Vec<(&str, ConnectorTargetConfiguration, Vec<String>)> = vec![
            (
                "neither member, so every operation",
                configuration("states", None, None),
                every.clone(),
            ),
            (
                "an empty enabled list, so every operation",
                configuration("states", Some(Vec::new()), None),
                every.clone(),
            ),
            (
                "one enabled tool",
                configuration("states", Some(vec!["StartExecution"]), None),
                vec!["wf___StartExecution".to_string()],
            ),
            (
                "two enabled tools, listed in the connector's order",
                configuration(
                    "states",
                    Some(vec!["SendTaskSuccess", "StartExecution"]),
                    None,
                ),
                vec![
                    "wf___SendTaskSuccess".to_string(),
                    "wf___StartExecution".to_string(),
                ],
            ),
            (
                "an enabled tool the connector does not provide",
                configuration("states", Some(vec!["UpdateStateMachine"]), None),
                Vec::new(),
            ),
            (
                "the operations the configurations provision",
                configuration(
                    "states",
                    None,
                    Some(vec![
                        configured("StartExecution", None),
                        configured("SendTaskSuccess", None),
                    ]),
                ),
                vec![
                    "wf___SendTaskSuccess".to_string(),
                    "wf___StartExecution".to_string(),
                ],
            ),
            (
                "enabled beside a configuration, where enabled decides",
                configuration(
                    "states",
                    Some(vec!["DescribeExecution"]),
                    Some(vec![configured("StartExecution", None)]),
                ),
                vec!["wf___DescribeExecution".to_string()],
            ),
            (
                "a connector this emulator does not carry",
                configuration("bedrock-knowledge-bases", None, None),
                Vec::new(),
            ),
        ];
        for (case, configuration, expected) in rows {
            let actual = names(&configuration);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a tool's schema is its operation's agent-supplied members, typed and
    /// constrained as the operation declares them, minus the ones the configuration pins;
    /// and a call sends the advertised members it carried plus every pinned value, the pin
    /// winning over an argument naming it.
    #[test]
    fn a_pinned_member_leaves_the_schema_and_is_sent_as_the_configuration_fixed_it() {
        let pinned = configuration(
            "states",
            None,
            Some(vec![configured(
                "StartExecution",
                Some(json!({"stateMachineArn": "arn:aws:states:us-west-2:111122223333:stateMachine:pinned"})),
            )]),
        );
        let tools = projected_tools("wf", &pinned);
        let [tool] = tools.as_slice() else {
            panic!("case \"a pinned StartExecution\": expected one tool, got {tools:?}")
        };
        assert_eq!(
            tool.input_schema(),
            json!({
                "type": "object",
                "properties": {"input": {"type": "string"}},
                "required": [],
            }),
            "case \"a pinned StartExecution\": got {}",
            tool.input_schema()
        );

        // (case, the arguments, the body the call sends)
        let rows: Vec<(&str, Value, Value)> = vec![
            (
                "the advertised member",
                json!({"input": "{}"}),
                json!({
                    "input": "{}",
                    "stateMachineArn":
                        "arn:aws:states:us-west-2:111122223333:stateMachine:pinned",
                }),
            ),
            (
                "no arguments at all, which still carries the pin",
                json!({}),
                json!({
                    "stateMachineArn":
                        "arn:aws:states:us-west-2:111122223333:stateMachine:pinned",
                }),
            ),
            (
                "an argument naming the pinned member, which does not override it",
                json!({"stateMachineArn": "arn:aws:states:us-west-2:111122223333:stateMachine:agent"}),
                json!({
                    "stateMachineArn":
                        "arn:aws:states:us-west-2:111122223333:stateMachine:pinned",
                }),
            ),
            (
                "an argument naming no member of the operation, which is not sent",
                json!({"input": "{}", "nonsense": 1}),
                json!({
                    "input": "{}",
                    "stateMachineArn":
                        "arn:aws:states:us-west-2:111122223333:stateMachine:pinned",
                }),
            ),
        ];
        for (case, arguments, expected) in rows {
            let call = tool.call(&arguments);
            assert_eq!(
                call.body, expected,
                "case {case:?}: expected the body {expected}, got {}",
                call.body
            );
            assert_eq!(
                call.target(),
                "AWSStepFunctions.StartExecution",
                "case {case:?}: expected the operation to be named as its protocol names \
                 it, got {:?}",
                call.target()
            );
        }
    }

    /// RULE: a required member the call leaves out is reported, and an enum member carries
    /// the values its modelled type admits.
    #[test]
    fn a_tool_requires_the_members_its_operation_requires() {
        let tools = projected_tools(
            "wf",
            &configuration(
                "states",
                Some(vec!["SendTaskSuccess", "DescribeExecution", "ListExecutions"]),
                None,
            ),
        );
        let tool = |name: &str| -> &ConnectorTool {
            tools
                .iter()
                .find(|tool| tool.qualified_name == format!("wf___{name}"))
                .unwrap_or_else(|| panic!("expected a {name} tool, got {tools:?}"))
        };
        // (case, the tool, the arguments, the missing required members)
        let rows: Vec<(&str, &str, Value, Vec<&str>)> = vec![
            (
                "both required members carried",
                "SendTaskSuccess",
                json!({"taskToken": "t", "output": "{}"}),
                Vec::new(),
            ),
            (
                "one of two carried",
                "SendTaskSuccess",
                json!({"taskToken": "t"}),
                vec!["output"],
            ),
            (
                "neither carried, reported in the declared order",
                "SendTaskSuccess",
                json!({}),
                vec!["taskToken", "output"],
            ),
            (
                "an operation whose only required member is carried",
                "DescribeExecution",
                json!({"executionArn": "arn"}),
                Vec::new(),
            ),
            (
                "an operation that requires nothing",
                "ListExecutions",
                json!({}),
                Vec::new(),
            ),
        ];
        for (case, name, arguments, expected) in rows {
            let actual = tool(name).missing_required(&arguments);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
        assert_eq!(
            tool("DescribeExecution").input_schema()["required"],
            json!(["executionArn"]),
            "case \"DescribeExecution's required members\": got {}",
            tool("DescribeExecution").input_schema()
        );
        assert_eq!(
            tool("ListExecutions").input_schema()["properties"]["statusFilter"]["enum"],
            json!(EXECUTION_STATUS),
            "case \"an enum member's values\": got {}",
            tool("ListExecutions").input_schema()
        );
    }

    /// RULE: a parameter the configuration states is not visible is no property of the
    /// tool's input, and one it describes carries that description.
    #[test]
    fn a_parameter_override_describes_or_hides_the_member_it_names() {
        let mut configured = configured("ListExecutions", None);
        configured.parameter_overrides = Some(vec![
            ConnectorParameterOverride {
                path: "$.statusFilter".to_string(),
                description: Some("which executions to list".to_string()),
                visible: Some(true),
            },
            ConnectorParameterOverride {
                path: "nextToken".to_string(),
                description: None,
                visible: Some(false),
            },
        ]);
        let tools = projected_tools("wf", &configuration("states", None, Some(vec![configured])));
        let [tool] = tools.as_slice() else {
            panic!("case \"one configured operation\": expected one tool, got {tools:?}")
        };
        let schema = tool.input_schema();
        assert_eq!(
            schema["properties"]["statusFilter"]["description"],
            json!("which executions to list"),
            "case \"a described parameter\": got {schema}"
        );
        assert!(
            schema["properties"].get("nextToken").is_none(),
            "case \"a parameter stated invisible\": expected no property for it, got {schema}"
        );
    }
}
