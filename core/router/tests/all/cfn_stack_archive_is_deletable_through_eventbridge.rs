// SPDX-License-Identifier: CC0-1.0

//! An Amazon EventBridge ARCHIVE a CloudFormation stack provisioned is an ordinary archive of
//! that account and Region: the EventBridge API resolves it by the name the stack reports for
//! it, so `DeleteArchive` on it succeeds.
//!
//! The rule under test: **an archive an EventBridge write created is addressable by its name in
//! the account and Region it was created in, whichever caller made that write — so
//! `DeleteArchive` answers HTTP 200 with the modelled empty body for an archive that exists,
//! and `ResourceNotFoundException` only for a name no archive of that account and Region
//! carries.** Two crates have to agree for that to hold (CloudFormation makes the write,
//! EventBridge serves the delete), so the suite lives here rather than in either one.
//!
//! The rows differ along what the rule generalises over: which bus the archive records (the
//! account's own `default` bus, or one the same stack declares), how the declaration spells
//! that bus (a literal ARN, `Fn::Sub` over the pseudo parameters, `Fn::GetAtt` of a declared
//! bus), whether the declaration filters with an `EventPattern` and sets a `RetentionDays`,
//! how long the archive's name is (one character through the modelled maximum of 48) and which
//! characters it uses, whether the template is JSON or YAML, and which Region the stack is
//! deployed in.
//!
//! The type names the bus it records `SourceArn`, which is the property AWS's resource
//! reference for `AWS::Events::Archive` publishes, while `events CreateArchive` takes the same
//! ARN as `EventSourceArn` — so every row declares it the way a template really does.
//!
//! Every expected value is computed here from what the row declares, never read back out of
//! the answer being checked — except the archive's physical id, which is what the stack reports
//! for the resource and what EventBridge is then asked to resolve.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::time::Instant;

// The awsQuery form encoder and the XML readers this crate writes ONCE
// (`tests/all/query_wire.rs`).
use super::query_wire::{form_encode, opt_element, physical_ids_of};

/// How long a stack operation is given to leave `*_IN_PROGRESS`.
///
/// The wait below is on the CONDITION — it looks again until the stack has settled — so this is
/// only the point at which nothing settled it at all. Generous, so a loaded host cannot decide
/// the outcome.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long between two looks at a stack that has not settled yet.
const SETTLE_INTERVAL: Duration = Duration::from_millis(50);

/// The account id every ARN this emulator mints carries.
const ACCOUNT_ID: &str = "000000000000";

/// The error code Amazon EventBridge answers for a resource it does not hold.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them: CloudFormation makes the archive write, EventBridge
/// serves it and every call on the archive afterwards.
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
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which is
/// what routes the request and what each handler reads its Region from. The signature is never
/// checked: this router runs with request authentication off.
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
/// which speaks `awsJson1_1`), answering the status, the parsed body and the raw body text.
async fn events(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    request: &Value,
) -> (u16, Value, String) {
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
    let text = String::from_utf8_lossy(response.body()).to_string();
    let payload: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, payload, text)
}

/// The error code an awsJson answer carries, as a client branches on it.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .map(|code| code.rsplit('#').next().unwrap_or(code).to_string())
        .unwrap_or_default()
}

/// One EventBridge request whose whole body is the archive's name.
fn archive_request(name: &str) -> Value {
    json!({ "ArchiveName": name })
}

/// The `DescribeStacks` answer for `stack_name` once its operation has left `*_IN_PROGRESS`,
/// or a panic when nothing settled it inside [`SETTLE_DEADLINE`].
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

/// One row of the table: a stack declaring an `AWS::Events::Archive`, and the archive name the
/// EventBridge API then has to resolve.
struct Row {
    case: &'static str,
    region: &'static str,
    stack_name: &'static str,
    /// The name the declaration gives the archive, which is the resource's physical id.
    archive_name: &'static str,
    /// The name of the bus the declaration's `SourceArn` names, which EventBridge has to
    /// report back as the archive's own `EventSourceArn`.
    source_bus: &'static str,
    /// The template body.
    template: fn() -> String,
}

/// An archive name of the modelled maximum length (`ArchiveName`, `@length 1..48`), built from
/// every character class the modelled pattern `^[\.\-_A-Za-z0-9]+$` admits.
const LONGEST_ARCHIVE_NAME: &str = "Archive.the-whole_48-character-name.012345678901";

const ROWS: &[Row] = &[
    Row {
        // The fixture's own shape: an archive of the account's own `default` bus, which no
        // call created and which every Region has.
        case: "a JSON archive of the account's default bus, addressed by a literal ARN",
        region: "us-east-1",
        stack_name: "archive-default-bus-literal",
        archive_name: "stack-default-bus-archive",
        source_bus: "default",
        template: || {
            json!({
                "Resources": {
                    "Archive": {
                        "Type": "AWS::Events::Archive",
                        "Properties": {
                            "ArchiveName": "stack-default-bus-archive",
                            "SourceArn":
                                "arn:aws:events:us-east-1:000000000000:event-bus/default"
                        }
                    }
                }
            })
            .to_string()
        },
    },
    Row {
        case: "a YAML archive of the default bus named through the pseudo parameters, filtered \
               and retained",
        region: "eu-west-1",
        stack_name: "archive-default-bus-sub",
        archive_name: "stack_default.bus-archive-2",
        source_bus: "default",
        template: || {
            [
                "Resources:",
                "  Archive:",
                "    Type: AWS::Events::Archive",
                "    Properties:",
                "      ArchiveName: stack_default.bus-archive-2",
                "      Description: what the default bus routes",
                "      RetentionDays: 7",
                "      SourceArn: !Sub \
                 arn:aws:events:${AWS::Region}:${AWS::AccountId}:event-bus/default",
                "      EventPattern:",
                "        source:",
                "          - app.orders",
                "",
            ]
            .join("\n")
        },
    },
    Row {
        // The bus of the same stack, resolved through `Fn::GetAtt … Arn`, with the longest
        // name the model admits.
        case: "a JSON archive of the bus the same stack declares, under the longest modelled \
               name",
        region: "ap-southeast-2",
        stack_name: "archive-declared-bus",
        archive_name: LONGEST_ARCHIVE_NAME,
        source_bus: "archive-source-bus",
        template: || {
            json!({
                "Resources": {
                    "Bus": {
                        "Type": "AWS::Events::EventBus",
                        "Properties": { "Name": "archive-source-bus" }
                    },
                    "Archive": {
                        "Type": "AWS::Events::Archive",
                        "Properties": {
                            "ArchiveName": LONGEST_ARCHIVE_NAME,
                            "SourceArn": { "Fn::GetAtt": ["Bus", "Arn"] },
                            "RetentionDays": 0
                        }
                    }
                }
            })
            .to_string()
        },
    },
    Row {
        // One character is the other end of `ArchiveName`'s modelled length.
        case: "a JSON archive of the default bus under the shortest modelled name",
        region: "us-west-2",
        stack_name: "archive-shortest-name",
        archive_name: "a",
        source_bus: "default",
        template: || {
            json!({
                "Resources": {
                    "Archive": {
                        "Type": "AWS::Events::Archive",
                        "Properties": {
                            "ArchiveName": "a",
                            "SourceArn": {
                                "Fn::Sub":
                                    "arn:aws:events:${AWS::Region}:${AWS::AccountId}:event-bus/default"
                            }
                        }
                    }
                }
            })
            .to_string()
        },
    },
];

/// An archive a stack created is deletable through the EventBridge API that owns it: the
/// delete answers HTTP 200 with the modelled empty body, and the archive is gone afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_a_stack_created_is_deletable_through_the_eventbridge_api() {
    let router = build_router();

    for row in ROWS {
        let case = row.case;
        let region = row.region;
        let template = (row.template)();

        let (status, created) = cloudformation(
            &router,
            region,
            "CreateStack",
            &[("StackName", row.stack_name), ("TemplateBody", &template)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {created}"
        );

        let described = settled_stack(&router, region, case, row.stack_name).await;
        let reached = opt_element(&described, "StackStatus").unwrap_or_default();
        if reached != "CREATE_COMPLETE" {
            let (_, stack_events) = cloudformation(
                &router,
                region,
                "DescribeStackEvents",
                &[("StackName", row.stack_name)],
            )
            .await;
            panic!(
                "case {case:?}: expected the stack to reach CREATE_COMPLETE, got {reached:?}: \
                 {stack_events}"
            );
        }

        // The physical id of the archive resource is the name the declaration gave it, which
        // is what `Ref` returns and what every EventBridge call on the archive takes.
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
        let physical = physical_ids_of(&resources)
            .get("Archive")
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            physical, row.archive_name,
            "case {case:?}: expected the archive's physical id to be the declared name {:?}, \
             got {physical:?} in {resources}",
            row.archive_name
        );

        // The EventBridge API that owns the archive resolves it under that name...
        let (status, read, body) =
            events(&router, region, "DescribeArchive", &archive_request(&physical)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeArchive on the name the stack \
             reported, got {status} with body {body}"
        );
        let expected_arn = format!("arn:aws:events:{region}:{ACCOUNT_ID}:archive/{physical}");
        assert_eq!(
            read.get("ArchiveArn").and_then(Value::as_str),
            Some(expected_arn.as_str()),
            "case {case:?}: expected DescribeArchive to report {expected_arn:?}, got {body}"
        );
        // ...recording the bus the declaration's `SourceArn` named, which that service holds
        // under its own name for the member.
        let expected_source =
            format!("arn:aws:events:{region}:{ACCOUNT_ID}:event-bus/{}", row.source_bus);
        assert_eq!(
            read.get("EventSourceArn").and_then(Value::as_str),
            Some(expected_source.as_str()),
            "case {case:?}: expected the archive to record {expected_source:?}, got {body}"
        );

        // ...and the delete of it succeeds, with the modelled EMPTY body.
        let (status, _, body) =
            events(&router, region, "DeleteArchive", &archive_request(&physical)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DeleteArchive on the archive the stack \
             created, got {status} with body {body}"
        );
        assert_eq!(
            body.trim(),
            "{}",
            "case {case:?}: expected DeleteArchive to answer the modelled empty body, got \
             {body:?}"
        );

        // Once deleted, the archive is no longer there — the delete really removed it.
        let (status, gone, body) =
            events(&router, region, "DescribeArchive", &archive_request(&physical)).await;
        assert_eq!(
            (status, error_code(&gone).as_str()),
            (400, RESOURCE_NOT_FOUND),
            "case {case:?}: expected DescribeArchive to answer 400 {RESOURCE_NOT_FOUND} once \
             the archive was deleted, got {status} with body {body}"
        );

        // ...and a second delete of the same name is the missing resource the operation
        // models, worded as that service words it.
        let (status, missing, body) =
            events(&router, region, "DeleteArchive", &archive_request(&physical)).await;
        assert_eq!(
            (status, error_code(&missing).as_str()),
            (400, RESOURCE_NOT_FOUND),
            "case {case:?}: expected a second DeleteArchive to answer 400 \
             {RESOURCE_NOT_FOUND}, got {status} with body {body}"
        );
        let expected_message = format!("Archive {physical} does not exist.");
        assert_eq!(
            missing.get("message").and_then(Value::as_str),
            Some(expected_message.as_str()),
            "case {case:?}: expected the refusal to be worded {expected_message:?}, got {body}"
        );

        // The stack goes on reporting the resource it created, as it does for any resource
        // deleted out of band: the archive's absence is drift, not a change to the stack.
        let (status, still_reported) = cloudformation(
            &router,
            region,
            "DescribeStackResource",
            &[
                ("StackName", row.stack_name),
                ("LogicalResourceId", "Archive"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStackResource after the archive was \
             deleted out of band, got {status} with body {still_reported}"
        );
        assert_eq!(
            opt_element(&still_reported, "PhysicalResourceId").as_deref(),
            Some(row.archive_name),
            "case {case:?}: expected the stack to go on reporting the archive it created, got \
             {still_reported}"
        );
    }
}

/// `DeleteArchive` answers the missing resource only for a name no archive of the account and
/// Region carries, whatever the shape of that name — and words the refusal as that service
/// words it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_archive_refuses_only_a_name_no_archive_carries() {
    let router = build_router();
    let region = "us-east-1";

    for name in ["no-such-archive", "a", LONGEST_ARCHIVE_NAME] {
        let (status, missing, body) =
            events(&router, region, "DeleteArchive", &archive_request(name)).await;
        assert_eq!(
            (status, error_code(&missing).as_str()),
            (400, RESOURCE_NOT_FOUND),
            "case {name:?}: expected 400 {RESOURCE_NOT_FOUND} for an archive nobody created, \
             got {status} with body {body}"
        );
        let expected_message = format!("Archive {name} does not exist.");
        assert_eq!(
            missing.get("message").and_then(Value::as_str),
            Some(expected_message.as_str()),
            "case {name:?}: expected the refusal to be worded {expected_message:?}, got {body}"
        );
    }
}

/// The stack name, the bus and the archive the update table below deploys and then changes.
const UPDATED_STACK: &str = "archive-updated-in-place";
const UPDATED_BUS: &str = "archive-updated-bus";
const UPDATED_ARCHIVE: &str = "archive-updated-record";

/// The template that stack is deployed and then updated with: `description` and `retention`
/// are what the update changes, and the archive's name and the bus it records are what it
/// keeps.
fn updated_template(description: &str, retention: u32) -> String {
    json!({
        "Resources": {
            "Bus": {
                "Type": "AWS::Events::EventBus",
                "Properties": { "Name": UPDATED_BUS }
            },
            "Archive": {
                "Type": "AWS::Events::Archive",
                "Properties": {
                    "ArchiveName": UPDATED_ARCHIVE,
                    "SourceArn": { "Fn::GetAtt": ["Bus", "Arn"] },
                    "Description": description,
                    "RetentionDays": retention
                }
            }
        }
    })
    .to_string()
}

/// A changed `AWS::Events::Archive` declaration that keeps the archive's name and the bus it
/// records is applied IN PLACE: the stack settles `UPDATE_COMPLETE`, the archive keeps its
/// name and its bus, and EventBridge reports the changed members — the bus is no member of
/// that service's update call, so the archive is not re-pointed by restating it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_archive_declaration_is_applied_in_place() {
    let router = build_router();
    let region = "eu-central-1";
    let case = "an archive whose description and retention the update changes";

    let created = updated_template("the first description", 1);
    let (status, body) = cloudformation(
        &router,
        region,
        "CreateStack",
        &[("StackName", UPDATED_STACK), ("TemplateBody", &created)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
    let described = settled_stack(&router, region, case, UPDATED_STACK).await;
    assert_eq!(
        opt_element(&described, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: expected the stack to reach CREATE_COMPLETE, got {described}"
    );

    let updated = updated_template("the second description", 10);
    let (status, body) = cloudformation(
        &router,
        region,
        "UpdateStack",
        &[("StackName", UPDATED_STACK), ("TemplateBody", &updated)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with body {body}"
    );
    let described = settled_stack(&router, region, case, UPDATED_STACK).await;
    if opt_element(&described, "StackStatus").as_deref() != Some("UPDATE_COMPLETE") {
        let (_, stack_events) = cloudformation(
            &router,
            region,
            "DescribeStackEvents",
            &[("StackName", UPDATED_STACK)],
        )
        .await;
        panic!(
            "case {case:?}: expected the stack to reach UPDATE_COMPLETE, got {described} with \
             events {stack_events}"
        );
    }

    // The archive is the same one, under the same name and on the same bus, carrying what the
    // changed declaration asked for.
    let (status, read, body) = events(
        &router,
        region,
        "DescribeArchive",
        &archive_request(UPDATED_ARCHIVE),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeArchive after the update, got {status} \
         with body {body}"
    );
    let expected_source = format!("arn:aws:events:{region}:{ACCOUNT_ID}:event-bus/{UPDATED_BUS}");
    for (member, expected) in [
        ("ArchiveName", UPDATED_ARCHIVE.to_string()),
        ("Description", "the second description".to_string()),
        ("EventSourceArn", expected_source),
    ] {
        assert_eq!(
            read.get(member).and_then(Value::as_str),
            Some(expected.as_str()),
            "case {case:?}: expected the updated archive's {member} to be {expected:?}, got \
             {body}"
        );
    }
    assert_eq!(
        read.get("RetentionDays").and_then(Value::as_i64),
        Some(10),
        "case {case:?}: expected the updated archive's RetentionDays to be 10, got {body}"
    );
}
