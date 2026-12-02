// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares an Amazon EventBridge CONNECTION, API DESTINATION,
//! ARCHIVE or GLOBAL ENDPOINT really creates it in EventBridge, and the stack publishes what
//! that service holds for it.
//!
//! The rule under test: **a resource type a stack declares is created in the service that owns
//! it, under the name the stack reports for that resource — so every value the type publishes
//! is the one that service answers for it, a declaration naming a resource of another type
//! that is not there FAILS the resource rather than completing the stack, and deleting the
//! stack removes it there.** Two crates have to agree for that to hold (CloudFormation makes
//! the calls, EventBridge serves them), so the suite lives here rather than in either one.
//!
//! The rows differ along what the rule generalises over: which of the four types the stack
//! declares, whether the identifier the type publishes is one EventBridge MINTS (a connection's
//! and an api destination's ARN, both carrying an identifier of that service's own beneath the
//! resource's name) or one built from the resource's name (an archive's and an endpoint's ARN),
//! which intrinsic resolves the resource another resource of the same stack depends on
//! (`Fn::GetAtt … Arn`), whether the template is JSON or YAML, and which Region the stack is
//! deployed in.
//!
//! Every expected value is computed here from what the row declares, never read back out of
//! the answer being checked — except each resource's physical id, which is what the stack
//! reports for the resource and what EventBridge is then asked to resolve.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::time::Instant;

// The awsQuery form encoder and the XML readers this crate writes ONCE
// (`tests/all/query_wire.rs`).
use super::query_wire::{form_encode, opt_element, outputs_of, physical_ids_of};

/// How long a stack operation is given to leave `*_IN_PROGRESS`.
///
/// The wait below is on the CONDITION — it looks again until the stack has settled — so this
/// is only the point at which nothing settled it at all. Generous, so a loaded host cannot
/// decide the outcome.
const SETTLE_DEADLINE: Duration = Duration::from_secs(30);

/// How long between two looks at a stack, or a resource, that has not settled yet.
const SETTLE_INTERVAL: Duration = Duration::from_millis(50);

/// The account id every ARN this emulator mints carries.
const ACCOUNT_ID: &str = "000000000000";

/// The error code Amazon EventBridge answers for a resource it does not hold.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The emulator with the three services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them: CloudFormation makes the calls, EventBridge serves
/// them, and AWS Secrets Manager holds the secret a connection's credentials live in — which is
/// what makes a connection's published `SecretArn` a secret that really exists.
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
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which
/// is what routes the request and what each handler reads its Region from. The signature is
/// never checked: this router runs with request authentication off.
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
        .header("host", format!("cloudformation.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation", region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = String::from_utf8_lossy(response.body()).to_string();
    (status, payload)
}

/// Call one Amazon EventBridge operation (`sigv4Name: events`, service shape `AWSEvents`,
/// which speaks `awsJson1_1`).
async fn events(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    request: &Value,
) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("events.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSEvents.{operation}"))
        .header("authorization", authorization("events", region))
        .body(Bytes::from(request.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let payload: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, payload)
}

/// The error code an awsJson answer carries, as a client branches on it.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .map(|code| code.rsplit('#').next().unwrap_or(code).to_string())
        .unwrap_or_default()
}

/// One reported member as the text a template value is: a string as it stands, any other
/// scalar as it is written on the wire, and a member the answer does not carry as nothing.
fn reported_text(answered: &Value, member: &str) -> String {
    match answered.get(member) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// One EventBridge request whose whole body is the resource's name, under the member that
/// read takes it in (`Name`, or an archive's `ArchiveName`).
fn named_request(member: &str, name: &str) -> Value {
    let mut request = serde_json::Map::new();
    request.insert(member.to_string(), Value::String(name.to_string()));
    Value::Object(request)
}

/// The `DescribeStacks` answer for `stack_name` once its operation has left
/// `*_IN_PROGRESS`, or a panic when nothing settled it inside [`SETTLE_DEADLINE`].
async fn settled_stack(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    stack_name: &str,
) -> String {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, described) =
            cloudformation(router, region, "DescribeStacks", &[("StackName", stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with body \
             {described}"
        );
        let reached = opt_element(&described, "StackStatus").unwrap_or_default();
        if !reached.ends_with("_IN_PROGRESS") {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {stack_name} was still {reached:?} after {SETTLE_DEADLINE:?}, so \
             nothing settled it: {described}"
        );
        tokio::time::sleep(SETTLE_INTERVAL).await;
    }
}

/// How a published value is judged. Every form is computed from the row's own Region and the
/// account id this emulator mints, never read out of the answer being checked.
enum Check {
    /// Exactly this text.
    Literal(&'static str),
    /// Exactly the ARN `arn:aws:events:<region>:<account>:<path>`, this being the path.
    EventsArn(&'static str),
    /// An ARN of that form whose resource path EventBridge extends with an identifier of its
    /// own: it begins with this path and carries a non-empty remainder after it.
    MintedEventsArn(&'static str),
    /// A secret of AWS Secrets Manager in the row's Region.
    SecretArn,
    /// Some value — used where only EventBridge can say what it is (the subdomain it mints for
    /// a global endpoint, the address it publishes one at).
    NonEmpty,
}

/// Judge one published value against what the rule says it must be.
fn judge(case: &str, what: &str, value: &str, region: &str, check: &Check) {
    match check {
        Check::Literal(expected) => assert_eq!(
            value, *expected,
            "case {case:?}: expected {what} to be {expected:?}, got {value:?}"
        ),
        Check::EventsArn(path) => {
            let expected = format!("arn:aws:events:{region}:{ACCOUNT_ID}:{path}");
            assert_eq!(
                value, expected,
                "case {case:?}: expected {what} to be the ARN EventBridge mints \
                 ({expected:?}), got {value:?}"
            );
        }
        Check::MintedEventsArn(path) => {
            let prefix = format!("arn:aws:events:{region}:{ACCOUNT_ID}:{path}");
            assert!(
                value.starts_with(&prefix) && value.len() > prefix.len(),
                "case {case:?}: expected {what} to be an ARN under {prefix:?} carrying the \
                 identifier EventBridge minted, got {value:?}"
            );
        }
        Check::SecretArn => {
            let prefix = format!("arn:aws:secretsmanager:{region}:{ACCOUNT_ID}:secret:");
            assert!(
                value.starts_with(&prefix) && value.len() > prefix.len(),
                "case {case:?}: expected {what} to be a secret of AWS Secrets Manager under \
                 {prefix:?}, got {value:?}"
            );
        }
        Check::NonEmpty => assert!(
            !value.is_empty(),
            "case {case:?}: expected {what} to carry the value EventBridge reports, got nothing"
        ),
    }
}

/// One resource of a row: the logical id the template declares it under, the name it declares
/// for it, and the EventBridge read that must resolve it — the operation and the member that
/// read takes the name under.
struct Resource {
    logical_id: &'static str,
    declared_name: &'static str,
    read: &'static str,
    name_member: &'static str,
}

/// One row of the table: a template, and what the rule says EventBridge must then hold for the
/// resources it declares and what the stack must publish for them.
struct Row {
    case: &'static str,
    /// The Region the stack is deployed in, and so the Region its resources live in.
    region: &'static str,
    /// The stack's name, unique across this suite.
    stack_name: &'static str,
    /// The template body, in the form the row writes it (JSON or YAML).
    template: fn() -> String,
    /// Every resource the stack declares, each read back through the service that owns it.
    resources: &'static [Resource],
    /// What each read must report: the resource's logical id, the member, and the form the
    /// value must have.
    reported: &'static [(&'static str, &'static str, Check)],
    /// What the stack must PUBLISH: each output key, and the resource member its value must be
    /// — so an output carries what the owning service holds rather than a value of its own,
    /// and no output is reported without one.
    published: &'static [(&'static str, &'static str, &'static str)],
}

const ROWS: &[Row] = &[
    Row {
        case: "a connection and the api destination it authorizes",
        region: "us-west-2",
        stack_name: "events-connection-destination",
        template: || {
            json!({
                "AWSTemplateFormatVersion": "2010-09-09",
                "Resources": {
                    "Conn": {
                        "Type": "AWS::Events::Connection",
                        "Properties": {
                            "Name": "events-stack-connection",
                            "Description": "the stack's own authorization",
                            "AuthorizationType": "API_KEY",
                            "AuthParameters": {
                                "ApiKeyAuthParameters": {
                                    "ApiKeyName": "x-api-key",
                                    "ApiKeyValue": "a-key-value"
                                }
                            }
                        }
                    },
                    "Dest": {
                        "Type": "AWS::Events::ApiDestination",
                        "Properties": {
                            "Name": "events-stack-destination",
                            "ConnectionArn": { "Fn::GetAtt": ["Conn", "Arn"] },
                            "InvocationEndpoint": "https://example.test/hook",
                            "HttpMethod": "POST",
                            "InvocationRateLimitPerSecond": 10
                        }
                    }
                },
                "Outputs": {
                    "ConnRef": { "Value": { "Ref": "Conn" } },
                    "ConnArn": { "Value": { "Fn::GetAtt": ["Conn", "Arn"] } },
                    "ConnSecretArn": { "Value": { "Fn::GetAtt": ["Conn", "SecretArn"] } },
                    "DestRef": { "Value": { "Ref": "Dest" } },
                    "DestArn": { "Value": { "Fn::GetAtt": ["Dest", "Arn"] } }
                }
            })
            .to_string()
        },
        resources: &[
            Resource {
                logical_id: "Conn",
                declared_name: "events-stack-connection",
                read: "DescribeConnection",
                name_member: "Name",
            },
            Resource {
                logical_id: "Dest",
                declared_name: "events-stack-destination",
                read: "DescribeApiDestination",
                name_member: "Name",
            },
        ],
        reported: &[
            ("Conn", "Name", Check::Literal("events-stack-connection")),
            (
                "Conn",
                "Description",
                Check::Literal("the stack's own authorization"),
            ),
            ("Conn", "AuthorizationType", Check::Literal("API_KEY")),
            (
                "Conn",
                "ConnectionArn",
                Check::MintedEventsArn("connection/events-stack-connection/"),
            ),
            ("Conn", "SecretArn", Check::SecretArn),
            ("Dest", "Name", Check::Literal("events-stack-destination")),
            (
                "Dest",
                "ApiDestinationArn",
                Check::MintedEventsArn("api-destination/events-stack-destination/"),
            ),
            // The destination is bound to the connection of the same stack, which its
            // declaration resolved through that connection's `Fn::GetAtt … Arn`.
            (
                "Dest",
                "ConnectionArn",
                Check::MintedEventsArn("connection/events-stack-connection/"),
            ),
            (
                "Dest",
                "InvocationEndpoint",
                Check::Literal("https://example.test/hook"),
            ),
            ("Dest", "HttpMethod", Check::Literal("POST")),
            (
                "Dest",
                "InvocationRateLimitPerSecond",
                Check::Literal("10"),
            ),
        ],
        published: &[
            ("ConnRef", "Conn", "Name"),
            ("ConnArn", "Conn", "ConnectionArn"),
            ("ConnSecretArn", "Conn", "SecretArn"),
            ("DestRef", "Dest", "Name"),
            ("DestArn", "Dest", "ApiDestinationArn"),
        ],
    },
    Row {
        case: "a YAML archive of the event bus the same stack declares",
        region: "eu-west-1",
        stack_name: "events-bus-archive",
        template: || {
            [
                "Resources:",
                "  Bus:",
                "    Type: AWS::Events::EventBus",
                "    Properties:",
                "      Name: events-archived-bus",
                "  Archive:",
                "    Type: AWS::Events::Archive",
                "    Properties:",
                "      ArchiveName: events-bus-record",
                "      Description: everything the bus routes",
                "      EventSourceArn: !GetAtt Bus.Arn",
                "      RetentionDays: 7",
                "      EventPattern:",
                "        source:",
                "          - app.orders",
                "Outputs:",
                "  BusArn:",
                "    Value: !GetAtt Bus.Arn",
                "  ArchiveRef:",
                "    Value: !Ref Archive",
                "  ArchiveArn:",
                "    Value: !GetAtt Archive.Arn",
                "",
            ]
            .join("\n")
        },
        resources: &[
            Resource {
                logical_id: "Bus",
                declared_name: "events-archived-bus",
                read: "DescribeEventBus",
                name_member: "Name",
            },
            Resource {
                logical_id: "Archive",
                declared_name: "events-bus-record",
                read: "DescribeArchive",
                name_member: "ArchiveName",
            },
        ],
        reported: &[
            (
                "Bus",
                "Arn",
                Check::EventsArn("event-bus/events-archived-bus"),
            ),
            (
                "Archive",
                "ArchiveName",
                Check::Literal("events-bus-record"),
            ),
            (
                "Archive",
                "ArchiveArn",
                Check::EventsArn("archive/events-bus-record"),
            ),
            // The archive records the bus of the same stack, which its declaration resolved
            // through that bus's `Fn::GetAtt … Arn`.
            (
                "Archive",
                "EventSourceArn",
                Check::EventsArn("event-bus/events-archived-bus"),
            ),
            (
                "Archive",
                "Description",
                Check::Literal("everything the bus routes"),
            ),
            ("Archive", "RetentionDays", Check::Literal("7")),
            // The pattern reaches EventBridge as the JSON text that call takes, where the
            // template declares the document itself.
            ("Archive", "EventPattern", Check::NonEmpty),
        ],
        published: &[
            ("BusArn", "Bus", "Arn"),
            ("ArchiveRef", "Archive", "ArchiveName"),
            ("ArchiveArn", "Archive", "ArchiveArn"),
        ],
    },
    Row {
        case: "a global endpoint over the stack's bus and its counterpart Region",
        region: "us-east-1",
        stack_name: "events-global-endpoint",
        template: || {
            json!({
                "Resources": {
                    "Bus": {
                        "Type": "AWS::Events::EventBus",
                        "Properties": { "Name": "events-endpoint-bus" }
                    },
                    "Endpoint": {
                        "Type": "AWS::Events::Endpoint",
                        "Properties": {
                            "Name": "events-stack-endpoint",
                            "Description": "the pair behind one address",
                            "EventBuses": [
                                { "EventBusArn": { "Fn::GetAtt": ["Bus", "Arn"] } },
                                {
                                    "EventBusArn":
                                        "arn:aws:events:us-west-2:000000000000:event-bus/events-endpoint-bus"
                                }
                            ],
                            "ReplicationConfig": { "State": "DISABLED" },
                            "RoutingConfig": {
                                "FailoverConfig": {
                                    "Primary": {
                                        "HealthCheck":
                                            "arn:aws:route53:::healthcheck/abcdef12-3456-7890-abcd-ef1234567890"
                                    },
                                    "Secondary": { "Route": "us-west-2" }
                                }
                            }
                        }
                    }
                },
                "Outputs": {
                    "EndpointRef": { "Value": { "Ref": "Endpoint" } },
                    "EndpointArn": { "Value": { "Fn::GetAtt": ["Endpoint", "Arn"] } },
                    "EndpointId": { "Value": { "Fn::GetAtt": ["Endpoint", "EndpointId"] } },
                    "EndpointUrl": { "Value": { "Fn::GetAtt": ["Endpoint", "EndpointUrl"] } },
                    "EndpointState": { "Value": { "Fn::GetAtt": ["Endpoint", "State"] } }
                }
            })
            .to_string()
        },
        resources: &[
            Resource {
                logical_id: "Bus",
                declared_name: "events-endpoint-bus",
                read: "DescribeEventBus",
                name_member: "Name",
            },
            Resource {
                logical_id: "Endpoint",
                declared_name: "events-stack-endpoint",
                read: "DescribeEndpoint",
                name_member: "Name",
            },
        ],
        reported: &[
            ("Endpoint", "Name", Check::Literal("events-stack-endpoint")),
            (
                "Endpoint",
                "Arn",
                Check::EventsArn("endpoint/events-stack-endpoint"),
            ),
            (
                "Endpoint",
                "Description",
                Check::Literal("the pair behind one address"),
            ),
            // The endpoint is held open until EventBridge reports it serving, so the state the
            // stack completed on is the one that service serves events in.
            ("Endpoint", "State", Check::Literal("ACTIVE")),
            ("Endpoint", "EndpointId", Check::NonEmpty),
            ("Endpoint", "EndpointUrl", Check::NonEmpty),
        ],
        published: &[
            ("EndpointRef", "Endpoint", "Name"),
            ("EndpointArn", "Endpoint", "Arn"),
            ("EndpointId", "Endpoint", "EndpointId"),
            ("EndpointUrl", "Endpoint", "EndpointUrl"),
            ("EndpointState", "Endpoint", "State"),
        ],
    },
];

/// Every row: the stack completes, every resource it declared is one EventBridge answers with
/// under the name the stack reports, every value the stack publishes is the one that service
/// holds, and deleting the stack removes each resource there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stack_provisions_the_eventbridge_resources_its_template_declares() {
    let router = build_router();

    for row in ROWS {
        let case = row.case;
        let region = row.region;
        let template = (row.template)();

        let (status, body) = cloudformation(
            &router,
            region,
            "CreateStack",
            &[
                ("StackName", row.stack_name),
                ("TemplateBody", &template),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );

        let described = settled_stack(&router, region, case, row.stack_name).await;
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: expected the stack to reach CREATE_COMPLETE, got {described}"
        );

        // Each resource's physical id is the name the template declared, which is what `Ref`
        // returns and what every EventBridge call on the resource takes.
        let (status, resources) = cloudformation(
            &router,
            region,
            "DescribeStackResources",
            &[("StackName", row.stack_name)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStackResources, got {status} with \
             body {resources}"
        );
        let identifiers = physical_ids_of(&resources);
        let mut answered: BTreeMap<&str, Value> = BTreeMap::new();
        for resource in row.resources {
            let physical = identifiers
                .get(resource.logical_id)
                .cloned()
                .unwrap_or_default();
            assert_eq!(
                physical, resource.declared_name,
                "case {case:?}: expected {}'s physical id to be the declared name {:?}, got \
                 {physical:?} in {resources}",
                resource.logical_id, resource.declared_name
            );
            let (status, read) = events(
                &router,
                region,
                resource.read,
                &named_request(resource.name_member, &physical),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from {} on the name the stack reported for \
                 {}, got {status} with body {read}",
                resource.read, resource.logical_id
            );
            answered.insert(resource.logical_id, read);
        }

        // What EventBridge reports for each resource is what the declaration asked for, and
        // the identifiers it minted have the form that service mints.
        for (logical_id, member, check) in row.reported {
            let read = answered.get(logical_id).cloned().unwrap_or(Value::Null);
            let value = reported_text(&read, member);
            judge(
                case,
                &format!("{logical_id}'s reported {member}"),
                &value,
                region,
                check,
            );
        }

        // Every output the template declares carries a VALUE, and that value is the one the
        // owning service holds — never a stand-in for an identifier nobody asked for.
        let outputs = outputs_of(&described);
        for (key, logical_id, member) in row.published {
            let read = answered.get(logical_id).cloned().unwrap_or(Value::Null);
            let expected = reported_text(&read, member);
            assert!(
                !expected.is_empty(),
                "case {case:?}: expected EventBridge to report {member} for {logical_id}, got \
                 {read}"
            );
            assert_eq!(
                outputs.get(*key),
                Some(&expected),
                "case {case:?}: expected output {key:?} to be the {member} EventBridge holds \
                 for {logical_id} ({expected:?}), got {:?} in {described}",
                outputs.get(*key)
            );
        }

        // Deleting the stack removes each resource in the service that holds it.
        let (status, body) = cloudformation(
            &router,
            region,
            "DeleteStack",
            &[("StackName", row.stack_name)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {body}"
        );
        for resource in row.resources {
            let (status, gone) = resource_gone(&router, region, case, resource).await;
            assert_eq!(
                (status, error_code(&gone).as_str()),
                (400, RESOURCE_NOT_FOUND),
                "case {case:?}: expected {} to answer 400 {RESOURCE_NOT_FOUND} once the stack \
                 deleted {}, got {status} with body {gone}",
                resource.read,
                resource.logical_id
            );
        }
    }
}

/// The read of `resource` once EventBridge no longer holds it, or the last answer read when
/// nothing removed it inside [`SETTLE_DEADLINE`].
///
/// A stack's deletion walks its resources, so the resource is gone once that walk has reached
/// it: what is waited for is the CONDITION, looked at again until it holds, and the deadline is
/// only the point at which nothing performed the delete at all.
async fn resource_gone(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    resource: &Resource,
) -> (u16, Value) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    let request = named_request(resource.name_member, resource.declared_name);
    loop {
        let answered = events(router, region, resource.read, &request).await;
        if answered.0 != 200 {
            return answered;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: EventBridge still held {} after {SETTLE_DEADLINE:?}, so the \
             stack's deletion never removed it: {:?}",
            resource.declared_name,
            answered.1
        );
        tokio::time::sleep(SETTLE_INTERVAL).await;
    }
}

/// One row of the refusal table: a declaration the owning service REFUSES, and the resource of
/// this stack that must therefore fail.
struct Refused {
    case: &'static str,
    stack_name: &'static str,
    /// The resource the stack declares, its logical id, and the name it declares for it.
    logical_id: &'static str,
    declared_name: &'static str,
    /// The template body.
    template: fn() -> String,
    /// The read that must go on answering that EventBridge holds no such resource.
    read: &'static str,
    name_member: &'static str,
    /// The sentence EventBridge words for what it refused, which the failed resource's reason
    /// must carry.
    expected_detail: &'static str,
    /// The `HandlerErrorCode` class the failure is reported under.
    ///
    /// Each type's own provider decides it, which is why it is a per-row value: a provider that
    /// MAPS the owning service's exception reports the class that exception's code falls in —
    /// including for a resource the declaration merely names, which is what the recorded reason
    /// of a missing-connection api destination carries (`HandlerErrorCode: NotFound`) — while
    /// the `AWS::Events::Rule` provider maps none of them and is recorded reporting even a
    /// refusal of the REQUEST as a service that failed.
    expected_class: &'static str,
}

/// The connection ARN the first row below names: well formed (`ConnectionArn`'s own pattern)
/// and a connection nobody created.
const UNKNOWN_CONNECTION_ARN: &str =
    "arn:aws:events:us-east-2:000000000000:connection/no-such-connection/0123abcd-4567-89ef-0123-456789abcdef";

/// The event bus ARN the second row names: well formed and a bus nobody created.
const UNKNOWN_BUS_ARN: &str = "arn:aws:events:us-east-2:000000000000:event-bus/no-such-bus";

const REFUSED: &[Refused] = &[
    Refused {
        case: "an api destination naming a connection nobody created",
        stack_name: "events-destination-no-connection",
        logical_id: "Dest",
        declared_name: "events-orphan-destination",
        template: || {
            json!({
                "Resources": {
                    "Dest": {
                        "Type": "AWS::Events::ApiDestination",
                        "Properties": {
                            "Name": "events-orphan-destination",
                            "ConnectionArn": UNKNOWN_CONNECTION_ARN,
                            "InvocationEndpoint": "https://example.test/hook",
                            "HttpMethod": "POST"
                        }
                    }
                }
            })
            .to_string()
        },
        read: "DescribeApiDestination",
        name_member: "Name",
        expected_detail: "arn:aws:events:us-east-2:000000000000:connection/no-such-connection/0123abcd-4567-89ef-0123-456789abcdef",
        // EventBridge answers its own missing-resource exception, which this type's provider
        // maps: the class is the one that code falls in.
        expected_class: "NotFound",
    },
    Refused {
        case: "an archive naming an event bus nobody created",
        stack_name: "events-archive-no-bus",
        logical_id: "Archive",
        declared_name: "events-orphan-archive",
        template: || {
            json!({
                "Resources": {
                    "Archive": {
                        "Type": "AWS::Events::Archive",
                        "Properties": {
                            "ArchiveName": "events-orphan-archive",
                            "EventSourceArn": UNKNOWN_BUS_ARN
                        }
                    }
                }
            })
            .to_string()
        },
        read: "DescribeArchive",
        name_member: "ArchiveName",
        expected_detail: "Event bus no-such-bus does not exist.",
        // The same exception, from the same provider family, under the same class.
        expected_class: "NotFound",
    },
    Refused {
        case: "a rule whose schedule expression EventBridge does not accept",
        stack_name: "events-rule-bad-schedule",
        logical_id: "Rule",
        declared_name: "events-unschedulable-rule",
        template: || {
            json!({
                "Resources": {
                    "Rule": {
                        "Type": "AWS::Events::Rule",
                        "Properties": {
                            "Name": "events-unschedulable-rule",
                            "ScheduleExpression": "every 5 minutes",
                            "State": "ENABLED"
                        }
                    }
                }
            })
            .to_string()
        },
        read: "DescribeRule",
        name_member: "Name",
        expected_detail: "Parameter ScheduleExpression is not valid.",
        // The rule's provider maps none of EventBridge's own exceptions, so even a refusal of
        // the REQUEST reaches the event under the plugin's class for a service that failed.
        expected_class: "GeneralServiceException",
    },
];

/// A stack whose EventBridge resource the owning service REFUSES fails that resource: the
/// stack ends `ROLLBACK_COMPLETE` with that service's own refusal as the resource's reason —
/// its SDK's diagnostic of the refused call included — under the `HandlerErrorCode` class the
/// resource's own provider files it under, and EventBridge holds nothing under the name the
/// template stated.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_declaration_the_owning_service_refuses_fails_the_stack() {
    let router = build_router();
    let region = "us-east-2";

    for row in REFUSED {
        let case = row.case;
        let template = (row.template)();
        let (status, created) = cloudformation(
            &router,
            region,
            "CreateStack",
            &[
                ("StackName", row.stack_name),
                ("TemplateBody", &template),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack — the request is valid and the \
             stack exists — got {status} with body {created}"
        );

        let described = settled_stack(&router, region, case, row.stack_name).await;
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some("ROLLBACK_COMPLETE"),
            "case {case:?}: expected the stack to roll back, got {described}"
        );

        // The failed resource's reason is the owning service's own account of what was not
        // there, quoted in the envelope a resource provider's answer is reported in.
        let (status, stack_events) = cloudformation(
            &router,
            region,
            "DescribeStackEvents",
            &[("StackName", row.stack_name)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStackEvents, got {status} with body \
             {stack_events}"
        );
        assert!(
            stack_events.contains(row.expected_detail),
            "case {case:?}: expected the failed resource's reason to carry {:?}, got \
             {stack_events}",
            row.expected_detail
        );
        assert!(
            stack_events.contains("Resource handler returned message"),
            "case {case:?}: expected the failure to be reported as the resource handler's own \
             answer, got {stack_events}"
        );
        let expected_class = format!("HandlerErrorCode: {}", row.expected_class);
        assert!(
            stack_events.contains(&expected_class),
            "case {case:?}: expected the failure to be reported under {expected_class:?}, got \
             {stack_events}"
        );
        // ...and the message quoted inside that envelope is the exception the provider's own
        // SDK raised: the service's sentence followed by that SDK's diagnostic of the call it
        // refused, which names Amazon EventBridge, the status it answered and the call's id.
        for diagnostic in [
            "(Service: EventBridge, Status Code: 400, Request ID: ",
            // The SDK made ONE attempt: a refusal of a request is not a condition that clears
            // on its own, so it was raised on the first.
            "(SDK Attempt Count: 1)",
        ] {
            assert!(
                stack_events.contains(diagnostic),
                "case {case:?}: expected the quoted message to carry {diagnostic:?}, got \
                 {stack_events}"
            );
        }

        // Nothing is left behind under the name the template stated.
        let (status, held) = events(
            &router,
            region,
            row.read,
            &named_request(row.name_member, row.declared_name),
        )
        .await;
        assert_eq!(
            (status, error_code(&held).as_str()),
            (400, RESOURCE_NOT_FOUND),
            "case {case:?}: expected {} to answer 400 {RESOURCE_NOT_FOUND} for {}, got {status} \
             with body {held}",
            row.read,
            row.logical_id
        );
    }
}
