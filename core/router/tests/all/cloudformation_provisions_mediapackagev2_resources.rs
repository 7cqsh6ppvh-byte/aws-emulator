// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares an `AWS::MediaPackageV2::*` estate deploys: the
//! channel group, its channel, that channel's resource policy, an origin endpoint on the
//! channel and the endpoint's own policy are really made in AWS Elemental MediaPackage v2's
//! control plane, the stack publishes the identifiers that service addresses each of them by,
//! the tags CloudFormation gives them are readable through that service's own tag read, and
//! deleting the stack takes the whole estate away — while a channel whose `InputType` that
//! service does not accept fails the RESOURCE with that service's own refusal and rolls the
//! stack back.
//!
//! The rule under test: **a resource type AWS publishes is one a template may declare, and a
//! declaration of it is deployed by calling the service that OWNS the type — so what the stack
//! publishes is what that service answered, and what that service refuses is a FAILED RESOURCE
//! rather than a template-format error; a name that reference does not publish is still
//! refused `Template format error: Unrecognized resource types: [<types>]`.** Two crates have
//! to agree for that to hold (CloudFormation submits the template and makes the calls,
//! MediaPackage v2 serves them and holds the estate), so the suite lives here: a crate-local
//! test can only ever see one side of it.
//!
//! The rows differ along what the rule generalises over:
//!
//! * the resource NAME inside one published namespace — every type the reference publishes
//!   under `AWS::MediaPackageV2::` is a row of the admission table, so the reported ones are
//!   rows among their siblings rather than special cases;
//! * the OPERATION that submits the body — `CreateStack` and `CreateChangeSet` are both held
//!   to the catalogue — and the FORM it is written in, JSON and YAML;
//! * for the deploy table: the channel's `InputType` and the endpoint's `ContainerType`, two
//!   published enum values each, together with the body form and how many origin endpoints one
//!   channel carries;
//! * for the UPDATE: every property each type's own update call takes, changed at once — a new
//!   description on the group, the channel and the endpoint, a new document on each policy, and
//!   the CDN authorization an endpoint policy may carry beside its document — and then the
//!   drift detection over the estate, in step while nothing has moved and reporting `DELETED`
//!   once that service no longer holds a resource;
//! * for the refusal table: the MEMBER the refused value is at (a channel's `InputType`, an
//!   endpoint's `ContainerType`) and the VALUE, so what is pinned is the class of refusal
//!   rather than one rejected string — and which resource of the estate fails, so a rollback
//!   that has to take created siblings down is covered too;
//! * for the refusing half of admission: the near misses of the same namespace — a plural, a
//!   wrong case, an invented resource and the v1 spelling — so admitting the published set is
//!   not admitting `AWS::MediaPackageV2::<anything>`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_cloudformation_cloudformation::state::resource_types::{
    is_recognized, AWS_RESOURCE_TYPES,
};
use service_com_amazonaws_cloudformation_cloudformation::state::template::COMPOSITE_IDENTITY_SEPARATOR;
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::{
    elements, form_encode, members_of, opt_element, outputs_of, physical_ids_of,
};

/// The Region every request here is signed for, and so the Region the stacks and the estate
/// belong to.
const REGION: &str = "us-east-1";

/// The account id every ARN this emulator mints carries.
const ACCOUNT: &str = "000000000000";

/// How long the suite goes on looking for an outcome the clock already owes, and how often: a
/// loaded machine can be slower than the emulator's own spans without the rule being any
/// different, so the deadline is generous and the wait is for the CONDITION.
const TERMINAL_DEADLINE: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The `StackStatus` values the rule is stated in.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";

/// The namespace AWS Elemental MediaPackage v2's resource types are published under, which is
/// the `sdkId` of its own service model.
const NAMESPACE: &str = "AWS::MediaPackageV2::";

/// The five resource types this suite deploys, each named once.
const CHANNEL_GROUP: &str = "AWS::MediaPackageV2::ChannelGroup";
const CHANNEL: &str = "AWS::MediaPackageV2::Channel";
const CHANNEL_POLICY: &str = "AWS::MediaPackageV2::ChannelPolicy";
const ORIGIN_ENDPOINT: &str = "AWS::MediaPackageV2::OriginEndpoint";
const ORIGIN_ENDPOINT_POLICY: &str = "AWS::MediaPackageV2::OriginEndpointPolicy";

/// Every resource type the "AWS resource and property types reference" publishes under
/// `AWS::MediaPackageV2::`, each beside the operation of that service's own API that makes it.
///
/// Source: that reference's AWS Elemental MediaPackage v2 section, checked against the creating
/// operations its model publishes (`smithy_query(query="digest",
/// model_path="services/service-com-amazonaws-mediapackagev2-mediapackagev2/smithy-model/\
/// com-amazonaws-mediapackagev2-mediapackagev2.json")`). This is the expectation side of the
/// emulator's catalogue: the first test holds the catalogue's own `AWS::MediaPackageV2::` group
/// to exactly this set, so a missing entry (the reported defect, which refused every template
/// declaring any of them) and a stray one both fail.
const PUBLISHED: &[&str] = &[
    // CreateChannel
    CHANNEL,
    // CreateChannelGroup
    CHANNEL_GROUP,
    // PutChannelPolicy
    CHANNEL_POLICY,
    // CreateOriginEndpoint
    ORIGIN_ENDPOINT,
    // PutOriginEndpointPolicy
    ORIGIN_ENDPOINT_POLICY,
];

/// The fixed text CloudFormation refuses a template declaring a type it does NOT know with,
/// which is what the defect this suite pins answered for types AWS publishes.
const UNRECOGNIZED_PREFIX: &str = "Template format error: Unrecognized resource types: [";

/// The `HandlerErrorCode` class a refusal of the REQUEST is reported under, which is what a
/// rule about the request as a whole is.
const INVALID_REQUEST: &str = "HandlerErrorCode: InvalidRequest";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
///
/// Request authentication is off, as in every other suite here; the in-process callback
/// CloudFormation makes signs its request either way (the credential scope is what routes it).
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
        service_com_amazonaws_mediapackagev2_mediapackagev2::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in [`REGION`], which
/// is what routes the request and what each handler reads its Region from. The signature is
/// never checked: this router runs with request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation action over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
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
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Call one AWS Elemental MediaPackage v2 operation over its restJson1 wire, on the method and
/// URI that operation's own `@http` binding declares.
async fn mediapackagev2(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = match body {
        Some(document) => Bytes::from(serde_json::to_vec(document).expect("the body serializes")),
        None => Bytes::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("mediapackagev2.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("mediapackagev2"))
        .body(payload)
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, answered)
}

/// The tags AWS Elemental MediaPackage v2 reports for one resource, by the ARN the stack
/// published: `ListTagsForResource`, bound to `GET /tags/{ResourceArn}` with the ARN as ONE
/// path segment and answering the map under `tags`.
async fn reported_tags(router: &MultiServiceRouter, arn: &str) -> BTreeMap<String, String> {
    let (_, answered) = mediapackagev2(
        router,
        "GET",
        &format!("/tags/{}", form_encode(arn)),
        None,
    )
    .await;
    answered
        .get("tags")
        .and_then(Value::as_object)
        .map(|tags| {
            tags.iter()
                .map(|(key, value)| (key.clone(), value.as_str().unwrap_or_default().to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// The ARN that service mints for one resource of its hierarchy: the path its own `@http`
/// bindings nest the names under, below the account and the Region the request named.
fn mediapackagev2_arn(path: &str) -> String {
    format!("arn:aws:mediapackagev2:{REGION}:{ACCOUNT}:{path}")
}

/// The stack as `DescribeStacks` answers it once its operation has reached `expected` — looked
/// at again until it rests there or [`TERMINAL_DEADLINE`] passes, so what the suite asserts
/// never turns on how fast the host ran.
///
/// A stack whose deletion completed is no longer resolvable by name, which is the
/// `DELETE_COMPLETE` a client reads as the delete having finished.
async fn wait_for_status(
    router: &MultiServiceRouter,
    stack: &str,
    expected: &str,
) -> (String, String) {
    let deadline = Instant::now() + TERMINAL_DEADLINE;
    loop {
        let (code, body) = cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        if expected == DELETE_COMPLETE && code == 400 {
            return (DELETE_COMPLETE.to_string(), body);
        }
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        if reported == expected || Instant::now() >= deadline {
            return (reported, body);
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Submit a template and answer the `DescribeStacks` body of the stack once it reports
/// `expected`.
async fn create_and_settle(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
    expected: &str,
) -> String {
    let (status, body) = cloudformation(
        router,
        "CreateStack",
        &[("StackName", stack_name), ("TemplateBody", template)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack — every {NAMESPACE}* type is one a \
         template may declare — got {status} with body {body}"
    );
    assert!(
        !body.contains(UNRECOGNIZED_PREFIX),
        "case {case:?}: expected the declared types to be recognised, got {body}"
    );
    let (reached, described) = wait_for_status(router, stack_name, expected).await;
    if reached != expected {
        // What the stack REPORTED about each of its resources, so a row that does not reach the
        // status the rule states says which resource stopped it and why.
        let (_, events) =
            cloudformation(router, "DescribeStackEvents", &[("StackName", stack_name)]).await;
        let reasons = elements(&events, "ResourceStatusReason");
        assert_eq!(
            reached, expected,
            "case {case:?}: expected the stack to settle at {expected}, got {reached:?} with \
             reasons {reasons:?} and body {described}"
        );
    }
    described
}

/// The catalogue carries exactly the published AWS Elemental MediaPackage v2 namespace — every
/// type the reference publishes under it, and nothing else — and each of them is recognised.
#[test]
fn the_catalogue_carries_the_published_mediapackagev2_namespace() {
    let mut expected: Vec<&str> = PUBLISHED.to_vec();
    expected.sort_unstable();
    let mut actual: Vec<&str> = AWS_RESOURCE_TYPES
        .iter()
        .copied()
        .filter(|entry| entry.starts_with(NAMESPACE))
        .collect();
    actual.sort_unstable();
    assert_eq!(
        actual, expected,
        "case {NAMESPACE:?}: expected the catalogue to carry exactly the published types \
         {expected:?}, got {actual:?}"
    );
    for resource_type in PUBLISHED {
        assert!(
            is_recognized(resource_type),
            "case {resource_type:?}: expected a published type to be recognized, it is not"
        );
    }
}

/// Every published MediaPackage v2 type may be declared by each operation that submits a
/// template for deployment, in either body form: `CreateStack` answers with the stack it
/// created and the stack is recorded, `CreateChangeSet` answers with the change set it created.
#[tokio::test]
async fn every_published_mediapackagev2_type_may_be_declared() {
    let router = build_router();

    for resource_type in PUBLISHED {
        for (form, body) in [
            (
                "JSON",
                json!({ "Resources": { "Subject": { "Type": resource_type } } }).to_string(),
            ),
            (
                "YAML",
                ["Resources:", "  Subject:", &format!("    Type: {resource_type}"), ""].join("\n"),
            ),
        ] {
            let case = format!("{resource_type} declared in {form}");
            let resource = resource_type
                .rsplit("::")
                .next()
                .unwrap_or(resource_type)
                .to_ascii_lowercase();
            let stack_name = format!("mpv2-{}-{resource}", form.to_ascii_lowercase());

            let (status, answer) = cloudformation(
                &router,
                "CreateStack",
                &[("StackName", &stack_name), ("TemplateBody", &body)],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from CreateStack for a published resource \
                 type, got {status} with body {answer}"
            );
            let stack_id = opt_element(&answer, "StackId").unwrap_or_default();
            assert!(
                stack_id.contains(&format!(":stack/{stack_name}/")),
                "case {case:?}: expected CreateStack to answer with the stack's id, got \
                 {stack_id:?} in {answer}"
            );

            // The stack really is there: the reported defect created none at all.
            let (status, described) =
                cloudformation(&router, "DescribeStacks", &[("StackName", &stack_name)]).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected DescribeStacks to report the created stack, got \
                 {status} with body {described}"
            );

            let change_set_stack = format!("{stack_name}-change-set");
            let (status, answer) = cloudformation(
                &router,
                "CreateChangeSet",
                &[
                    ("StackName", &change_set_stack),
                    ("ChangeSetName", "a-change-set"),
                    ("ChangeSetType", "CREATE"),
                    ("TemplateBody", &body),
                ],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from CreateChangeSet for a published resource \
                 type, got {status} with body {answer}"
            );
            assert!(
                opt_element(&answer, "Id").is_some_and(|id| id.contains("changeSet/")),
                "case {case:?}: expected CreateChangeSet to answer with the change set's id, got \
                 body {answer}"
            );
        }
    }
}

/// A name the reference does NOT publish under this namespace is still refused, and the
/// refusal names exactly the type the body declared.
#[tokio::test]
async fn a_type_the_namespace_does_not_publish_is_still_refused() {
    let router = build_router();
    // The near misses: a plural, a wrong case, an invented resource, the namespace spelled as
    // the signing name, and the v1 namespace's own type under the v2 one.
    let unpublished = [
        "AWS::MediaPackageV2::Channels",
        "AWS::MediaPackageV2::Channelgroup",
        "AWS::MediaPackageV2::HarvestJob",
        "AWS::mediapackagev2::Channel",
        "AWS::MediaPackageV2::PackagingGroup",
    ];
    for (index, resource_type) in unpublished.into_iter().enumerate() {
        let case = format!("{resource_type} declared");
        assert!(
            !is_recognized(resource_type),
            "case {case:?}: expected an unpublished type to be unrecognized, it is not"
        );
        let body = json!({ "Resources": { "Subject": { "Type": resource_type } } }).to_string();
        let (status, answer) = cloudformation(
            &router,
            "CreateStack",
            &[
                ("StackName", &format!("mpv2-unpublished-{index}")),
                ("TemplateBody", &body),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for a type the reference does not publish, got \
             {status} with body {answer}"
        );
        assert!(
            answer.contains("ValidationError")
                && answer.contains(&format!("{UNRECOGNIZED_PREFIX}{resource_type}]")),
            "case {case:?}: expected the unrecognized-type refusal naming the declared type, \
             got {answer}"
        );
    }
}

/// One deploy row: the estate a stack declares, and the published values it is written with.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    /// The channel's `InputType`, a published value of that model's enum.
    input_type: &'static str,
    /// The endpoint's `ContainerType`, a published value of that model's enum.
    container_type: &'static str,
    /// How many origin endpoints the one channel carries, each with its own policy.
    endpoints: usize,
    /// Whether the body is written in YAML rather than JSON.
    yaml: bool,
}

const ROWS: &[Row] = &[
    // The issue's own estate: one channel group, one channel and one endpoint with its policy,
    // in JSON.
    Row {
        case: "HLS channel with one TS endpoint, JSON spelling",
        stack_name: "mpv2-estate-hls-ts",
        input_type: "HLS",
        container_type: "TS",
        endpoints: 1,
        yaml: false,
    },
    // The same rule over the other published values of both enums, a body in the other form,
    // and a channel carrying TWO endpoints: a channel holds a SET of endpoints, so each has to
    // be created and read back on its own.
    Row {
        case: "CMAF channel with two CMAF endpoints, YAML spelling",
        stack_name: "mpv2-estate-cmaf-pair",
        input_type: "CMAF",
        container_type: "CMAF",
        endpoints: 2,
        yaml: true,
    },
];

/// The manifest families an endpoint of `container_type` carries, and the one manifest declared
/// in each: "your origin endpoint needs to contain at least one manifest", and which families a
/// container serves is what that model's own `ValidationExceptionType` values state —
/// `TS_CONTAINER_TYPE_WITH_DASH_MANIFEST` and `TS_CONTAINER_TYPE_WITH_MSS_MANIFEST` keep a TS
/// endpoint to the HLS families, `CMAF_CONTAINER_TYPE_WITH_MSS_MANIFEST` adds DASH to them for
/// CMAF, and the three `ISM_CONTAINER_TYPE_WITH_*` values leave an ISM endpoint MSS alone.
///
/// A container value that model does not publish gets the HLS family, so a row that declares
/// one is refused on the VALUE rather than on the manifest set.
fn manifests_for(container_type: &str) -> Vec<(&'static str, Value)> {
    let hls = ("HlsManifests", json!([{"ManifestName": "index"}]));
    match container_type {
        "ISM" => vec![("MssManifests", json!([{"ManifestName": "index"}]))],
        "CMAF" => vec![
            hls,
            ("DashManifests", json!([{"ManifestName": "dash"}])),
        ],
        _ => vec![hls],
    }
}

/// The names a row's estate is built from, derived from the stack name so two rows never share
/// a channel group.
fn group_name(row: &Row) -> String {
    row.stack_name.replace('-', "_")
}

fn channel_name(row: &Row) -> String {
    format!("{}_channel", group_name(row))
}

fn endpoint_name(row: &Row, index: usize) -> String {
    format!("{}_endpoint_{index}", group_name(row))
}

/// The resource policy a row attaches, which is an IAM policy document declared as an OBJECT —
/// the spelling a template may use for any policy property.
fn policy_document(sid: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": sid,
            "Effect": "Allow",
            "Principal": "*",
            "Action": "mediapackagev2:GetObject",
        }],
    })
}

/// The template a row submits: the channel group, the channel in it with its policy, and one
/// origin endpoint per index with a policy of its own — each publishing its `Ref` as an output
/// of the same name, and each child declaring `DependsOn` its parent, which is what orders the
/// deployment.
fn template_of(row: &Row) -> String {
    let group = group_name(row);
    let channel = channel_name(row);
    let mut resources = serde_json::Map::new();
    let mut outputs = serde_json::Map::new();
    resources.insert(
        "Group".to_string(),
        json!({
            "Type": CHANNEL_GROUP,
            "Properties": {
                "ChannelGroupName": group,
                "Description": "the group the stack declares",
                "Tags": [{"Key": "estate", "Value": row.case}],
            },
        }),
    );
    resources.insert(
        "Channel".to_string(),
        json!({
            "Type": CHANNEL,
            "DependsOn": "Group",
            "Properties": {
                "ChannelGroupName": group,
                "ChannelName": channel,
                "InputType": row.input_type,
                "Description": "the channel the stack declares",
                "Tags": [{"Key": "estate", "Value": row.case}],
            },
        }),
    );
    resources.insert(
        "ChannelPolicy".to_string(),
        json!({
            "Type": CHANNEL_POLICY,
            "DependsOn": "Channel",
            "Properties": {
                "ChannelGroupName": group,
                "ChannelName": channel,
                "Policy": policy_document("channel"),
            },
        }),
    );
    outputs.insert("Group".to_string(), json!({"Value": {"Ref": "Group"}}));
    // One `Fn::GetAtt` over a value the OWNING service decides, so the suite can check the
    // attribute the stack publishes against what that service reports for the group.
    outputs.insert(
        "GroupEgress".to_string(),
        json!({"Value": {"Fn::GetAtt": ["Group", "EgressDomain"]}}),
    );
    outputs.insert("Channel".to_string(), json!({"Value": {"Ref": "Channel"}}));
    outputs.insert(
        "ChannelPolicy".to_string(),
        json!({"Value": {"Ref": "ChannelPolicy"}}),
    );
    for index in 0..row.endpoints {
        let endpoint = endpoint_name(row, index);
        let mut properties = serde_json::Map::new();
        properties.insert("ChannelGroupName".to_string(), json!(group));
        properties.insert("ChannelName".to_string(), json!(channel));
        properties.insert("OriginEndpointName".to_string(), json!(endpoint));
        properties.insert("ContainerType".to_string(), json!(row.container_type));
        properties.insert(
            "Description".to_string(),
            json!("the endpoint the stack declares"),
        );
        properties.insert(
            "Tags".to_string(),
            json!([{"Key": "estate", "Value": row.case}]),
        );
        for (family, manifests) in manifests_for(row.container_type) {
            properties.insert(family.to_string(), manifests);
        }
        resources.insert(
            format!("Endpoint{index}"),
            json!({
                "Type": ORIGIN_ENDPOINT,
                "DependsOn": "Channel",
                "Properties": Value::Object(properties),
            }),
        );
        resources.insert(
            format!("EndpointPolicy{index}"),
            json!({
                "Type": ORIGIN_ENDPOINT_POLICY,
                "DependsOn": format!("Endpoint{index}"),
                "Properties": {
                    "ChannelGroupName": group,
                    "ChannelName": channel,
                    "OriginEndpointName": endpoint,
                    "Policy": policy_document("endpoint"),
                },
            }),
        );
        outputs.insert(
            format!("Endpoint{index}"),
            json!({"Value": {"Ref": format!("Endpoint{index}")}}),
        );
        outputs.insert(
            format!("EndpointPolicy{index}"),
            json!({"Value": {"Ref": format!("EndpointPolicy{index}")}}),
        );
    }
    let body = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": Value::Object(resources),
        "Outputs": Value::Object(outputs),
    });
    if row.yaml {
        // A YAML template whose nodes are all plain mappings and scalars: JSON is a subset of
        // YAML 1.2, so the same document submitted with no `TemplateBody` form of its own is
        // read by the YAML path rather than the JSON one when it carries a YAML-only node. The
        // row's own body therefore carries one — a block mapping — which is what makes this a
        // genuinely different spelling.
        return yaml_body(&body);
    }
    body.to_string()
}

/// The same template written as YAML block mappings and sequences, which is the other form a
/// `TemplateBody` may be submitted in.
fn yaml_body(document: &Value) -> String {
    let mut lines = Vec::new();
    write_yaml(document, 0, &mut lines);
    lines.push(String::new());
    lines.join("\n")
}

/// Render one JSON node as YAML at `indent`, appending the lines it makes.
fn write_yaml(node: &Value, indent: usize, lines: &mut Vec<String>) {
    let pad = " ".repeat(indent);
    match node {
        Value::Object(members) => {
            for (key, value) in members {
                match value {
                    Value::Object(nested) if nested.is_empty() => {
                        lines.push(format!("{pad}{key}: {{}}"));
                    }
                    Value::Object(_) | Value::Array(_) => {
                        lines.push(format!("{pad}{key}:"));
                        write_yaml(value, indent + 2, lines);
                    }
                    _ => lines.push(format!("{pad}{key}: {}", yaml_scalar(value))),
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                match item {
                    Value::Object(_) | Value::Array(_) => {
                        lines.push(format!("{pad}-"));
                        write_yaml(item, indent + 2, lines);
                    }
                    _ => lines.push(format!("{pad}- {}", yaml_scalar(item))),
                }
            }
        }
        _ => lines.push(format!("{pad}{}", yaml_scalar(node))),
    }
}

/// One scalar as YAML: quoted, so a value that would otherwise read as a YAML keyword or a
/// number stays the string the template means.
fn yaml_scalar(value: &Value) -> String {
    match value {
        Value::String(text) => format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"")),
        other => other.to_string(),
    }
}

/// A stack declaring a MediaPackage v2 estate deploys: every resource is really made in that
/// service — which is what makes its own `Get…` resolve each of them — the stack publishes the
/// identifier that service addresses each resource by, the tags CloudFormation gives a named
/// resource are readable through that service's own tag read, and deleting the stack takes the
/// estate away again.
#[tokio::test]
async fn a_stack_deploys_a_mediapackagev2_estate() {
    for row in ROWS {
        let router = build_router();
        let case = row.case;
        let group = group_name(row);
        let channel = channel_name(row);

        // Before the stack, that service holds nothing under the names the template states.
        let (status, answered) =
            mediapackagev2(&router, "GET", &format!("/channelGroup/{group}"), None).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected no channel group before the stack, got {status} with \
             {answered}"
        );

        let described =
            create_and_settle(&router, case, row.stack_name, &template_of(row), CREATE_COMPLETE)
                .await;

        // What the stack publishes is the identifier that service addresses each resource by:
        // the ARN its own path makes for a named resource, and the names a policy is addressed
        // by for a policy — which is what the type's `Ref` returns and what the stack records
        // as the resource's physical id.
        let group_arn = mediapackagev2_arn(&format!("channelGroup/{group}"));
        let channel_arn = mediapackagev2_arn(&format!("channelGroup/{group}/channel/{channel}"));
        let mut expected: BTreeMap<String, String> = BTreeMap::new();
        expected.insert("Group".to_string(), group_arn.clone());
        expected.insert("Channel".to_string(), channel_arn.clone());
        expected.insert(
            "ChannelPolicy".to_string(),
            [group.as_str(), channel.as_str()].join(COMPOSITE_IDENTITY_SEPARATOR),
        );
        for index in 0..row.endpoints {
            let endpoint = endpoint_name(row, index);
            expected.insert(
                format!("Endpoint{index}"),
                mediapackagev2_arn(&format!(
                    "channelGroup/{group}/channel/{channel}/originEndpoint/{endpoint}"
                )),
            );
            expected.insert(
                format!("EndpointPolicy{index}"),
                [group.as_str(), channel.as_str(), endpoint.as_str()]
                    .join(COMPOSITE_IDENTITY_SEPARATOR),
            );
        }
        let (status, resources) = cloudformation(
            &router,
            "DescribeStackResources",
            &[("StackName", row.stack_name)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStackResources, got {status} with \
             {resources}"
        );
        assert_eq!(
            physical_ids_of(&resources),
            expected,
            "case {case:?}: expected each resource's physical id to be that identifier, got \
             {resources}"
        );

        // The estate really reached MediaPackage v2: that service's own reads resolve every
        // resource, and report the values the declaration asked for.
        let (status, reported_group) =
            mediapackagev2(&router, "GET", &format!("/channelGroup/{group}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetChannelGroup to resolve the created group, got {status} \
             with {reported_group}"
        );
        assert_eq!(
            reported_group.get("Arn").and_then(Value::as_str),
            Some(group_arn.as_str()),
            "case {case:?}: expected the group's own ARN to be the one the stack published, got \
             {reported_group}"
        );
        // The `EgressDomain` the stack publishes is that service's own: the `Fn::GetAtt` the
        // template reads it with resolves to the value the group reports rather than to a
        // stand-in.
        let egress = reported_group
            .get("EgressDomain")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            !egress.is_empty(),
            "case {case:?}: expected the group to report an EgressDomain, got {reported_group}"
        );
        let mut expected_outputs = expected.clone();
        expected_outputs.insert("GroupEgress".to_string(), egress.to_string());
        assert_eq!(
            outputs_of(&described),
            expected_outputs,
            "case {case:?}: expected each Ref to be the identifier MediaPackage v2 addresses \
             the resource by, and the GetAtt to be the group's own egress domain, got \
             {described}"
        );

        let (status, reported_channel) = mediapackagev2(
            &router,
            "GET",
            &format!("/channelGroup/{group}/channel/{channel}/"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetChannel to resolve the created channel, got {status} \
             with {reported_channel}"
        );
        assert_eq!(
            reported_channel.get("InputType").and_then(Value::as_str),
            Some(row.input_type),
            "case {case:?}: expected the channel's InputType to be the declared one, got \
             {reported_channel}"
        );
        // The tags CloudFormation gives a resource reach that service, so its own tag read on
        // the handle the stack published answers with them.
        let tags = reported_tags(&router, &channel_arn).await;
        assert_eq!(
            tags.get("estate").map(String::as_str),
            Some(case),
            "case {case:?}: expected the declared tag on the channel MediaPackage v2 holds, got \
             {tags:?}"
        );

        let (status, reported_policy) = mediapackagev2(
            &router,
            "GET",
            &format!("/channelGroup/{group}/channel/{channel}/policy"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetChannelPolicy to resolve the attached policy, got \
             {status} with {reported_policy}"
        );
        let attached = reported_policy
            .get("Policy")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            attached.contains("\"Sid\":\"channel\"") || attached.contains("\"Sid\": \"channel\""),
            "case {case:?}: expected the declared document to be the policy MediaPackage v2 \
             holds, got {attached:?}"
        );

        for index in 0..row.endpoints {
            let endpoint = endpoint_name(row, index);
            let (status, reported) = mediapackagev2(
                &router,
                "GET",
                &format!("/channelGroup/{group}/channel/{channel}/originEndpoint/{endpoint}"),
                None,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected GetOriginEndpoint to resolve {endpoint}, got {status} \
                 with {reported}"
            );
            assert_eq!(
                reported.get("ContainerType").and_then(Value::as_str),
                Some(row.container_type),
                "case {case:?}: expected {endpoint}'s ContainerType to be the declared one, got \
                 {reported}"
            );
            let (status, reported) = mediapackagev2(
                &router,
                "GET",
                &format!(
                    "/channelGroup/{group}/channel/{channel}/originEndpoint/{endpoint}/policy"
                ),
                None,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected GetOriginEndpointPolicy to resolve {endpoint}'s \
                 policy, got {status} with {reported}"
            );
        }

        // Deleting the stack takes the whole estate away: the children go before the parents
        // they depend on, which is the only order MediaPackage v2 accepts.
        let (status, deleted) =
            cloudformation(&router, "DeleteStack", &[("StackName", row.stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {deleted}"
        );
        let (reached, body) = wait_for_status(&router, row.stack_name, DELETE_COMPLETE).await;
        assert_eq!(
            reached, DELETE_COMPLETE,
            "case {case:?}: expected the stack to be deleted, got {reached:?} with body {body}"
        );
        let (status, answered) =
            mediapackagev2(&router, "GET", &format!("/channelGroup/{group}"), None).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected the channel group to be gone once the stack is, got \
             {status} with {answered}"
        );
    }
}

/// One refusal row: a published member of the estate declared with a value that is refused, and
/// which stage refuses it.
struct Refused {
    case: &'static str,
    stack_name: &'static str,
    /// The channel's declared `InputType`.
    input_type: &'static str,
    /// The endpoint's declared `ContainerType`.
    container_type: &'static str,
    /// Whether the endpoint declares a manifest at all. An endpoint with none "can serve
    /// nothing", which is MediaPackage v2's own refusal rather than a value its schema states a
    /// set for.
    manifests: bool,
    /// The logical id of the resource that must fail.
    failing: &'static str,
    /// The property the pre-deployment stage judges, for a row that stage refuses; the empty
    /// string for a row the OWNING SERVICE refuses.
    property: &'static str,
    /// The sentence the failure must carry.
    reason: &'static str,
}

const REFUSED: &[Refused] = &[
    // The sets each `reason` lists are the ones each type's registry schema states, which are
    // that service's own `InputType` and `ContainerType` enums in their declaration order
    // (`smithy_query(query="shape", shape="InputType,ContainerType",
    // model_path="services/service-com-amazonaws-mediapackagev2-mediapackagev2/smithy-model/\
    // com-amazonaws-mediapackagev2-mediapackagev2.json")`).
    //
    // The issue's own refusal: an input type that is no published value of that enum. The type's
    // registry schema states the set, so CloudFormation's own pre-deployment validation refuses
    // the declaration and nothing is asked of MediaPackage v2 at all.
    Refused {
        case: "a channel InputType that is no published value",
        stack_name: "mpv2-bad-input-type",
        input_type: "NOT_A_REAL_INPUT_TYPE",
        container_type: "TS",
        manifests: true,
        failing: "Channel",
        property: "InputType",
        reason: "NOT_A_REAL_INPUT_TYPE is not a valid enum value. Supported values: \
                 [HLS, CMAF, MULTIVIEW]",
    },
    // The same rule over a published value in the WRONG CASE: the set is its values, not their
    // spelling, so this is refused exactly like the invented one above.
    Refused {
        case: "a published InputType in the wrong case",
        stack_name: "mpv2-lowercase-input-type",
        input_type: "hls",
        container_type: "TS",
        manifests: true,
        failing: "Channel",
        property: "InputType",
        reason: "hls is not a valid enum value. Supported values: [HLS, CMAF, MULTIVIEW]",
    },
    // A different PROPERTY of a different type of the estate, whose schema states a set of its
    // own: the endpoint's container type.
    Refused {
        case: "an endpoint ContainerType that is no published value",
        stack_name: "mpv2-bad-container-type",
        input_type: "HLS",
        container_type: "DVD",
        manifests: true,
        failing: "Endpoint0",
        property: "ContainerType",
        reason: "DVD is not a valid enum value. Supported values: [TS, CMAF, ISM]",
    },
    // The OTHER class: a declaration whose every value its type's schema admits, refused by the
    // service that OWNS the resource. An endpoint with no manifest is that service's own
    // refusal — a rule about the request as a whole, which no value set could state — so the
    // group and the channel are really created first and the RESOURCE fails, which is what rolls
    // them back.
    Refused {
        case: "an endpoint declaring no manifest at all",
        stack_name: "mpv2-no-manifest",
        input_type: "HLS",
        container_type: "TS",
        manifests: false,
        failing: "Endpoint0",
        property: "",
        reason: "You've requested an origin endpoint without a manifest.",
    },
];

/// A declared value that is refused fails the RESOURCE and rolls the stack back — never with
/// the template-format error a type CloudFormation does not know is refused with. A value
/// outside the set the type's registry SCHEMA states is refused by CloudFormation's own
/// pre-deployment validation, which reports it as the validation result it is and asks nothing
/// of MediaPackage v2; anything else is that service's own refusal, quoted in the handler-error
/// reason its provider reports. Either way nothing of the estate is left behind.
#[tokio::test]
async fn a_value_mediapackagev2_refuses_rolls_the_stack_back() {
    for row in REFUSED {
        let router = build_router();
        let case = row.case;
        let plan = Row {
            case: row.case,
            stack_name: row.stack_name,
            input_type: row.input_type,
            container_type: row.container_type,
            endpoints: 1,
            yaml: false,
        };
        let group = group_name(&plan);
        let mut template = template_of(&plan);
        if !row.manifests {
            template = template_of_without_manifests(&plan);
        }
        let described =
            create_and_settle(&router, case, row.stack_name, &template, ROLLBACK_COMPLETE).await;
        assert!(
            outputs_of(&described).is_empty(),
            "case {case:?}: expected no output for an estate nothing created, got {described}"
        );

        let (_, events) =
            cloudformation(&router, "DescribeStackEvents", &[("StackName", row.stack_name)]).await;
        assert!(
            !events.contains(UNRECOGNIZED_PREFIX),
            "case {case:?}: expected no template-format error for types AWS publishes, got \
             {events}"
        );

        if row.property.is_empty() {
            // The OWNING service's refusal: its own sentence, quoted inside the resource
            // handler's message, under the `HandlerErrorCode` class a refusal of the request
            // falls in — reported on the resource that failed.
            let reasons = elements(&events, "ResourceStatusReason");
            assert!(
                reasons
                    .iter()
                    .any(|reason| reason.contains(row.reason)
                        && reason.contains(INVALID_REQUEST)),
                "case {case:?}: expected a failure reason carrying {:?} and {INVALID_REQUEST:?}, \
                 got {reasons:?}",
                row.reason
            );
            let reported = elements(&events, "LogicalResourceId");
            assert!(
                reported.iter().any(|id| id == row.failing),
                "case {case:?}: expected {:?} among the resources the events report, got \
                 {reported:?}",
                row.failing
            );
        } else {
            // CloudFormation's OWN pre-deployment validation: the operation's events carry one
            // validation result naming the validation, its status, the value and the set it had
            // to be in, at the path of the property that was judged.
            let results = validation_results(&router, row.stack_name).await;
            let expected = vec![vec![
                row.failing.to_string(),
                "PROPERTY_VALIDATION".to_string(),
                "FAILED".to_string(),
                "FAIL".to_string(),
                row.reason.to_string(),
                format!("/Resources/{}/Properties/{}", row.failing, row.property),
            ]];
            assert_eq!(
                results, expected,
                "case {case:?}: expected the validation results {expected:?}, got {results:?}"
            );
            // Nothing was attempted: the stack's event stream is about the STACK alone, so no
            // resource the template declared reports an event of its own.
            let reported: Vec<String> = elements(&events, "LogicalResourceId")
                .into_iter()
                .filter(|id| id != row.stack_name)
                .collect();
            assert!(
                reported.is_empty(),
                "case {case:?}: expected a declaration the schema refuses to leave every \
                 resource unattempted, got {reported:?}"
            );
        }

        // And nothing of the estate is left: whichever stage refused the declaration, the
        // rollback took down whatever had been created, so that service resolves none of it.
        let (status, answered) =
            mediapackagev2(&router, "GET", &format!("/channelGroup/{group}"), None).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected no channel group once the stack rolled back, got {status} \
             with {answered}"
        );
    }
}

/// The validation results one operation's own events carry, as the fields the detail is made of:
/// the resource that failed, which validation it failed, its status and failure mode, what
/// failed it and the path of the property that was judged.
async fn validation_results(router: &MultiServiceRouter, stack: &str) -> Vec<Vec<String>> {
    let (_, body) = cloudformation(router, "DescribeEvents", &[("StackName", stack)]).await;
    members_of(&body)
        .into_iter()
        .filter(|event| !elements(event, "ValidationName").is_empty())
        .map(|event| {
            [
                "LogicalResourceId",
                "ValidationName",
                "ValidationStatus",
                "ValidationFailureMode",
                "ValidationStatusReason",
                "ValidationPath",
            ]
            .iter()
            .map(|field| {
                elements(event, field)
                    .into_iter()
                    .next()
                    .unwrap_or_default()
            })
            .collect()
        })
        .collect()
}

/// A row's template with the endpoint's manifest set left out entirely: every other value is one
/// the types' schemas admit, so what refuses the declaration is MediaPackage v2's own rule that
/// "your origin endpoint needs to contain at least one manifest".
fn template_of_without_manifests(row: &Row) -> String {
    let body = template_of(row);
    let mut document: Value = serde_json::from_str(&body).expect("the template is JSON");
    let endpoint = &mut document["Resources"]["Endpoint0"]["Properties"];
    for (family, _) in manifests_for(row.container_type) {
        if let Some(properties) = endpoint.as_object_mut() {
            properties.remove(family);
        }
    }
    document.to_string()
}

/// The estate a changed declaration is deployed over.
const UPDATED: Row = Row {
    case: "an updated estate",
    stack_name: "mpv2-estate-updated",
    input_type: "HLS",
    container_type: "TS",
    endpoints: 1,
    yaml: false,
};

/// The description each resource of [`UPDATED`] carries after the change, and the `Sid` each
/// policy's document carries — so what the read-back asserts is a value only the UPDATE could
/// have put there.
const UPDATED_DESCRIPTION: &str = "the estate the second declaration asks for";
const UPDATED_CHANNEL_POLICY_SID: &str = "channel-after-the-update";
const UPDATED_ENDPOINT_POLICY_SID: &str = "endpoint-after-the-update";

/// The CDN authorization the changed endpoint policy adds: a secret of this account and Region
/// and the role MediaPackage reads it through, which is the form
/// `CdnAuthConfiguration$CdnIdentifierSecretArns` and `$SecretsRoleArn` each require. The
/// partition, Region and account come from the request and the caller, never from a recorded
/// run.
fn cdn_auth_configuration() -> Value {
    json!({
        "CdnIdentifierSecretArns": [
            format!("arn:aws:secretsmanager:{REGION}:{ACCOUNT}:secret:mpv2-cdn-identifier")
        ],
        "SecretsRoleArn": format!("arn:aws:iam::{ACCOUNT}:role/MediaPackageCdnAuthorization"),
    })
}

/// [`UPDATED`]'s template with every property its types' own updates take changed: a new
/// description on the group, the channel and the endpoint, a new document on each policy, and
/// the CDN authorization the endpoint policy did not carry before.
///
/// None of those is a replacement property of its type, so the deployment applies each one to
/// the resource the first deploy created rather than making a new one.
fn updated_template() -> String {
    let body = template_of(&UPDATED);
    let mut document: Value = serde_json::from_str(&body).expect("the template is JSON");
    for logical_id in ["Group", "Channel", "Endpoint0"] {
        document["Resources"][logical_id]["Properties"]["Description"] =
            json!(UPDATED_DESCRIPTION);
    }
    document["Resources"]["ChannelPolicy"]["Properties"]["Policy"] =
        policy_document(UPDATED_CHANNEL_POLICY_SID);
    document["Resources"]["EndpointPolicy0"]["Properties"]["Policy"] =
        policy_document(UPDATED_ENDPOINT_POLICY_SID);
    document["Resources"]["EndpointPolicy0"]["Properties"]["CdnAuthConfiguration"] =
        cdn_auth_configuration();
    document.to_string()
}

/// Run a drift detection over `stack` and answer the drift status each of its resources is
/// reported in, once the stack reports `expected` — looked at again until it does or
/// [`TERMINAL_DEADLINE`] passes, so what the suite asserts never turns on how fast the host ran.
async fn detected_drift(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    expected: &str,
) -> BTreeMap<String, String> {
    let (status, body) = cloudformation(router, "DetectStackDrift", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DetectStackDrift, got {status} with {body}"
    );
    let deadline = Instant::now() + TERMINAL_DEADLINE;
    loop {
        let (_, described) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        let reported = opt_element(&described, "StackDriftStatus").unwrap_or_default();
        if reported == expected || Instant::now() >= deadline {
            let (_, resources) =
                cloudformation(router, "DescribeStackResources", &[("StackName", stack)]).await;
            let per_resource: BTreeMap<String, String> = elements(&resources, "LogicalResourceId")
                .into_iter()
                .zip(elements(&resources, "StackResourceDriftStatus"))
                .collect();
            assert_eq!(
                reported, expected,
                "case {case:?}: expected the stack to report {expected}, got {reported:?} with \
                 per-resource statuses {per_resource:?}"
            );
            return per_resource;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A changed declaration is APPLIED to the estate the first deploy created — each resource
/// through the one call of that service that changes a resource of its kind — and the stack's
/// drift detection reads the estate back from MediaPackage v2: in step with the template while
/// nothing has moved, and reporting the resource as `DELETED` once that service no longer holds
/// it.
#[tokio::test]
async fn an_updated_declaration_reaches_the_estate_and_drift_is_read_from_it() {
    let router = build_router();
    let case = UPDATED.case;
    let group = group_name(&UPDATED);
    let channel = channel_name(&UPDATED);
    let endpoint = endpoint_name(&UPDATED, 0);
    let channel_path = format!("/channelGroup/{group}/channel/{channel}");
    let endpoint_path = format!("{channel_path}/originEndpoint/{endpoint}");

    create_and_settle(
        &router,
        case,
        UPDATED.stack_name,
        &template_of(&UPDATED),
        CREATE_COMPLETE,
    )
    .await;

    let (status, body) = cloudformation(
        &router,
        "UpdateStack",
        &[
            ("StackName", UPDATED.stack_name),
            ("TemplateBody", &updated_template()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with body {body}"
    );
    let (reached, described) =
        wait_for_status(&router, UPDATED.stack_name, "UPDATE_COMPLETE").await;
    assert_eq!(
        reached, "UPDATE_COMPLETE",
        "case {case:?}: expected the update to complete, got {reached:?} with body {described}"
    );

    // Every change reached the resource the first deploy created, which is what that service's
    // own reads now report for it.
    for (what, uri) in [
        ("the group", format!("/channelGroup/{group}")),
        ("the channel", format!("{channel_path}/")),
        ("the endpoint", endpoint_path.clone()),
    ] {
        let (status, reported) = mediapackagev2(&router, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {what} to resolve after the update, got {status} with \
             {reported}"
        );
        assert_eq!(
            reported.get("Description").and_then(Value::as_str),
            Some(UPDATED_DESCRIPTION),
            "case {case:?}: expected {what} to carry the description the update declared, got \
             {reported}"
        );
    }
    for (what, uri, sid) in [
        (
            "the channel policy",
            format!("{channel_path}/policy"),
            UPDATED_CHANNEL_POLICY_SID,
        ),
        (
            "the endpoint policy",
            format!("{endpoint_path}/policy"),
            UPDATED_ENDPOINT_POLICY_SID,
        ),
    ] {
        let (status, reported) = mediapackagev2(&router, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {what} to resolve after the update, got {status} with \
             {reported}"
        );
        let attached = reported
            .get("Policy")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            attached.contains(sid),
            "case {case:?}: expected {what} to be the document the update declared ({sid:?}), \
             got {attached:?}"
        );
    }
    // The endpoint policy's CDN authorization travelled with the re-put: a policy is re-put
    // whole, so a property the declaration states beside the document has to reach that service
    // rather than being dropped.
    let (_, reported) =
        mediapackagev2(&router, "GET", &format!("{endpoint_path}/policy"), None).await;
    assert_eq!(
        reported.get("CdnAuthConfiguration"),
        Some(&cdn_auth_configuration()),
        "case {case:?}: expected the endpoint policy to carry the CDN authorization the update \
         declared, got {reported}"
    );

    // The drift detection reads every resource back from MediaPackage v2: nothing has moved, so
    // each one is in step with the template the stack holds.
    let in_step = detected_drift(&router, case, UPDATED.stack_name, "IN_SYNC").await;
    for logical_id in [
        "Group",
        "Channel",
        "ChannelPolicy",
        "Endpoint0",
        "EndpointPolicy0",
    ] {
        assert_eq!(
            in_step.get(logical_id).map(String::as_str),
            Some("IN_SYNC"),
            "case {case:?}: expected {logical_id} to be read back in step with the template, got \
             {in_step:?}"
        );
    }

    // ...and once that service no longer holds the endpoint, the detection reports exactly that
    // — the drift read is the owning service's own, not CloudFormation's record of what it made.
    let (status, deleted) = mediapackagev2(&router, "DELETE", &endpoint_path, None).await;
    assert!(
        (200..300).contains(&status),
        "case {case:?}: expected MediaPackage v2 to delete the endpoint out of band, got \
         {status} with {deleted}"
    );
    let drifted = detected_drift(&router, case, UPDATED.stack_name, "DRIFTED").await;
    for logical_id in ["Endpoint0", "EndpointPolicy0"] {
        assert_eq!(
            drifted.get(logical_id).map(String::as_str),
            Some("DELETED"),
            "case {case:?}: expected {logical_id} to be reported deleted, got {drifted:?}"
        );
    }
    assert_eq!(
        drifted.get("Group").map(String::as_str),
        Some("IN_SYNC"),
        "case {case:?}: expected the group nobody touched to stay in step, got {drifted:?}"
    );
}
