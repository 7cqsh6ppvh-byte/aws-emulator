// SPDX-License-Identifier: CC0-1.0

//! The identifier a CloudFormation stack PUBLISHES for an `AWS::Detective::Graph` is the
//! behavior graph's ARN, never the generated stack-derived name — and it is the ARN of a graph
//! Amazon Detective really holds.
//!
//! The rule under test: **a resource type whose documented `Ref` is the ARN the OWNING service
//! mints publishes that ARN as its physical resource id, so every place a client reads the
//! identifier from (`Ref`, the type's own `Fn::GetAtt` ARN attribute, an `Fn::Sub` naming the
//! resource, the physical id a resource listing reports, and the resolved property of another
//! resource that was fed from it) carries that ONE string, and the
//! `<stack>-<logical-id>-<suffix>` name CloudFormation generates for a resource whose
//! declaration names none is never published for it.** For this type the ARN is the one
//! Detective's own `CreateGraph` answers — that call takes no identifier at all, its one member
//! being the tag map — whose modelled form is
//! `^arn:aws[-\w]{0,10}?:detective:[-\w]{2,20}?:\d{12}?:graph:[abcdef\d]{32}?$`, so it cannot
//! be computed from the template and is read off that service's own answer.
//!
//! Two crates have to agree for the rule to hold (CloudFormation submits the template, computes
//! the identifier and makes the call; Amazon Detective serves it and holds the graph), so the
//! suite lives here: a crate-local test can only ever see one side of it.
//!
//! The rows differ along what the rule generalises over: the Region deployed in, the resource's
//! logical id, which readers the template publishes the identifier through (`Ref`, `Fn::GetAtt
//! Arn`, `Fn::Sub`, and the `Value` of a sibling resource of another type), whether the
//! declaration carries the type's own `Tags`, the template spelling (JSON with long-form
//! intrinsics, YAML with the short-form tags), and which reader the sibling resource is fed
//! from. Each row deploys on an emulator of its own, because "an account can only be the
//! administrator account for one behavior graph within a Region".
//!
//! Nothing here is asserted about elapsed time: what is waited for is the stack reaching a
//! TERMINAL status, looked at again until it does ([`settled_stack`]).
//!
//! The awsQuery form encoder and the XML readers are the test crate's own
//! ([`crate::query_wire`]), not another copy.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{form_encode, opt_element, outputs_of, path_encode, physical_ids_of};

/// How long a wait for a stack to reach a TERMINAL status may run before the suite calls it a
/// failure. What is waited for is the CONDITION — the stack out of its `_IN_PROGRESS` statuses —
/// and the deadline is only a safety net so a wait that will never be satisfied still ends. It
/// is far above every clock-owed span involved, so a loaded host cannot decide the outcome.
const TERMINAL_DEADLINE: Duration = Duration::from_secs(120);

/// How long to wait between two looks at a condition that is not satisfied yet.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Amazon Detective's signing name, which is also its ARN namespace (that model's own
/// `sigv4Name` and `awsService.arnNamespace`).
const DETECTIVE: &str = "detective";

/// Systems Manager's signing name and the `X-Amz-Target` prefix of its awsJson1_1 operations:
/// the stack feeds the published identifier into a parameter, which is where a client reads
/// back what the deployment handed on.
const SSM: &str = "ssm";
const SSM_TARGET_PREFIX: &str = "AmazonSSM";

/// The account id every ARN this emulator mints carries.
const ACCOUNT: &str = "000000000000";

/// How many hexadecimal characters a behavior graph's ARN carries after its resource prefix,
/// and the prefix itself. Source: the modelled `GraphArn` pattern quoted in this module's doc —
/// the resource field is `graph:` followed by exactly `[abcdef\d]{32}`.
const GRAPH_RESOURCE_PREFIX: &str = ":graph:";
const GRAPH_ID_CHARS: usize = 32;

/// Whether `arn` has the form the modelled `GraphArn` fixes, in `region`: the `detective`
/// namespace, this emulator's account, and `graph:` followed by exactly [`GRAPH_ID_CHARS`]
/// hexadecimal characters.
fn is_graph_arn(arn: &str, region: &str) -> bool {
    let prefix = format!("arn:aws:{DETECTIVE}:{region}:{ACCOUNT}{GRAPH_RESOURCE_PREFIX}");
    arn.strip_prefix(&prefix).is_some_and(|id| {
        id.len() == GRAPH_ID_CHARS && id.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

/// The emulator with the three services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other suite
/// here; the in-process callbacks CloudFormation makes sign their requests either way (the
/// credential scope is what routes them).
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_detective_amazondetective::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which is
/// what routes the request and what each handler reads its Region from.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire, signed for `region`.
async fn cloudformation(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    members: &[(String, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation", region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// [`cloudformation`] for a call whose only member is the stack it addresses.
async fn on_stack(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    stack_name: &str,
) -> (u16, String) {
    cloudformation(
        router,
        region,
        action,
        &[("StackName".to_string(), stack_name.to_string())],
    )
    .await
}

/// Call one Amazon Detective operation over its restJson1 wire, signed for `region`.
async fn detective(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = match body {
        Some(document) => serde_json::to_vec(document).expect("the request body serializes"),
        None => Vec::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("api.{DETECTIVE}.{region}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization(DETECTIVE, region))
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// Every behavior-graph ARN Amazon Detective reports for the calling account in `region`, out
/// of its own `ListGraphs` (`POST /graphs/list`).
async fn listed_graphs(router: &MultiServiceRouter, region: &str) -> Vec<String> {
    let (status, answered) = detective(
        router,
        region,
        "POST",
        "/graphs/list",
        Some(&json!({ "MaxResults": 200 })),
    )
    .await;
    assert_eq!(
        status, 200,
        "ListGraphs in {region} must answer 200, got {status} with {answered}"
    );
    answered
        .get("GraphList")
        .and_then(Value::as_array)
        .map(|graphs| {
            graphs
                .iter()
                .filter_map(|graph| graph.get("Arn").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// The tags Amazon Detective holds on the graph at `graph_arn`, out of its own
/// `ListTagsForResource` (`GET /tags/{ResourceArn}`), as the key-to-value map a client reads.
async fn graph_tags(
    router: &MultiServiceRouter,
    region: &str,
    graph_arn: &str,
) -> BTreeMap<String, String> {
    let (status, answered) = detective(
        router,
        region,
        "GET",
        &format!("/tags/{}", path_encode(graph_arn)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "ListTagsForResource({graph_arn}) must answer 200, got {status} with {answered}"
    );
    answered
        .get("Tags")
        .and_then(Value::as_object)
        .map(|tags| {
            tags.iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        value.as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Read one Systems Manager parameter the stack wrote.
async fn parameter_value(router: &MultiServiceRouter, region: &str, name: &str) -> Option<String> {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{SSM}.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{SSM_TARGET_PREFIX}.GetParameter"))
        .header("authorization", authorization(SSM, region))
        .body(Bytes::from(
            serde_json::to_vec(&json!({ "Name": name })).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    parsed
        .get("Parameter")
        .and_then(|parameter| parameter.get("Value"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// The stack's status once it is no longer `*_IN_PROGRESS`, with the `DescribeStacks` answer it
/// was read from: looked at again until it settles or [`TERMINAL_DEADLINE`] passes, so what the
/// suite waits for is the CONDITION rather than a span of the host's clock.
async fn settled_stack(
    router: &MultiServiceRouter,
    region: &str,
    stack_name: &str,
) -> (String, String) {
    let deadline = Instant::now() + TERMINAL_DEADLINE;
    loop {
        let (status, described) = on_stack(router, region, "DescribeStacks", stack_name).await;
        assert_eq!(
            status, 200,
            "DescribeStacks({stack_name}) must answer 200, got {status} with body {described}"
        );
        let reached = opt_element(&described, "StackStatus").unwrap_or_default();
        if !reached.ends_with("_IN_PROGRESS") || Instant::now() >= deadline {
            return (reached, described);
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The same wait for a stack being DELETED, which ends with the stack gone: a `DescribeStacks`
/// naming a stack by NAME stops resolving one that was deleted, which is the condition this
/// waits for — or a terminal status that is not a deletion in progress, which the caller then
/// judges. The deadline is the same safety net.
async fn deleted_stack(router: &MultiServiceRouter, region: &str, stack_name: &str) -> String {
    let deadline = Instant::now() + TERMINAL_DEADLINE;
    loop {
        let (status, described) = on_stack(router, region, "DescribeStacks", stack_name).await;
        if status != 200 {
            return described;
        }
        let reached = opt_element(&described, "StackStatus").unwrap_or_default();
        if !reached.ends_with("_IN_PROGRESS") || Instant::now() >= deadline {
            return described;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One row: a template declaring a behavior graph, and what the row says must be read back.
struct Row {
    case: &'static str,
    /// The Region the row deploys in, which is the Region the ARN carries.
    region: &'static str,
    /// The graph's logical id in the template.
    logical_id: &'static str,
    /// The template body.
    template: fn() -> String,
    /// The output keys whose value must be the graph ARN: every output the template publishes
    /// over the resource, whichever intrinsic reads it.
    arn_outputs: &'static [&'static str],
    /// The Systems Manager parameter another resource of the same stack was fed the published
    /// identifier into, where the row declares one.
    parameter: Option<&'static str>,
    /// The tags the declaration asks for, which Detective must then hold on the graph — and
    /// nothing else, whatever the stack's own `Tags` state.
    declared_tags: &'static [(&'static str, &'static str)],
    /// The STACK-level `Tags` the `CreateStack` call carries, which CloudFormation propagates
    /// to the resources of a stack: none of them may reach a behavior graph.
    stack_tags: &'static [(&'static str, &'static str)],
}

fn rows() -> Vec<Row> {
    vec![
        // The reported stack: the graph alone, with `Ref` and `Fn::GetAtt Arn` published side
        // by side — the two values the defect disagreed about.
        Row {
            case: "the graph alone, Ref beside Fn::GetAtt Arn",
            region: "us-west-2",
            logical_id: "Graph",
            template: || {
                json!({
                    "AWSTemplateFormatVersion": "2010-09-09",
                    "Resources": {
                        "Graph": { "Type": "AWS::Detective::Graph" },
                    },
                    "Outputs": {
                        "GraphRef": { "Value": { "Ref": "Graph" } },
                        "GraphArn": { "Value": { "Fn::GetAtt": ["Graph", "Arn"] } },
                    },
                })
                .to_string()
            },
            arn_outputs: &["GraphRef", "GraphArn"],
            parameter: None,
            declared_tags: &[],
            stack_tags: &[],
        },
        // Another Region, another logical id, the type's own `Tags` as the `[{Key, Value}]`
        // list it publishes, and the identifier read through `Fn::Sub` as well as fed into a
        // sibling resource of another type.
        Row {
            case: "declared tags, Fn::Sub, and a sibling fed the identifier",
            region: "eu-central-1",
            logical_id: "SecurityGraph",
            template: || {
                json!({
                    "Resources": {
                        "SecurityGraph": {
                            "Type": "AWS::Detective::Graph",
                            "Properties": {
                                "Tags": [
                                    { "Key": "owner", "Value": "security" },
                                    { "Key": "tier", "Value": "audit" },
                                ],
                            },
                        },
                        "Published": {
                            "Type": "AWS::SSM::Parameter",
                            "Properties": {
                                "Name": "/detective-ref/subbed",
                                "Type": "String",
                                "Value": { "Ref": "SecurityGraph" },
                            },
                        },
                    },
                    "Outputs": {
                        "GraphRef": { "Value": { "Ref": "SecurityGraph" } },
                        "GraphArn": { "Value": { "Fn::GetAtt": ["SecurityGraph", "Arn"] } },
                        "GraphSubstituted": { "Value": { "Fn::Sub": "${SecurityGraph}" } },
                    },
                })
                .to_string()
            },
            arn_outputs: &["GraphRef", "GraphArn", "GraphSubstituted"],
            parameter: Some("/detective-ref/subbed"),
            declared_tags: &[("owner", "security"), ("tier", "audit")],
            stack_tags: &[("stack-level", "propagated")],
        },
        // The YAML spelling with short-form intrinsics, one tag, and the identifier read
        // through the `Fn::GetAtt` attribute into a sibling of another type — still one ARN.
        Row {
            case: "the YAML spelling, the attribute feeding a sibling",
            region: "ap-northeast-1",
            logical_id: "Behavior",
            template: || {
                "\
Resources:
  Behavior:
    Type: AWS::Detective::Graph
    Properties:
      Tags:
        - Key: team
          Value: soc
  Published:
    Type: AWS::SSM::Parameter
    Properties:
      Name: /detective-ref/yaml
      Type: String
      Value: !GetAtt Behavior.Arn
Outputs:
  GraphArn:
    Value: !GetAtt Behavior.Arn
  GraphRef:
    Value: !Ref Behavior
"
                .to_string()
            },
            arn_outputs: &["GraphArn", "GraphRef"],
            parameter: Some("/detective-ref/yaml"),
            declared_tags: &[("team", "soc")],
            stack_tags: &[("cost-centre", "soc-ops"), ("env", "test")],
        },
    ]
}

/// Every reader of the published identifier answers the behavior graph's ARN — the physical id
/// a resource listing reports, each output the template publishes over the resource, and the
/// parameter another resource of the stack was fed it into — none of them answers the generated
/// `<stack>-<logical-id>-<suffix>` name, and the ARN is one Amazon Detective itself holds.
#[tokio::test]
async fn the_published_identifier_of_a_detective_graph_is_its_arn() {
    for (index, row) in rows().into_iter().enumerate() {
        let router = build_router();
        let case = row.case;
        let region = row.region;
        let stack_name = format!("detective-ref-arn-{index}");

        let mut members = vec![
            ("StackName".to_string(), stack_name.clone()),
            ("TemplateBody".to_string(), (row.template)()),
        ];
        for (position, (key, value)) in row.stack_tags.iter().enumerate() {
            let slot = position + 1;
            members.push((format!("Tags.member.{slot}.Key"), (*key).to_string()));
            members.push((format!("Tags.member.{slot}.Value"), (*value).to_string()));
        }
        let (status, body) = cloudformation(&router, region, "CreateStack", &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );

        let (stack_status, described) = settled_stack(&router, region, &stack_name).await;
        assert_eq!(
            stack_status, "CREATE_COMPLETE",
            "case {case:?}: expected the stack to reach CREATE_COMPLETE, got {described}"
        );

        // The physical resource id a client lists the stack's resources for is the graph ARN,
        // of the form Detective's own model fixes — not the generated name the stack would mint
        // for a resource whose identifier it had to choose.
        let (status, listed) = on_stack(&router, region, "ListStackResources", &stack_name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from ListStackResources, got {status} with body \
             {listed}"
        );
        let physical_id = physical_ids_of(&listed)
            .get(row.logical_id)
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: no physical id for {} in {listed}",
                    row.logical_id
                )
            });
        assert!(
            is_graph_arn(&physical_id, region),
            "case {case:?}: expected the physical id to be a behavior-graph ARN of the modelled \
             form in {region}, got {physical_id:?}"
        );
        assert!(
            !physical_id.contains(&stack_name) && !physical_id.contains(row.logical_id),
            "case {case:?}: expected nothing of the generated \
             <stack>-<logical-id>-<suffix> name in the published identifier, got {physical_id:?}"
        );

        // Every output the template publishes over the resource carries that same string,
        // whichever intrinsic reads it: `Ref` and `Fn::GetAtt Arn` are ONE value for this type.
        let outputs = outputs_of(&described);
        for key in row.arn_outputs {
            assert_eq!(
                outputs.get(*key).map(String::as_str),
                Some(physical_id.as_str()),
                "case {case:?}: expected output {key:?} to be the graph ARN {physical_id}, got \
                 {outputs:?}"
            );
        }

        // And so does the property of ANOTHER resource of the stack that was fed the
        // identifier: what the deployment handed on is addressable, which is the point of
        // publishing the ARN.
        if let Some(name) = row.parameter {
            assert_eq!(
                parameter_value(&router, region, name).await.as_deref(),
                Some(physical_id.as_str()),
                "case {case:?}: expected the parameter {name} the stack wrote to hold \
                 {physical_id}"
            );
        }

        // The identifier resolves in the service that OWNS the graph: Detective lists exactly
        // the graph the stack created, under the ARN the stack published.
        let graphs = listed_graphs(&router, region).await;
        assert_eq!(
            graphs,
            vec![physical_id.clone()],
            "case {case:?}: expected Amazon Detective to hold exactly the published graph \
             {physical_id}, got {graphs:?}"
        );

        // The tags the declaration asked for reached that service too, on the same handle —
        // and exactly those: the stack's own `Tags` are propagated to the resources of a stack,
        // but a behavior graph's provider applies the declared tag set alone, so none of them
        // and none of CloudFormation's own are on the graph.
        let held = graph_tags(&router, region, &physical_id).await;
        let declared: BTreeMap<String, String> = row
            .declared_tags
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        assert_eq!(
            held, declared,
            "case {case:?}: expected Amazon Detective to hold exactly the declared tags \
             {declared:?} on {physical_id}, got {held:?}"
        );
    }
}

/// Deleting the stack takes the behavior graph away in Amazon Detective itself: the graph the
/// stack published an ARN for is no longer one that service holds, and the handle the stack
/// published no longer resolves there.
#[tokio::test]
async fn deleting_the_stack_deletes_the_behavior_graph_it_created() {
    let router = build_router();
    let case = "a graph deleted with its stack";
    let region = "us-east-1";
    let stack_name = "detective-graph-deleted";
    let template = json!({
        "Resources": {
            "Graph": {
                "Type": "AWS::Detective::Graph",
                "Properties": { "Tags": [{ "Key": "lifecycle", "Value": "deleted" }] },
            },
        },
        "Outputs": { "GraphRef": { "Value": { "Ref": "Graph" } } },
    })
    .to_string();

    let (status, body) = cloudformation(
        &router,
        region,
        "CreateStack",
        &[
            ("StackName".to_string(), stack_name.to_string()),
            ("TemplateBody".to_string(), template),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
    let (stack_status, described) = settled_stack(&router, region, stack_name).await;
    assert_eq!(
        stack_status, "CREATE_COMPLETE",
        "case {case:?}: expected the stack to reach CREATE_COMPLETE, got {described}"
    );
    let arn = outputs_of(&described)
        .get("GraphRef")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: no GraphRef output in {described}"));
    assert!(
        is_graph_arn(&arn, region),
        "case {case:?}: expected a behavior-graph ARN of the modelled form, got {arn:?}"
    );
    assert_eq!(
        listed_graphs(&router, region).await,
        vec![arn.clone()],
        "case {case:?}: expected Amazon Detective to hold the created graph {arn}"
    );

    let (status, deleted) = on_stack(&router, region, "DeleteStack", stack_name).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {deleted}"
    );
    let described = deleted_stack(&router, region, stack_name).await;
    let stack_status = opt_element(&described, "StackStatus").unwrap_or_default();
    assert!(
        stack_status.is_empty() || stack_status == "DELETE_COMPLETE",
        "case {case:?}: expected the stack to be deleted, got {stack_status:?} with {described}"
    );
    let graphs = listed_graphs(&router, region).await;
    assert!(
        graphs.is_empty(),
        "case {case:?}: expected Amazon Detective to hold no behavior graph once the stack is \
         deleted, got {graphs:?}"
    );

    // And the handle the stack published no longer resolves in that service: a read on the
    // gone graph is this surface's own refusal — the tagging operations are bound under
    // `/tags/{ResourceArn}` and answer the generic `NotFoundException` at HTTP 404, where the
    // graph surface answers its modelled `ResourceNotFoundException`.
    let (status, refused) = detective(
        &router,
        region,
        "GET",
        &format!("/tags/{}", path_encode(&arn)),
        None,
    )
    .await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected HTTP 404 reading the tags of the deleted graph {arn}, got \
         {status} with {refused}"
    );
    assert_eq!(
        refused.get("__type").and_then(Value::as_str),
        Some("NotFoundException"),
        "case {case:?}: expected the tagging surface's own not-found code, got {refused}"
    );
    assert_eq!(
        refused.get("message").and_then(Value::as_str),
        Some("Resource was not found"),
        "case {case:?}: expected the tagging surface's own fixed message, got {refused}"
    );
}

/// A declaration asking for a property this emulator does not apply fails the resource with
/// that refusal, rather than reporting a created graph that is configured differently from what
/// the template asked for: `AutoEnableMembers` is the organization configuration Detective
/// changes only through `UpdateOrganizationConfiguration`, which this emulator does not serve.
#[tokio::test]
async fn a_declared_organization_setting_this_emulator_cannot_apply_fails_the_resource() {
    let router = build_router();
    let case = "AutoEnableMembers declared";
    let region = "us-east-2";
    let stack_name = "detective-graph-auto-enable";
    let template = json!({
        "Resources": {
            "Graph": {
                "Type": "AWS::Detective::Graph",
                "Properties": { "AutoEnableMembers": true },
            },
        },
    })
    .to_string();

    let (status, body) = cloudformation(
        &router,
        region,
        "CreateStack",
        &[
            ("StackName".to_string(), stack_name.to_string()),
            ("TemplateBody".to_string(), template),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack \u{2014} the type is one a template \
         may declare \u{2014} got {status} with body {body}"
    );
    let (stack_status, described) = settled_stack(&router, region, stack_name).await;
    assert!(
        stack_status.starts_with("ROLLBACK") || stack_status == "CREATE_FAILED",
        "case {case:?}: expected the stack to fail and roll back rather than report a graph \
         configured differently from the declaration, got {stack_status:?} with {described}"
    );
    let graphs = listed_graphs(&router, region).await;
    assert!(
        graphs.is_empty(),
        "case {case:?}: expected no behavior graph to be left behind, got {graphs:?}"
    );
}
