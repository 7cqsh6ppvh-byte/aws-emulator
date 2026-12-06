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
//! A call is bound to that request only after it is checked against the tool's OWN
//! advertised schema, before anything is called:
//!
//! * a pinned parameter is not a property of the tool's input, so a call that nevertheless
//!   names one is REFUSED ([`ConnectorTool::pinned_parameters_set_by`]) — the pin is the
//!   only control a target has over which resource an agent may reach, so an agent-supplied
//!   value for it is a request the gateway will not perform rather than one it quietly
//!   rewrites;
//! * a value outside what the advertised property admits — another type, a string outside
//!   its enumeration — is refused on the gateway's own schema
//!   ([`ConnectorTool::schema_violations`]), so a bad argument is the caller's own failure
//!   rather than a failure of the service the gateway would have called.
//!
//! What is then sent is the advertised members the call carried, the values the
//! configuration pins, and the connector's own default for a member nothing set
//! ([`Member::connector_default`]) — so an argument naming a member the tool does not
//! advertise is not sent at all, and an agent cannot steer a call away from the resource its
//! target pinned.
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

/// The JSON Schema type a connector tool's properties carry: every member the connector's
/// tools offer is a string one, whether its modelled type is a string or an enum over
/// strings.
const STRING_SCHEMA_TYPE: &str = "string";

/// The JSON Schema type a tool's `inputSchema` is: an object of its properties.
const OBJECT_SCHEMA_TYPE: &str = "object";

/// The remaining JSON Schema type names, which no property of a connector tool is declared
/// with but a call's own argument can BE — what a report of a type it may not carry names it
/// as.
const NUMBER_SCHEMA_TYPE: &str = "number";
/// See [`NUMBER_SCHEMA_TYPE`].
const INTEGER_SCHEMA_TYPE: &str = "integer";
/// See [`NUMBER_SCHEMA_TYPE`].
const BOOLEAN_SCHEMA_TYPE: &str = "boolean";
/// See [`NUMBER_SCHEMA_TYPE`].
const ARRAY_SCHEMA_TYPE: &str = "array";
/// See [`NUMBER_SCHEMA_TYPE`].
const NULL_SCHEMA_TYPE: &str = "null";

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
    /// The value the CONNECTOR sends for this member when neither the call nor the target's
    /// configuration sets one, for a member whose connector default differs from the one the
    /// API itself applies; `None` for every member the connector leaves to the API.
    connector_default: Option<&'static str>,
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
        connector_default: None,
    }
}

/// An enum member of an operation, with the values its target admits.
const fn choice(name: &'static str, values: &'static [&'static str]) -> Member {
    Member {
        name,
        schema_type: STRING_SCHEMA_TYPE,
        required: false,
        values,
        connector_default: None,
    }
}

/// The same member with the value the CONNECTOR sends when nothing sets one, which is not
/// the value the API itself defaults to ([`Member::connector_default`]).
const fn choice_defaulting(
    name: &'static str,
    values: &'static [&'static str],
    connector_default: &'static str,
) -> Member {
    Member {
        name,
        schema_type: STRING_SCHEMA_TYPE,
        required: false,
        values,
        connector_default: Some(connector_default),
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

/// `IncludedData`'s full value list (`smithy_query shape=IncludedData`), and the value this
/// connector sends for it when nothing else does.
///
/// The API's own default is `ALL_DATA` — a read that asks for nothing is given the
/// resource's data — but a CONNECTOR tool defaults to the minimising value: the recorded
/// tool answers the `METADATA_ONLY` projection for a call that names only the resource, and
/// reports the data fields (every one of them `@sensitive` in the model) only for an agent
/// that asked for `ALL_DATA`.
const INCLUDED_DATA: &[&str] = &["ALL_DATA", "METADATA_ONLY"];
const INCLUDED_DATA_CONNECTOR_DEFAULT: &str = "METADATA_ONLY";

/// The operations the Step Functions connector provides as tools, and the members an agent
/// supplies for each.
///
/// Every member, its type, its requirement and its value list are the operation's own
/// (`smithy_query query=operation
/// operation="StartExecution,StartSyncExecution,StopExecution,DescribeExecution,DescribeStateMachine,GetExecutionHistory,ListExecutions,SendTaskSuccess,SendTaskFailure,SendTaskHeartbeat"`
/// on the Step Functions model). What is left out is what a CALLER OF THE API supplies for
/// the mechanics of the call rather than what an agent asks for:
///
/// * the `traceHeader` a caller propagates its own trace in, and the execution `name` a
///   caller chooses — the recorded tool for a pinned `StartExecution` advertises the
///   execution's DATA beside its state machine and nothing else;
/// * the PAGINATION window a caller walks a listing with, `maxResults` and `nextToken`;
/// * the members that scope a call to a resource OTHER than the one the target configured —
///   the `mapRunArn` a listing of a Distributed Map's child executions names, and the
///   `redriveFilter` that only applies to such a listing — so the recorded `ListExecutions`
///   tool of a target pinning the state machine offers the execution STATUS alone;
/// * the ordering and inclusion switches a caller reads a history with, `reverseOrder` and
///   `includeExecutionData`;
/// * the `error` and `cause` that ANNOTATE a stop: the recorded `StopExecution` tool offers
///   the execution it stops and nothing else. A TASK REPLY is the other way round, because
///   there the reason IS what the worker reports, exactly as `output` is for the reply that
///   succeeds, so `SendTaskFailure` offers both.
///
/// What is left is each operation's `@required` members and the optional members the agent's
/// own ASK is carried in: the `input` an execution runs on, the reason a task reply reports,
/// the data projection a describe of one resource takes ([`INCLUDED_DATA`]), and the status a
/// listing selects by ([`EXECUTION_STATUS`]).
const STEP_FUNCTIONS_OPERATIONS: &[Operation] = &[
    Operation {
        name: "DescribeExecution",
        members: &[
            text("executionArn", true),
            choice_defaulting(
                "includedData",
                INCLUDED_DATA,
                INCLUDED_DATA_CONNECTOR_DEFAULT,
            ),
        ],
    },
    Operation {
        name: "DescribeStateMachine",
        members: &[
            text("stateMachineArn", true),
            choice_defaulting(
                "includedData",
                INCLUDED_DATA,
                INCLUDED_DATA_CONNECTOR_DEFAULT,
            ),
        ],
    },
    Operation {
        name: "GetExecutionHistory",
        // The execution whose history is asked for, and nothing else.
        members: &[text("executionArn", true)],
    },
    Operation {
        name: "ListExecutions",
        members: &[
            text("stateMachineArn", false),
            choice("statusFilter", EXECUTION_STATUS),
        ],
    },
    Operation {
        name: "SendTaskFailure",
        // The reason the task failed is what this reply REPORTS, as the output is for the
        // reply that succeeds, so the tool offers both members.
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
        // The agent supplies the execution's DATA and nothing else: the recorded tool for
        // this operation offers `input` alone, so the data projection the model declares on
        // it ([`INCLUDED_DATA`]) is not a parameter of the tool either.
        members: &[text("stateMachineArn", true), text("input", false)],
    },
    Operation {
        name: "StopExecution",
        // The execution to stop, and nothing else: the `error` and `cause` of the operation
        // annotate the stop rather than ask for it.
        members: &[text("executionArn", true)],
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

/// The path through the request to the `name` of the per-tool configuration at `index`, as
/// the `fieldList` of a refusal names it: a caller is told WHICH entry of its own list
/// failed, not only that one did.
fn configuration_name_member(index: usize) -> String {
    format!("targetConfiguration.mcp.connector.configurations[{index}].name")
}

/// Why a per-tool configuration naming an operation outside the connector's set is refused,
/// in the `fieldList` entry the refusal carries for it.
const OPERATION_NOT_PROVIDED: &str = "names a tool the connector does not provide";

/// The whole sentence the refusal of a per-tool configuration that the connector does not
/// expose states, for the entry submitted under `name`.
///
/// The API reports a target configuration that fails this check by the `name` the entry was
/// submitted with and by nothing else — not by the connector, and not as a "tool" — so the
/// name, copied verbatim from the request, is the sentence's only variable part.
fn configuration_not_found_message(name: &str) -> String {
    format!("Connector target validation failed: Configuration '{name}': not found in connector.")
}

/// The modelled validation error for a target backed by a built-in connector whose per-tool
/// configurations name an operation that connector does not provide, and `None` for a
/// configuration every entry of which it does.
///
/// A per-tool configuration is what a tool is "provisioned" with, so an entry naming an
/// operation outside the connector's own set asks for a tool the connector could never
/// serve: RECORDED, such a create is refused where the configuration is submitted rather
/// than stored, so the defect does not surface only when an agent calls a tool that is not
/// there. A `connectorId` naming no connector this emulator carries is judged on nothing —
/// which operations it provides is not known here — so such a configuration is left alone,
/// exactly as [`projected_tools`] leaves it.
///
/// The refusal names the FIRST entry outside the set: `configurations` carries no modelled
/// length (`smithy_query query=shape shape=ConnectorConfigurations`), so one request's
/// refusal states one subject whatever a caller submits. The sentence is the one the API
/// states for a target configuration that fails this check
/// ([`configuration_not_found_message`]): the rejected entry is identified by the `name` it
/// was submitted with and by nothing else. The member's own path travels in the `fieldList`
/// the shape declares for exactly that, with `reason` saying a field failed validation.
pub(crate) fn unprovided_operation_refusal(
    configuration: &crate::ops::types::TargetConfiguration,
) -> Option<crate::ops::types::ValidationException> {
    let crate::ops::types::TargetConfiguration::Mcp(
        crate::ops::types::McpTargetConfiguration::Connector(wired),
    ) = configuration
    else {
        return None;
    };
    let connector = CONNECTORS
        .iter()
        .find(|connector| connector.id == wired.source.connector_id)?;
    let (index, named) = wired
        .configurations
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .enumerate()
        .find(|(_, configured)| {
            !connector
                .operations
                .iter()
                .any(|operation| operation.name == configured.name)
        })?;
    Some(crate::ops::types::ValidationException {
        message: configuration_not_found_message(&named.name),
        reason: crate::state::VALIDATION_REASON_FIELD_VALIDATION_FAILED.to_string(),
        field_list: Some(vec![crate::ops::types::ValidationExceptionField {
            name: configuration_name_member(index),
            message: OPERATION_NOT_PROVIDED.to_string(),
        }]),
    })
}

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

    /// The PINNED parameters `arguments` tries to set, by the member name of each, in the
    /// order the operation declares its members.
    ///
    /// A pinned value is the target's, not the agent's, so it is no property of the tool's
    /// input ([`projected_tools`]) and a call naming one is a call the gateway will not
    /// perform. A pin the connector's own model knows no member for is a pinned parameter
    /// just the same, so it is reported too, after the modelled ones and in name order.
    pub(super) fn pinned_parameters_set_by(&self, arguments: &Value) -> Vec<String> {
        let Some(carried) = arguments.as_object() else {
            return Vec::new();
        };
        let modelled = |name: &str| self.operation.members.iter().any(|m| m.name == name);
        let mut named: Vec<&str> = self
            .operation
            .members
            .iter()
            .map(|member| member.name)
            .filter(|name| self.pinned.contains_key(*name) && carried.contains_key(*name))
            .collect();
        let mut unmodelled: Vec<&str> = self
            .pinned
            .keys()
            .map(String::as_str)
            .filter(|name| carried.contains_key(*name) && !modelled(name))
            .collect();
        unmodelled.sort_unstable();
        named.extend(unmodelled);
        named.into_iter().map(str::to_string).collect()
    }

    /// What `arguments` carries that the properties this tool ADVERTISES do not admit, one
    /// report per offending property, in the order the schema declares them.
    ///
    /// Each property is checked against the very constraints [`Self::input_schema`]
    /// published for it: the JSON Schema type of the member's own modelled type, and, for a
    /// member whose target is an enum, the values that type admits. A member the tool does
    /// not advertise constrains nothing here, because no call carries it to the service
    /// ([`Self::call`]).
    pub(super) fn schema_violations(&self, arguments: &Value) -> Vec<String> {
        let Some(carried) = arguments.as_object() else {
            return Vec::new();
        };
        let mut violations = Vec::new();
        for advertised in &self.advertised {
            let member = advertised.member;
            let Some(value) = carried.get(member.name) else {
                continue;
            };
            if !of_schema_type(member.schema_type, value) {
                violations.push(super::type_validation_failed(
                    member.name,
                    schema_type_of(value),
                    member.schema_type,
                ));
                continue;
            }
            if !member.values.is_empty()
                && value
                    .as_str()
                    .is_none_or(|carried| !member.values.contains(&carried))
            {
                violations.push(super::enum_validation_failed(member.name, member.values));
            }
        }
        violations
    }

    /// The call a `tools/call` carrying `arguments` makes: the operation this tool names,
    /// with the advertised members the call carried, then the values the configuration pins,
    /// and then the connector's own default for a member neither of them set — so a pin is
    /// what is sent whatever the call said about it, and a member the tool does not
    /// advertise is not sent at all.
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
        // The connector's own defaults close the request: a member whose connector default
        // differs from the API's is sent as the CONNECTOR sends it unless the call or the
        // target's configuration said otherwise.
        for member in self.operation.members {
            if let Some(default) = member.connector_default {
                if !body.contains_key(member.name) {
                    body.insert(member.name.to_string(), json!(default));
                }
            }
        }
        ConnectorCall {
            connector: self.connector,
            operation: self.operation.name,
            body: Value::Object(body),
        }
    }
}

/// Whether `value` is of the JSON Schema type `schema_type`, as the property advertising
/// that type admits it.
fn of_schema_type(schema_type: &str, value: &Value) -> bool {
    match schema_type {
        STRING_SCHEMA_TYPE => value.is_string(),
        // Every property a connector tool advertises is a string one
        // ([`STRING_SCHEMA_TYPE`]); a type outside that constrains nothing here.
        _ => true,
    }
}

/// The JSON Schema type `value` IS, which is what a report of a type a property may not
/// carry names it as.
fn schema_type_of(value: &Value) -> &'static str {
    match value {
        Value::Null => NULL_SCHEMA_TYPE,
        Value::Bool(_) => BOOLEAN_SCHEMA_TYPE,
        Value::Number(_) if is_integer(value) => INTEGER_SCHEMA_TYPE,
        Value::Number(_) => NUMBER_SCHEMA_TYPE,
        Value::String(_) => STRING_SCHEMA_TYPE,
        Value::Array(_) => ARRAY_SCHEMA_TYPE,
        Value::Object(_) => OBJECT_SCHEMA_TYPE,
    }
}

/// Whether `value` is a number JSON Schema reads as an `integer`.
fn is_integer(value: &Value) -> bool {
    value.is_i64() || value.is_u64() || value.as_f64().is_some_and(|number| number.fract() == 0.0)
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
                path: "stateMachineArn".to_string(),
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
            schema["properties"].get("stateMachineArn").is_none(),
            "case \"a parameter stated invisible\": expected no property for it, got {schema}"
        );
    }
}
