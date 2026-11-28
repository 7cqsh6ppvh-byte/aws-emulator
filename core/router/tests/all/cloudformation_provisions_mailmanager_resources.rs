// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares an `AWS::SES::MailManager*` resource deploys: the
//! resource is created in Amazon SES Mail Manager's own control plane, the stack publishes the
//! identifier and the ARN that service minted, the stack's tags reach the resource, and
//! deleting the stack takes the resource away again.
//!
//! The rule under test: **a resource type AWS publishes is one a template may declare, and a
//! declaration of it is deployed by calling the service that OWNS the type — so what the stack
//! publishes is what that service answered, a client's own read of that service resolves it,
//! and a create that service REFUSES fails the logical resource and rolls the stack back.**
//! Two crates have to agree for that to hold (CloudFormation submits the template and makes
//! the calls, Mail Manager serves them), so the suite lives here: a crate-local test can only
//! ever see one side of it. The `Template format error: Unrecognized resource types` a type
//! CloudFormation does not know is refused with must never be the answer for any of the five,
//! which every row checks.
//!
//! The deployment rows differ along what the rule generalises over: which of the five types the
//! body declares, how many resources one body declares, which published return value each
//! output reads (`Ref`, the ARN, an archive's state), whether the declaration carries the
//! type's own `Tags`, and the template spelling (JSON with long-form intrinsics, YAML with the
//! short-form tags).
//!
//! Every wait here is a poll for the CONDITION under a generous deadline: nothing sleeps for a
//! fixed time and nothing asserts how long a step took.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::{block_of, form_encode, members_of, opt_element, outputs_of};

/// The region every request here is signed for, and so the region the stacks belong to.
const REGION: &str = "us-east-1";

/// The account id every emulated ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The fixed text CloudFormation refuses a template declaring a type it does NOT know with,
/// which is what the defect this suite pins answered for types AWS publishes.
const UNRECOGNIZED_TYPES: &str = "Unrecognized resource types";

/// How long a poll keeps looking before it gives up. Generous on purpose: the spans a stack
/// owes the clock are short, the wait is on the CONDITION rather than on a duration, and this
/// deadline is only here so a failure is a failure rather than a hang.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits between two looks: short enough that a settled condition is seen
/// promptly, long enough not to spin.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The `StackStatus` values a stack operation is still in flight in, which is what a poll waits
/// out.
const IN_FLIGHT: &[&str] = &[
    "CREATE_IN_PROGRESS",
    "DELETE_IN_PROGRESS",
    "ROLLBACK_IN_PROGRESS",
    "UPDATE_IN_PROGRESS",
    "UPDATE_COMPLETE_CLEANUP_IN_PROGRESS",
    "UPDATE_ROLLBACK_IN_PROGRESS",
    "UPDATE_ROLLBACK_COMPLETE_CLEANUP_IN_PROGRESS",
];

/// The tag key every row puts on its stack, which CloudFormation propagates to each resource it
/// creates in it.
const STACK_TAG_KEY: &str = "xsvc-mailmanager";

/// The tag key CloudFormation records a resource's LOGICAL id in the stack under, which is one
/// of the three it adds to every resource it provisions.
const LOGICAL_ID_TAG: &str = "aws:cloudformation:logical-id";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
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
        service_com_amazonaws_mailmanager_mailmanagersvc::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request. The signature is never checked: request authentication is off.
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

/// Call one Mail Manager operation over its awsJson1_0 wire, which dispatches by
/// `X-Amz-Target` (`MailManagerSvc.<Operation>`). Answered with the HTTP status and the parsed
/// document.
async fn mail_manager(
    router: &MultiServiceRouter,
    operation: &str,
    request: Value,
) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("mail-manager.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("MailManagerSvc.{operation}"))
        .header("authorization", authorization("ses"))
        .body(Bytes::from(request.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, answered)
}

/// Create a stack, poll it to a status no operation is still in flight in, and answer the
/// `DescribeStacks` body that reported it.
async fn create_and_settle(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
) -> String {
    let (status, body) = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", stack_name),
            ("TemplateBody", template),
            ("Tags.member.1.Key", STACK_TAG_KEY),
            ("Tags.member.1.Value", stack_name),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack — an AWS::SES::MailManager* resource \
         is a type a template may declare — got {status} with body {body}"
    );
    assert!(
        !body.contains(UNRECOGNIZED_TYPES),
        "case {case:?}: expected the type to be recognised, got {body}"
    );
    settled_stack(router, case, stack_name).await
}

/// Poll `DescribeStacks` until the stack reports a status no operation is still in flight in,
/// and answer the body that reported it.
async fn settled_stack(router: &MultiServiceRouter, case: &str, stack_name: &str) -> String {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with body {body}"
        );
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        if !IN_FLIGHT.contains(&reported.as_str()) {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the stack never settled; it still reports {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Delete a stack and poll until CloudFormation no longer reports it as an operation in flight:
/// the deletion is finished when the stack reports `DELETE_COMPLETE` or the service no longer
/// resolves it at all.
async fn delete_and_settle(router: &MultiServiceRouter, case: &str, stack_name: &str) {
    let (status, body) = cloudformation(router, "DeleteStack", &[("StackName", stack_name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {body}"
    );
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack_name)]).await;
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        if status != 200 || !IN_FLIGHT.contains(&reported.as_str()) {
            assert!(
                status != 200 || reported == "DELETE_COMPLETE",
                "case {case:?}: expected the stack's deletion to complete, got {reported:?} \
                 ({body})"
            );
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the stack's deletion never finished; it still reports {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One output of a settled stack, by its key.
fn output(case: &str, body: &str, key: &str) -> String {
    let outputs: BTreeMap<String, String> = outputs_of(body);
    outputs
        .get(key)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: no {key} output in {body}"))
}

/// The keys of the declared outputs a `DescribeStacks` answer reports with NO `OutputValue`
/// member at all — a published return value nothing resolved.
fn outputs_with_no_value(body: &str) -> Vec<String> {
    let outputs = block_of(body, "Outputs").unwrap_or_default();
    members_of(outputs)
        .into_iter()
        .filter(|member| opt_element(member, "OutputValue").is_none())
        .map(|member| opt_element(member, "OutputKey").unwrap_or_default())
        .collect()
}

/// Whether `id` has the 32-lowercase-hexadecimal form every identifier Mail Manager mints
/// carries, ignoring the `a-` an `ArchiveId` opens with.
fn is_mail_manager_id(id: &str) -> bool {
    let digits = id.strip_prefix("a-").unwrap_or(id);
    digits.len() == 32
        && digits
            .chars()
            .all(|character| character.is_ascii_hexdigit() && !character.is_ascii_uppercase())
}

/// The tag set Mail Manager reports for one resource, by the ARN the stack published.
async fn reported_tags(
    router: &MultiServiceRouter,
    case: &str,
    resource_arn: &str,
) -> BTreeMap<String, String> {
    let (status, answered) = mail_manager(
        router,
        "ListTagsForResource",
        json!({ "ResourceArn": resource_arn }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected Mail Manager to report the tags of {resource_arn}, got {status} \
         {answered}"
    );
    answered
        .get("Tags")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .filter_map(|tag| {
                    Some((
                        tag.get("Key")?.as_str()?.to_string(),
                        tag.get("Value")?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// What one deployment row expects of the resources its stack declares: the output keys the
/// published identifier and ARN are read from, the Mail Manager read that resolves the
/// identifier, and the member of that read which must carry the declared name.
struct Declared {
    logical_id: &'static str,
    id_output: &'static str,
    arn_output: &'static str,
    read: &'static str,
    id_member: &'static str,
    arn_member: &'static str,
    name_member: &'static str,
    declared_name: &'static str,
    /// The resource-type segment the ARN that service minted carries, which is what says the
    /// ARN the stack published is of the right kind.
    arn_path: &'static str,
}

/// One deployment row: the template, the stack it is submitted under, and what each resource it
/// declares must be.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    template: String,
    declared: Vec<Declared>,
}

fn rows() -> Vec<Row> {
    vec![
        // The issue's own first template: an address list, an archive and a relay in one body,
        // in JSON with long-form intrinsics, with the type's own tags on one of them.
        Row {
            case: "an address list, an archive and a relay, JSON spelling",
            stack_name: "xsvc-mailmanager-estate",
            template: json!({
                "AWSTemplateFormatVersion": "2010-09-09",
                "Resources": {
                    "AddressList": {
                        "Type": "AWS::SES::MailManagerAddressList",
                        "Properties": {"AddressListName": "xsvc-allow-list"},
                    },
                    "Archive": {
                        "Type": "AWS::SES::MailManagerArchive",
                        "Properties": {
                            "ArchiveName": "xsvc-archive",
                            "Retention": {"RetentionPeriod": "SIX_MONTHS"},
                            "Tags": [{"Key": "declared", "Value": "on-the-archive"}],
                        },
                    },
                    "Relay": {
                        "Type": "AWS::SES::MailManagerRelay",
                        "Properties": {
                            "RelayName": "xsvc-relay",
                            "ServerName": "smtp.example.com",
                            "ServerPort": 587,
                            "Authentication": {"NoAuthentication": {}},
                        },
                    },
                },
                "Outputs": {
                    "AddressListId": {"Value": {"Ref": "AddressList"}},
                    "AddressListArn": {
                        "Value": {"Fn::GetAtt": ["AddressList", "AddressListArn"]},
                    },
                    "ArchiveId": {"Value": {"Ref": "Archive"}},
                    "ArchiveArn": {"Value": {"Fn::GetAtt": ["Archive", "ArchiveArn"]}},
                    "ArchiveState": {"Value": {"Fn::GetAtt": ["Archive", "ArchiveState"]}},
                    "RelayId": {"Value": {"Ref": "Relay"}},
                    "RelayArn": {"Value": {"Fn::GetAtt": ["Relay", "RelayArn"]}},
                },
            })
            .to_string(),
            declared: vec![
                Declared {
                    logical_id: "AddressList",
                    id_output: "AddressListId",
                    arn_output: "AddressListArn",
                    read: "GetAddressList",
                    id_member: "AddressListId",
                    arn_member: "AddressListArn",
                    name_member: "AddressListName",
                    declared_name: "xsvc-allow-list",
                    arn_path: "mailmanager-address-list",
                },
                Declared {
                    logical_id: "Archive",
                    id_output: "ArchiveId",
                    arn_output: "ArchiveArn",
                    read: "GetArchive",
                    id_member: "ArchiveId",
                    arn_member: "ArchiveArn",
                    name_member: "ArchiveName",
                    declared_name: "xsvc-archive",
                    arn_path: "mailmanager-archive",
                },
                Declared {
                    logical_id: "Relay",
                    id_output: "RelayId",
                    arn_output: "RelayArn",
                    read: "GetRelay",
                    id_member: "RelayId",
                    arn_member: "RelayArn",
                    name_member: "RelayName",
                    declared_name: "xsvc-relay",
                    arn_path: "mailmanager-relay",
                },
            ],
        },
        // The issue's third template: a rule set and a traffic policy, in the YAML spelling
        // with short-form intrinsics, each reading its ARN through `Fn::GetAtt` and its id
        // through `Ref`.
        Row {
            case: "a rule set and a traffic policy, YAML spelling",
            stack_name: "xsvc-mailmanager-filtering",
            template: "\
Resources:
  RuleSet:
    Type: AWS::SES::MailManagerRuleSet
    Properties:
      RuleSetName: xsvc.rule.set
      Rules:
        - Name: drop-everything
          Actions:
            - Drop: {}
  TrafficPolicy:
    Type: AWS::SES::MailManagerTrafficPolicy
    Properties:
      TrafficPolicyName: xsvc-traffic-policy
      DefaultAction: DENY
      MaxMessageSizeBytes: 10485760
      PolicyStatements:
        - Action: ALLOW
          Conditions:
            - StringExpression:
                Evaluate:
                  Attribute: RECIPIENT
                Operator: ENDS_WITH
                Values:
                  - '@example.com'
      Tags:
        - Key: declared
          Value: on-the-policy
Outputs:
  RuleSetId:
    Value: !Ref RuleSet
  RuleSetArn:
    Value: !GetAtt RuleSet.RuleSetArn
  TrafficPolicyId:
    Value: !Ref TrafficPolicy
  TrafficPolicyArn:
    Value: !GetAtt TrafficPolicy.TrafficPolicyArn
"
            .to_string(),
            declared: vec![
                Declared {
                    logical_id: "RuleSet",
                    id_output: "RuleSetId",
                    arn_output: "RuleSetArn",
                    read: "GetRuleSet",
                    id_member: "RuleSetId",
                    arn_member: "RuleSetArn",
                    name_member: "RuleSetName",
                    declared_name: "xsvc.rule.set",
                    arn_path: "mailmanager-rule-set",
                },
                Declared {
                    logical_id: "TrafficPolicy",
                    id_output: "TrafficPolicyId",
                    arn_output: "TrafficPolicyArn",
                    read: "GetTrafficPolicy",
                    id_member: "TrafficPolicyId",
                    arn_member: "TrafficPolicyArn",
                    name_member: "TrafficPolicyName",
                    declared_name: "xsvc-traffic-policy",
                    arn_path: "mailmanager-traffic-policy",
                },
            ],
        },
    ]
}

/// Every deployment row: the stack deploys, each resource is Mail Manager's own, the stack's
/// outputs are exactly what that service reports for it, the stack's tags reached it, and
/// deleting the stack takes it away.
#[tokio::test]
async fn a_deployed_stack_publishes_the_mailmanager_resources_that_service_minted() {
    for row in rows() {
        let router = build_router();
        let case = row.case;
        let body = create_and_settle(&router, case, row.stack_name, &row.template).await;
        assert_eq!(
            opt_element(&body, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: expected the create to complete, got {body}"
        );
        let unresolved = outputs_with_no_value(&body);
        assert!(
            unresolved.is_empty(),
            "case {case:?}: every declared output of a deployed stack must carry a value, these \
             carry none: {unresolved:?} ({body})"
        );

        for declared in &row.declared {
            let logical_id = declared.logical_id;
            let resource_id = output(case, &body, declared.id_output);
            assert!(
                is_mail_manager_id(&resource_id),
                "case {case:?}/{logical_id}: expected the published id to be one Mail Manager \
                 mints, got {resource_id:?}"
            );

            // The identifier the stack published is one the OWNING service resolves, and the
            // resource it resolves to is the one the template declared.
            let (status, reported) = mail_manager(
                &router,
                declared.read,
                json!({ declared.id_member: resource_id.clone() }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}/{logical_id}: expected Mail Manager's {} to resolve the published \
                 id {resource_id:?}, got {status} {reported}",
                declared.read
            );
            assert_eq!(
                reported.get(declared.name_member).and_then(Value::as_str),
                Some(declared.declared_name),
                "case {case:?}/{logical_id}: expected the declared name, got {reported}"
            );

            // Each published return value is the value that service reports, not one
            // recomputed here.
            let published_arn = output(case, &body, declared.arn_output);
            assert_eq!(
                reported.get(declared.arn_member).and_then(Value::as_str),
                Some(published_arn.as_str()),
                "case {case:?}/{logical_id}: expected the published ARN to be the one Mail \
                 Manager reports, got {reported}"
            );
            assert_eq!(
                published_arn,
                format!(
                    "arn:aws:ses:{REGION}:{ACCOUNT}:{}/{resource_id}",
                    declared.arn_path
                ),
                "case {case:?}/{logical_id}: unexpected published ARN"
            );

            // The stack's own tag, and the logical id CloudFormation records on every resource
            // it provisions, reached the resource — which is what a client reads back through
            // that service's own tag read.
            let tags = reported_tags(&router, case, &published_arn).await;
            assert_eq!(
                tags.get(STACK_TAG_KEY).map(String::as_str),
                Some(row.stack_name),
                "case {case:?}/{logical_id}: expected the stack's tag to be propagated, got \
                 {tags:?}"
            );
            assert_eq!(
                tags.get(LOGICAL_ID_TAG).map(String::as_str),
                Some(logical_id),
                "case {case:?}/{logical_id}: expected CloudFormation's own logical-id tag, got \
                 {tags:?}"
            );
        }

        // An archive's state is that service's own, published through `Fn::GetAtt`: a deployed
        // archive is the one state it serves mail in.
        if row.declared.iter().any(|one| one.read == "GetArchive") {
            assert_eq!(
                output(case, &body, "ArchiveState"),
                "ACTIVE",
                "case {case:?}: expected the deployed archive to be serving"
            );
        }

        // Deleting the stack removes each resource through that service's own delete. The
        // address list, the relay, the rule set and the traffic policy answer their modelled
        // not-found refusals afterwards, while a deleted ARCHIVE still reads back — in the
        // PENDING_DELETION state that service's own documented teardown leaves it in.
        let archive_id = row
            .declared
            .iter()
            .find(|one| one.read == "GetArchive")
            .map(|one| output(case, &body, one.id_output));
        let gone: Vec<(&str, &str, String)> = row
            .declared
            .iter()
            .filter(|one| one.read != "GetArchive")
            .map(|one| {
                (
                    one.read,
                    one.id_member,
                    output(case, &body, one.id_output),
                )
            })
            .collect();

        delete_and_settle(&router, case, row.stack_name).await;

        for (read, id_member, resource_id) in gone {
            let (status, answered) =
                mail_manager(&router, read, json!({ id_member: resource_id.clone() })).await;
            assert!(
                status >= 400,
                "case {case:?}: expected Mail Manager's {read} to refuse {resource_id:?} once \
                 the stack was deleted, got {status} {answered}"
            );
            let reported = answered
                .get("__type")
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert!(
                reported.ends_with("ResourceNotFoundException"),
                "case {case:?}: expected {read} to refuse a deleted resource with \
                 ResourceNotFoundException, got {answered}"
            );
        }
        if let Some(archive_id) = archive_id {
            let (status, answered) = mail_manager(
                &router,
                "GetArchive",
                json!({ "ArchiveId": archive_id.clone() }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: a deleted archive still reads back until its own window \
                 elapses, got {status} {answered}"
            );
            assert_eq!(
                answered.get("ArchiveState").and_then(Value::as_str),
                Some("PENDING_DELETION"),
                "case {case:?}: expected the deleted archive to be pending deletion, got \
                 {answered}"
            );
        }
    }
}

/// Every `CREATE_FAILED` event of a stack, as `(logical id, reason)`.
async fn failed_resources(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
) -> Vec<(String, String)> {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStackEvents", &[("StackName", stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStackEvents, got {status} with body \
             {body}"
        );
        let events = block_of(&body, "StackEvents").unwrap_or_default();
        let failed: Vec<(String, String)> = members_of(events)
            .into_iter()
            .filter(|event| {
                opt_element(event, "ResourceStatus").as_deref() == Some("CREATE_FAILED")
            })
            .filter_map(|event| {
                Some((
                    opt_element(event, "LogicalResourceId")?,
                    opt_element(event, "ResourceStatusReason")?,
                ))
            })
            .collect();
        if !failed.is_empty() {
            return failed;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the stack reported no failed resource at all ({body})"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A create Mail Manager REFUSES fails the logical resource and rolls the stack back: the
/// event carries that service's own sentence inside the resource provider's envelope, and the
/// rollback leaves nothing behind under the name the two declarations shared.
#[tokio::test]
async fn a_refused_mailmanager_create_fails_the_resource_and_rolls_the_stack_back() {
    let router = build_router();
    let case = "two address lists sharing one declared name";
    let stack_name = "xsvc-mailmanager-duplicate-name";
    let shared_name = "xsvc-shared-list";
    let template = json!({
        "Resources": {
            "First": {
                "Type": "AWS::SES::MailManagerAddressList",
                "Properties": {"AddressListName": shared_name},
            },
            "Second": {
                "Type": "AWS::SES::MailManagerAddressList",
                "Properties": {"AddressListName": shared_name},
            },
        },
    })
    .to_string();

    let body = create_and_settle(&router, case, stack_name, &template).await;
    assert_eq!(
        opt_element(&body, "StackStatus").as_deref(),
        Some("ROLLBACK_COMPLETE"),
        "case {case:?}: expected the stack to roll back, got {body}"
    );

    let failed = failed_resources(&router, case, stack_name).await;
    assert_eq!(
        failed.len(),
        1,
        "case {case:?}: exactly one of the two declarations can hold the name, got {failed:?}"
    );
    let (logical_id, reason) = &failed[0];
    assert!(
        logical_id == "First" || logical_id == "Second",
        "case {case:?}: the failed resource must be one of the two address lists, got \
         {logical_id:?}"
    );
    // The reason is the owning service's own sentence, inside the diagnostic its SDK appends
    // and the envelope CloudFormation quotes a provider's answer in. The account and the
    // request ids are per-run values; the sentence and the classification are not.
    assert!(
        reason.contains(&format!(
            "SimpleAddressList name {shared_name} already exists in account {ACCOUNT}"
        )),
        "case {case:?}: expected Mail Manager's own sentence in the reason, got {reason:?}"
    );
    assert!(
        reason.contains("(Service: MailManager, Status Code: 409, Request ID: "),
        "case {case:?}: expected the SDK diagnostic of the refused call, got {reason:?}"
    );
    assert!(
        reason.contains("(SDK Attempt Count: "),
        "case {case:?}: expected the SDK attempt count, got {reason:?}"
    );
    assert!(
        reason.ends_with("HandlerErrorCode: AlreadyExists)"),
        "case {case:?}: expected the failure to be classified as AlreadyExists, got {reason:?}"
    );

    // The rollback deleted the address list the stack HAD created, so nothing of this account
    // holds the shared name any more — which is what a create under that name proves.
    let (status, answered) = mail_manager(
        &router,
        "CreateAddressList",
        json!({ "AddressListName": shared_name }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the rollback must leave no address list under {shared_name:?}, got \
         {status} {answered}"
    );
}
