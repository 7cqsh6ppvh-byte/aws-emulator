// SPDX-License-Identifier: CC0-1.0

//! What a stack operation reports when a declaration carries, inside the ELEMENTS of a list
//! nested in a structured property, a value the resource type's registry schema does not state
//! for that member — end to end over the awsQuery wire, with the flow's owning service mounted
//! beside CloudFormation.
//!
//! RULE: CloudFormation validates each declared resource against its resource type's registry
//! schema before invoking any provider, so a member that schema states an `enum` for admits
//! those values and no other wherever that member sits in the declaration — inside the elements
//! of a list nested in a structured property included — and a value outside the set fails the
//! operation at that stage: nothing is asked of the service that owns the resource, the stack
//! rolls back, and the diagnosis is the one VALIDATION_ERROR operation event recorded for the
//! resource it failed on, carrying `PROPERTY_VALIDATION` / `FAILED` / `FAIL`, the reason
//! `<value> is not a valid enum value. Supported values: [<the set>]` and, as its
//! `ValidationPath`, the JSON pointer of that member in the submitted template with every list
//! element addressed by its zero-based index.
//!
//! The rows differ along what the rule generalises over: WHERE in the node list the offending
//! element sits (the first, the second, the third), how many nodes the definition carries, how
//! the value differs from one the schema states (a name the set does not carry at all, a
//! spelling that differs only in case), node kinds the schema does state (which deploy), and a
//! node that states no kind at all, which carries no value for this question to judge.
//!
//! A deployed row is read back through the owning service's own `ListFlows` and `GetFlow`, and a
//! refused one through the same reads: a refusal before provisioning leaves that service holding
//! no flow.
//!
//! Nothing here waits out a span: every stack is polled to its terminal status.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::bedrock_knowledge_base_identity::bedrock_agent;
use crate::harness::{
    call, create_stack, member, router, settled_stack, xml_blocks, xml_text, REGION,
};
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The validation CloudFormation names for the check that holds a declaration's properties to
/// its type's schema. Source: `state::property_validation::PROPERTY_VALIDATION`.
const PROPERTY_VALIDATION: &str = "PROPERTY_VALIDATION";

/// The `EventType` a validation result is reported under, from the model's `EventType` enum
/// (`smithy_query(query="shape", shape="EventType")`).
const VALIDATION_ERROR: &str = "VALIDATION_ERROR";

/// `OperationEvent$ValidationFailureMode` for a validation whose failure was handled by FAILING
/// the operation, from the model's failure-mode enum.
const FAIL: &str = "FAIL";

/// `OperationEvent$ValidationStatus` for a validation the declaration did not pass.
const FAILED: &str = "FAILED";

/// The logical ids the template below declares its resources under.
const ROLE: &str = "FlowRole";
const FLOW: &str = "FlowResource";

/// The structured property carrying the flow's definition, the list of nodes inside it, and the
/// member of each node whose value the type's schema states an `enum` for.
const DEFINITION: &str = "Definition";
const NODES: &str = "Nodes";
const TYPE: &str = "Type";

/// The values `AWS::Bedrock::Flow`'s schema states for a node's `Type`, in the order a refusal
/// lists them back. Source: Amazon Bedrock Agent's own `FlowNodeType`
/// (`smithy_query(query="shape", shape="FlowNodeType")` of the
/// `com-amazonaws-bedrockagent-amazonbedrockagentbuildtimelambda` model), as the type's schema
/// carries them.
const NODE_TYPES: &str = "Input, Output, KnowledgeBase, Condition, Lex, Prompt, LambdaFunction, \
                          Agent, Storage, Retrieval, Iterator, Collector, InlineCode, Loop, \
                          LoopInput, LoopController";

/// How the schema validator reports a value outside the set its property's schema states.
/// Source: `state::property_validation::enum_properties::enum_failure_reason`.
fn not_a_valid_enum_value(value: &str) -> String {
    format!("{value} is not a valid enum value. Supported values: [{NODE_TYPES}]")
}

/// The JSON pointer of the judged member in the submitted template: the resource's own
/// declaration, its property document, the definition structure, the node list, the node's
/// zero-based index in that list, and the member.
fn node_type_path(at: usize) -> String {
    format!("/Resources/{FLOW}/Properties/{DEFINITION}/{NODES}/{at}/{TYPE}")
}

/// The name the node at `at` carries in the declared definition.
fn node_name(at: usize) -> String {
    format!("FlowNode{at}")
}

/// A passthrough `Definition` in the TEMPLATE's spelling — every property is the API member of
/// the same name with an upper-cased initial — whose nodes carry `node_types` in order, the
/// first feeding every other through one `Data` connection.
///
/// `None` in a row's `node_types` is a node that states no `Type` at all.
fn definition(node_types: &[Option<&str>]) -> Value {
    let mut nodes = Vec::new();
    let mut connections = Vec::new();
    for (at, node_type) in node_types.iter().enumerate() {
        let name = node_name(at);
        let mut node = json!({"Name": &name});
        if let Some(node_type) = node_type {
            node[TYPE] = json!(node_type);
        }
        if at == 0 {
            node["Configuration"] = json!({"Input": {}});
            node["Outputs"] = json!([{"Name": "document", "Type": "String"}]);
            nodes.push(node);
            continue;
        }
        node["Configuration"] = json!({"Output": {}});
        node["Inputs"] = json!([{"Name": "document", "Type": "String", "Expression": "$.data"}]);
        nodes.push(node);
        connections.push(json!({
            "Name": format!("{}To{name}", node_name(0)),
            "Type": "Data",
            "Source": node_name(0),
            "Target": &name,
            "Configuration": {"Data": {"SourceOutput": "document", "TargetInput": "document"}},
        }));
    }
    json!({"Nodes": nodes, "Connections": connections})
}

/// A template declaring the execution role the flow runs as and the flow itself, whose
/// definition carries `node_types`.
fn template(stack: &str, node_types: &[Option<&str>]) -> String {
    json!({
        "Resources": {
            ROLE: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": {"Service": "bedrock.amazonaws.com"},
                            "Action": "sts:AssumeRole",
                        }],
                    },
                },
            },
            FLOW: {
                "Type": "AWS::Bedrock::Flow",
                "Properties": {
                    "Name": stack,
                    "ExecutionRoleArn": {"Fn::GetAtt": [ROLE, "Arn"]},
                    DEFINITION: definition(node_types),
                },
            },
        },
        "Outputs": {
            "FlowArn": {"Value": {"Ref": FLOW}},
            "FlowId": {"Value": {"Fn::GetAtt": [FLOW, "Id"]}},
        },
    })
    .to_string()
}

/// The role the template declares has to be acknowledged, as it does for any template naming an
/// IAM resource.
fn capabilities() -> Vec<(String, String)> {
    vec![member("Capabilities.member.1", "CAPABILITY_IAM")]
}

/// One row: the node kinds the declared definition carries, and the `(index, value)` the
/// validation must refuse — `None` for a declaration this question admits.
struct Row {
    case: &'static str,
    stack: &'static str,
    node_types: &'static [Option<&'static str>],
    refused: Option<(usize, &'static str)>,
    /// Whether the declaration is one the owning service then deploys, which only a definition
    /// of kinds the schema states and of a shape that service accepts is.
    deployed: bool,
}

fn rows() -> Vec<Row> {
    vec![
        // The recorded shape: the SECOND node of the list carries a kind the schema does not
        // state.
        Row {
            case: "the second node is of a kind the schema does not state",
            stack: "flow-node-type-second",
            node_types: &[Some("Input"), Some("BogusType")],
            refused: Some((1, "BogusType")),
            deployed: false,
        },
        // ...the FIRST node of the list, which is the same question asked at another index.
        Row {
            case: "the first node is of a kind the schema does not state",
            stack: "flow-node-type-first",
            node_types: &[Some("BogusInput"), Some("Output")],
            refused: Some((0, "BogusInput")),
            deployed: false,
        },
        // ...the THIRD of three, the first two being kinds the schema states: the stage reports
        // the first value outside the set, wherever in the list it sits.
        Row {
            case: "the third of three nodes is of a kind the schema does not state",
            stack: "flow-node-type-third",
            node_types: &[Some("Input"), Some("Output"), Some("LambdaFunctionNode")],
            refused: Some((2, "LambdaFunctionNode")),
            deployed: false,
        },
        // A kind differing from one the schema states only in CASE: the set is the schema's
        // spelling, so this is as much outside it as a name it does not carry at all.
        Row {
            case: "a node kind differing from one the schema states only in case",
            stack: "flow-node-type-lowercase",
            node_types: &[Some("Input"), Some("output")],
            refused: Some((1, "output")),
            deployed: false,
        },
        // Kinds the schema states: the declaration passes this question and the flow is
        // deployed in the service that owns it.
        Row {
            case: "the two node kinds a passthrough flow is built from",
            stack: "flow-node-type-passthrough",
            node_types: &[Some("Input"), Some("Output")],
            refused: None,
            deployed: true,
        },
        // ...the same kinds over a longer list, the input fanning out to two output nodes.
        Row {
            case: "a flow fanning its input out to two nodes of a kind the schema states",
            stack: "flow-node-type-fan-out",
            node_types: &[Some("Input"), Some("Output"), Some("Output")],
            refused: None,
            deployed: true,
        },
        // A node that states no kind at all carries no value for this question to judge, so the
        // stage reports nothing about it — whatever the service that owns the resource then
        // makes of the declaration.
        Row {
            case: "a node stating no kind at all",
            stack: "flow-node-type-absent",
            node_types: &[Some("Input"), None],
            refused: None,
            deployed: false,
        },
    ]
}

/// One validation result as a client reads it off `DescribeEvents`.
type ValidationRow = (String, String, String, String, String, String, String);

/// The validation RESULTS `DescribeEvents` reports for `stack`: one tuple per event whose
/// `EventType` is `VALIDATION_ERROR`, paged over the whole operation log.
async fn validation_results(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
) -> Vec<ValidationRow> {
    let mut found = Vec::new();
    let mut next: Option<String> = None;
    loop {
        let mut members = vec![member("StackName", stack)];
        if let Some(token) = &next {
            members.push(member("NextToken", token));
        }
        let (code, body) = call(router, "DescribeEvents", &members).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the operation's events must be readable, got {code} {body}"
        );
        found.extend(
            xml_blocks(&body, "member")
                .iter()
                .filter(|event| xml_text(event, "EventType").as_deref() == Some(VALIDATION_ERROR))
                .map(|event| {
                    (
                        xml_text(event, "LogicalResourceId").unwrap_or_default(),
                        xml_text(event, "EventType").unwrap_or_default(),
                        xml_text(event, "ValidationName").unwrap_or_default(),
                        xml_text(event, "ValidationStatus").unwrap_or_default(),
                        xml_text(event, "ValidationFailureMode").unwrap_or_default(),
                        xml_text(event, "ValidationStatusReason").unwrap_or_default(),
                        xml_text(event, "ValidationPath").unwrap_or_default(),
                    )
                }),
        );
        next = xml_text(&body, "NextToken");
        if next.is_none() {
            return found;
        }
    }
}

/// The one validation result a refused declaration owes.
fn expected_result(at: usize, rejected: &str) -> Vec<ValidationRow> {
    vec![(
        FLOW.to_string(),
        VALIDATION_ERROR.to_string(),
        PROPERTY_VALIDATION.to_string(),
        FAILED.to_string(),
        FAIL.to_string(),
        not_a_valid_enum_value(rejected),
        node_type_path(at),
    )]
}

/// How many events `stack` recorded about one of its DECLARED resources, which is how a
/// declaration refused before provisioning is told from one that was deployed: the refused
/// operation asks nothing of any owning service, so no resource of the stack reports an event.
async fn resource_events(router: &MultiServiceRouter, case: &str, stack: &str) -> usize {
    let (code, body) = call(router, "DescribeStackEvents", &[member("StackName", stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: the stack's events must be readable, got {code} {body}"
    );
    xml_blocks(&body, "member")
        .iter()
        .filter(|event| {
            matches!(
                xml_text(event, "LogicalResourceId").as_deref(),
                Some(ROLE) | Some(FLOW)
            )
        })
        .count()
}

/// The flows Amazon Bedrock Agent itself holds, through its own `ListFlows` (`GET /flows/`).
async fn held_flows(router: &MultiServiceRouter, case: &str) -> Vec<Value> {
    let (code, listed) = bedrock_agent(router, "GET", "/flows/", None).await;
    assert_eq!(
        code, 200,
        "case {case:?}: ListFlows must answer 200, got {code} {listed}"
    );
    listed
        .get("flowSummaries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// One output's value off a settled `DescribeStacks` body, keyed by `OutputKey`.
fn output(case: &str, described: &str, key: &str) -> String {
    let keys = xml_blocks(described, "Outputs");
    let outputs = keys.first().cloned().unwrap_or_default();
    xml_blocks(&outputs, "member")
        .into_iter()
        .find(|entry| xml_text(entry, "OutputKey").as_deref() == Some(key))
        .and_then(|entry| xml_text(&entry, "OutputValue"))
        .unwrap_or_else(|| panic!("case {case:?}: expected the output {key:?} in {described}"))
}

/// The node kinds Amazon Bedrock Agent holds for the flow the stack published, read back through
/// that service's own `GetFlow` by the identity the stack published.
async fn held_node_types(router: &MultiServiceRouter, case: &str, described: &str) -> Vec<String> {
    let published = output(case, described, "FlowArn");
    let uri = format!("/flows/{}/", published.replace('%', "%25").replace('/', "%2F"));
    let (code, read) = bedrock_agent(router, "GET", &uri, None).await;
    assert_eq!(
        code, 200,
        "case {case:?}: GetFlow({uri:?}) must answer 200, got {code} {read}"
    );
    read.get("definition")
        .and_then(|definition| definition.get("nodes"))
        .and_then(Value::as_array)
        .map(|nodes| {
            nodes
                .iter()
                .map(|node| {
                    node.get("type")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Every row: a node kind the type's schema does not state fails the stack before anything is
/// provisioned — the validation result naming the resource, the rejected value, the set and the
/// node's own pointer, no resource event at all and no flow in the owning service — while a
/// definition of kinds the schema states is deployed and read back there.
#[tokio::test]
async fn a_flow_node_kind_outside_its_schemas_enum_rolls_the_stack_back() {
    for row in rows() {
        let case = row.case;
        // A router of its own per row: what each case is about is its own declaration, not what
        // another row left behind.
        let router = router();

        let (code, created) = create_stack(
            &router,
            row.stack,
            &template(row.stack, row.node_types),
            &capabilities(),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200 — the request is valid and the stack \
             exists — got {code} {created}"
        );

        let described = settled_stack(case, &router, REGION, row.stack).await;
        let settled = xml_text(&described, "StackStatus").unwrap_or_default();
        if row.deployed {
            assert_eq!(
                settled,
                status::CREATE_COMPLETE,
                "case {case:?}: expected the stack to be created, got {settled:?} ({described})"
            );
        } else {
            assert_ne!(
                settled,
                status::CREATE_COMPLETE,
                "case {case:?}: expected the stack not to be created, got {described}"
            );
        }

        let results = validation_results(&router, case, row.stack).await;
        let expected_results = row
            .refused
            .map(|(at, rejected)| expected_result(at, rejected))
            .unwrap_or_default();
        assert_eq!(
            results, expected_results,
            "case {case:?}: expected the validation results {expected_results:?}, got {results:?}"
        );

        let flows = held_flows(&router, case).await;
        if row.refused.is_some() {
            assert_eq!(
                settled,
                status::ROLLBACK_COMPLETE,
                "case {case:?}: expected the refused declaration to roll the stack back, got \
                 {settled:?} ({described})"
            );
            let events = resource_events(&router, case, row.stack).await;
            assert_eq!(
                events, 0,
                "case {case:?}: a refusal before provisioning must record no resource event, got \
                 {events} of them"
            );
            assert!(
                flows.is_empty(),
                "case {case:?}: a refusal before provisioning must leave no flow behind, got \
                 {flows:?}"
            );
        }
        if row.deployed {
            assert_eq!(
                flows.len(),
                1,
                "case {case:?}: expected the deployed flow in the owning service, got {flows:?}"
            );
            let declared: Vec<String> = row
                .node_types
                .iter()
                .map(|node_type| node_type.unwrap_or_default().to_string())
                .collect();
            let held = held_node_types(&router, case, &described).await;
            assert_eq!(
                held, declared,
                "case {case:?}: expected the owning service to hold the declared node kinds \
                 {declared:?}, got {held:?}"
            );
        }
    }
}

/// The same question asked of an UPDATE: a stack deployed under node kinds the schema states,
/// then updated to one it does not. The update is refused at the same stage, rolls back, reports
/// exactly one validation result about the node it refused, and leaves the flow Amazon Bedrock
/// Agent holds exactly as the create made it.
#[tokio::test]
async fn an_update_to_a_flow_node_kind_outside_the_enum_is_refused_and_rolled_back() {
    let case = "an update changing a node kind to one the schema does not state";
    let router = router();
    let stack = "flow-node-type-updated";

    let (code, created) = create_stack(
        &router,
        stack,
        &template(stack, &[Some("Input"), Some("Output")]),
        &capabilities(),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must answer 200, got {code} {created}"
    );
    let described = settled_stack(case, &router, REGION, stack).await;
    let settled = xml_text(&described, "StackStatus").unwrap_or_default();
    assert_eq!(
        settled,
        status::CREATE_COMPLETE,
        "case {case:?}: expected the stack to be created, got {settled:?} ({described})"
    );
    let held = held_node_types(&router, case, &described).await;
    assert_eq!(
        held,
        vec!["Input".to_string(), "Output".to_string()],
        "case {case:?}: expected the owning service to hold the declared node kinds, got {held:?}"
    );

    // The same template, with the one node's kind changed to a value the schema does not state.
    let mut members = vec![
        member("StackName", stack),
        member(
            "TemplateBody",
            &template(stack, &[Some("Input"), Some("BogusType")]),
        ),
    ];
    members.extend(capabilities());
    let (code, updated) = call(&router, "UpdateStack", &members).await;
    assert_eq!(
        code, 200,
        "case {case:?}: UpdateStack must answer 200 — the request itself is valid — got {code} \
         {updated}"
    );

    let described = settled_stack(case, &router, REGION, stack).await;
    let settled = xml_text(&described, "StackStatus").unwrap_or_default();
    assert_eq!(
        settled,
        status::UPDATE_ROLLBACK_COMPLETE,
        "case {case:?}: expected the refused update to roll back, got {settled:?} ({described})"
    );

    let results = validation_results(&router, case, stack).await;
    let expected_results = expected_result(1, "BogusType");
    assert_eq!(
        results, expected_results,
        "case {case:?}: expected the validation results {expected_results:?}, got {results:?}"
    );

    // Nothing was asked of Amazon Bedrock Agent: the flow it holds is still the one the create
    // made.
    let held = held_node_types(&router, case, &described).await;
    assert_eq!(
        held,
        vec!["Input".to_string(), "Output".to_string()],
        "case {case:?}: expected the refused update to leave the flow as it was, got {held:?}"
    );
}
