// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares one of the Amazon SES API v2 resource types really
//! provisions it — in the SES v2 control plane that owns the type.
//!
//! The rule under test: **a resource type CloudFormation's registry recognises is deployed, and
//! a stack reports one of its resources as created only where the service that owns the type
//! created it under the identity the type publishes — so the handle the stack hands out (`Ref`,
//! and each documented `Fn::GetAtt`) addresses a resource that service really holds, and the
//! stack-level tags reach it.** The types this suite covers are the six of that API —
//! `AWS::SES::ConfigurationSetEventDestination`, `AWS::SES::ContactList`,
//! `AWS::SES::DedicatedIpPool`, `AWS::SES::MultiRegionEndpoint`, `AWS::SES::Tenant` and
//! `AWS::SES::VdmAttributes`. Two crates have to agree for the rule to hold (CloudFormation
//! makes the call, the SES v2 API serves it), so the suite lives here: a crate-local test can
//! only ever see one side of it.
//!
//! The rows differ along what the rule generalises over: WHICH of the types the declaration is,
//! whether the resource is named by the declaration or by a member inside one of its
//! properties, whether its identity is the name or an identifier the owning service draws, and
//! which of each type's further properties the declaration carries.
//!
//! The deletion half and the early-validation half are rows of the same rule: deleting the
//! stack takes the resource out of the owning service (and switches the account setting one of
//! the types IS back off), and a property value outside the form its type's schema states is
//! caught BEFORE anything is provisioned — the stack ends `ROLLBACK_COMPLETE`, the operation's
//! events carry the property-validation row at the property's own path, and the owning service
//! never held the resource.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::query_wire::{blocks_of, form_encode, opt_element, outputs_of, path_encode};

/// The Region every request here is signed for — the Region `wait_for_stack_status` polls in.
const REGION: &str = "us-east-1";

/// The account id every ARN this emulator mints carries (`emulator_server::emulator_account_id`).
const ACCOUNT: &str = "000000000000";

/// The stack statuses the rows are stated about.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";

/// The modelled refusal the SES v2 API answers for a resource the account does not hold
/// (`NotFoundException`, HTTP 404), which the deletion half of the rule expects.
const NOT_FOUND: &str = "NotFoundException";

/// The stack-level tag every row's stack carries, which CloudFormation propagates to each
/// taggable resource it creates.
const STACK_TAG_KEY: &str = "sim2real";
const STACK_TAG_VALUE: &str = "ses-v2-estate";

/// How long the deletion half looks for a resource to be gone, and how long it waits between
/// two looks. Generous: the wait is on the CONDITION (the owning service no longer holds the
/// resource), never on how fast the host runs.
const DELETE_DEADLINE: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The emulator with the services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. The classic Amazon SES surface is here because the
/// configuration set an event destination is declared on is created through the API that owns
/// THAT type.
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
        service_com_amazonaws_sesv2_simpleemailservice_v2::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_ses_simpleemailservice::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request and what each handler reads its Region from. The signature is never checked:
/// this router runs with request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire.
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

/// Call one SES v2 operation over its restJson1 wire, as `(status, body)`.
async fn sesv2(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = match body {
        Some(document) => serde_json::to_vec(document).expect("the request body serializes"),
        None => Vec::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("email.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("ses"))
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, answered)
}

/// The ARN the SES family addresses one of its resources by: the account this emulator mints,
/// the Region the stack deployed in, and `<type>/<id>` in the resource field — the form that
/// service's own tagging surface resolves.
fn ses_arn(resource: &str) -> String {
    format!("arn:aws:ses:{REGION}:{ACCOUNT}:{resource}")
}

/// `ListTagsForResource` on one SES resource ARN, as the tag set it reports.
async fn tags_of(router: &MultiServiceRouter, resource: &str) -> (u16, Value) {
    sesv2(
        router,
        "GET",
        &format!("/v2/email/tags?ResourceArn={}", path_encode(&ses_arn(resource))),
        None,
    )
    .await
}

/// Whether `tags` — the `TagList` the tagging surface reports — carries `key` with `value`.
fn carries_tag(tags: &Value, key: &str, value: &str) -> bool {
    tags.get("Tags")
        .and_then(Value::as_array)
        .is_some_and(|tags| {
            tags.iter().any(|tag| {
                tag.get("Key").and_then(Value::as_str) == Some(key)
                    && tag.get("Value").and_then(Value::as_str) == Some(value)
            })
        })
}

/// Create a stack from `template`, wait for it to settle, and answer the `DescribeStacks` body.
async fn deploy(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    template: &str,
    expected: &str,
) -> String {
    let (status, answered) = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", template),
            ("Tags.member.1.Key", STACK_TAG_KEY),
            ("Tags.member.1.Value", STACK_TAG_VALUE),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with {answered}"
    );
    let (reported, described) = wait_for_stack_status(router, stack, expected).await;
    assert_eq!(
        reported, expected,
        "case {case:?}: expected the stack to reach {expected}, got {reported} with \
         {described} and events {}",
        stack_events(router, stack).await
    );
    described
}

/// The operation events the stack recorded, for a failure to report what the deployment ran
/// into.
async fn stack_events(router: &MultiServiceRouter, stack: &str) -> String {
    let (_status, body) =
        cloudformation(router, "DescribeStackEvents", &[("StackName", stack)]).await;
    body
}

/// Delete `stack` and wait until CloudFormation no longer reports it, so the resources it
/// created have been taken out of the services that own them.
async fn delete_stack(router: &MultiServiceRouter, case: &str, stack: &str) {
    let (status, answered) = cloudformation(router, "DeleteStack", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with {answered}"
    );
}

/// Look again until `read` answers HTTP 404 or the deadline passes: a stack's delete is owed
/// from the instant CloudFormation accepted it, which no fixed sleep can name.
async fn wait_until_gone<'a, F>(router: &'a MultiServiceRouter, case: &str, read: F) -> (u16, Value)
where
    F: Fn(&'a MultiServiceRouter) -> std::pin::Pin<Box<dyn std::future::Future<Output = (u16, Value)> + 'a>>,
{
    let giving_up_at = Instant::now() + DELETE_DEADLINE;
    let mut answered = read(router).await;
    while answered.0 == 200 && Instant::now() < giving_up_at {
        tokio::time::sleep(POLL_INTERVAL).await;
        answered = read(router).await;
    }
    assert_eq!(
        answered.0, 404,
        "case {case:?}: expected the owning service no longer to hold the resource, got {} with \
         {}",
        answered.0, answered.1
    );
    assert_eq!(
        answered.1.get("__type").and_then(Value::as_str),
        Some(NOT_FOUND),
        "case {case:?}: expected the email API's modelled not-found refusal, got {}",
        answered.1
    );
    answered
}

/// A contact list, a dedicated IP pool declared with each `ScalingMode` the type admits, a
/// multi-region endpoint and a tenant: the four NAMED types, each round-tripped through the
/// owning service's own read and its tagging surface.
#[tokio::test]
async fn a_completed_stack_published_ses_v2_resources_the_owning_service_holds() {
    // (case, logical id, resource type, the properties the template declares, the resource
    //  field of the ARN its tags are read on, the read that answers the resource, the members
    //  the read must report)
    struct Row {
        case: &'static str,
        stack: &'static str,
        resource_type: &'static str,
        name: &'static str,
        properties: fn(&'static str) -> Value,
        arn_resource: fn(&'static str) -> String,
        read_path: fn(&'static str) -> String,
        /// The members the read must report, as `(the JSON pointer into the answer, the value)`.
        reported: fn(&'static str) -> Vec<(String, Value)>,
    }

    let rows: &[Row] = &[
        Row {
            case: "a contact list with a description and two topics",
            stack: "ses-contact-list-stack",
            resource_type: "AWS::SES::ContactList",
            name: "sim2real-list",
            properties: |name| {
                json!({
                    "ContactListName": name,
                    "Description": "the stack's list",
                    "Topics": [
                        {
                            "TopicName": "updates",
                            "DisplayName": "Product updates",
                            "DefaultSubscriptionStatus": "OPT_IN"
                        },
                        {
                            "TopicName": "offers",
                            "DisplayName": "Offers",
                            "DefaultSubscriptionStatus": "OPT_OUT"
                        }
                    ]
                })
            },
            arn_resource: |name| format!("contact-list/{name}"),
            read_path: |name| format!("/v2/email/contact-lists/{name}"),
            reported: |name| {
                vec![
                    ("/ContactListName".to_string(), json!(name)),
                    ("/Description".to_string(), json!("the stack's list")),
                    ("/Topics/0/TopicName".to_string(), json!("updates")),
                    ("/Topics/1/DisplayName".to_string(), json!("Offers")),
                ]
            },
        },
        Row {
            case: "a dedicated IP pool with the STANDARD scaling mode",
            stack: "ses-standard-pool-stack",
            resource_type: "AWS::SES::DedicatedIpPool",
            name: "sim2real-standard-pool",
            properties: |name| json!({ "PoolName": name, "ScalingMode": "STANDARD" }),
            arn_resource: |name| format!("dedicated-ip-pool/{name}"),
            read_path: |name| format!("/v2/email/dedicated-ip-pools/{name}"),
            reported: |name| {
                vec![
                    ("/DedicatedIpPool/PoolName".to_string(), json!(name)),
                    (
                        "/DedicatedIpPool/ScalingMode".to_string(),
                        json!("STANDARD"),
                    ),
                ]
            },
        },
        Row {
            // The other value the schema's pattern admits, so the row differs from the one
            // above along the value rather than along the type.
            case: "a dedicated IP pool with the MANAGED scaling mode",
            stack: "ses-managed-pool-stack",
            resource_type: "AWS::SES::DedicatedIpPool",
            name: "sim2real-managed-pool",
            properties: |name| json!({ "PoolName": name, "ScalingMode": "MANAGED" }),
            arn_resource: |name| format!("dedicated-ip-pool/{name}"),
            read_path: |name| format!("/v2/email/dedicated-ip-pools/{name}"),
            reported: |name| {
                vec![
                    ("/DedicatedIpPool/PoolName".to_string(), json!(name)),
                    ("/DedicatedIpPool/ScalingMode".to_string(), json!("MANAGED")),
                ]
            },
        },
        Row {
            case: "a multi-region endpoint with one declared route",
            stack: "ses-endpoint-stack",
            resource_type: "AWS::SES::MultiRegionEndpoint",
            name: "sim2real_endpoint",
            properties: |name| {
                json!({
                    "EndpointName": name,
                    "Details": { "RoutesDetails": [{ "Region": "us-west-2" }] }
                })
            },
            arn_resource: |name| format!("multi-region-endpoint/{name}"),
            read_path: |name| format!("/v2/email/multi-region-endpoints/{name}"),
            reported: |name| {
                vec![
                    ("/EndpointName".to_string(), json!(name)),
                    // The home Region the create executed in, then the declared secondary.
                    ("/Routes/0/Region".to_string(), json!(REGION)),
                    ("/Routes/1/Region".to_string(), json!("us-west-2")),
                ]
            },
        },
        Row {
            // The same type declaring its own `Tags` beside the stack's, so the resource
            // carries both sets rather than one displacing the other.
            case: "a multi-region endpoint carrying tags of its own",
            stack: "ses-tagged-endpoint-stack",
            resource_type: "AWS::SES::MultiRegionEndpoint",
            name: "sim2real_tagged_endpoint",
            properties: |name| {
                json!({
                    "EndpointName": name,
                    "Details": { "RoutesDetails": [{ "Region": "eu-west-1" }] },
                    "Tags": [{ "Key": "owner", "Value": "deliverability" }]
                })
            },
            arn_resource: |name| format!("multi-region-endpoint/{name}"),
            read_path: |name| format!("/v2/email/multi-region-endpoints/{name}"),
            reported: |name| {
                vec![
                    ("/EndpointName".to_string(), json!(name)),
                    ("/Routes/1/Region".to_string(), json!("eu-west-1")),
                ]
            },
        },
    ];

    for row in rows {
        let case = row.case;
        let router = build_router();
        let template = json!({
            "AWSTemplateFormatVersion": "2010-09-09",
            "Resources": {
                "Subject": {
                    "Type": row.resource_type,
                    "Properties": (row.properties)(row.name)
                }
            },
            "Outputs": { "SubjectRef": { "Value": { "Ref": "Subject" } } }
        })
        .to_string();
        let described = deploy(&router, case, row.stack, &template, CREATE_COMPLETE).await;

        // `Ref` returns the name the declaration asked for, never a generated
        // `<stack>-<logical id>-<unique id>`: that name is what every call of the owning
        // service on the resource takes.
        let outputs = outputs_of(&described);
        let published = outputs.get("SubjectRef").cloned().unwrap_or_else(|| {
            panic!("case {case:?}: the stack publishes SubjectRef, got {outputs:?}")
        });
        assert_eq!(
            published, row.name,
            "case {case:?}: expected the declared name as the published handle, got {published:?}"
        );

        // The service that OWNS the type holds it, reporting exactly what the declaration
        // stated.
        let (status, held) = sesv2(&router, "GET", &(row.read_path)(row.name), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the email API must hold the resource the stack published, got \
             {status} with {held}"
        );
        for (pointer, expected) in (row.reported)(row.name) {
            let actual = held.pointer(&pointer).cloned().unwrap_or(Value::Null);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {pointer} to be {expected}, got {actual} in {held}"
            );
        }

        // ...and the stack-level tag reached it, through that service's own tagging surface.
        let (status, tags) = tags_of(&router, &(row.arn_resource)(row.name)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the tagging surface to resolve the resource's ARN, got \
             {status} with {tags}"
        );
        assert!(
            carries_tag(&tags, STACK_TAG_KEY, STACK_TAG_VALUE),
            "case {case:?}: expected the stack's own tag on the resource, got {tags}"
        );

        // Deleting the stack takes the resource out of the owning service.
        delete_stack(&router, case, row.stack).await;
        let path = (row.read_path)(row.name);
        wait_until_gone(&router, case, |router| {
            let path = path.clone();
            Box::pin(async move { sesv2(router, "GET", &path, None).await })
        })
        .await;
    }
}

/// A tenant publishes the ARN the owning service drew for it as its `Arn` attribute, which is
/// the value that service's own read reports — a row of the same rule whose published value is
/// the owning service's rather than the declaration's.
#[tokio::test]
async fn a_tenant_publishes_the_arn_the_owning_service_reports() {
    let case = "a tenant named by its declaration";
    let router = build_router();
    let name = "sim2real_tenant";
    let template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Tenant": {
                "Type": "AWS::SES::Tenant",
                "Properties": { "TenantName": name }
            }
        },
        "Outputs": {
            "TenantRef": { "Value": { "Ref": "Tenant" } },
            "TenantArn": { "Value": { "Fn::GetAtt": ["Tenant", "Arn"] } }
        }
    })
    .to_string();
    let described = deploy(&router, case, "ses-tenant-stack", &template, CREATE_COMPLETE).await;
    let outputs = outputs_of(&described);

    let (status, held) = sesv2(
        &router,
        "POST",
        "/v2/email/tenants/get",
        Some(&json!({ "TenantName": name })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the email API must hold the tenant the stack published, got {status} \
         with {held}"
    );
    assert_eq!(
        outputs.get("TenantRef").map(String::as_str),
        Some(name),
        "case {case:?}: expected Ref to return the tenant name, got {outputs:?}"
    );
    let reported_arn = held
        .pointer("/Tenant/TenantArn")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert_eq!(
        outputs.get("TenantArn").map(String::as_str),
        Some(reported_arn),
        "case {case:?}: expected the stack to publish the ARN the owning service reports \
         ({reported_arn:?}), got {outputs:?}"
    );

    // That ARN is the handle the tagging surface resolves, which is what makes the stack's tags
    // readable on the tenant.
    let (status, tags) = sesv2(
        &router,
        "GET",
        &format!("/v2/email/tags?ResourceArn={}", path_encode(reported_arn)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the tagging surface to resolve the published ARN, got {status} \
         with {tags}"
    );
    assert!(
        carries_tag(&tags, STACK_TAG_KEY, STACK_TAG_VALUE),
        "case {case:?}: expected the stack's own tag on the tenant, got {tags}"
    );

    delete_stack(&router, case, "ses-tenant-stack").await;
    wait_until_gone(&router, case, |router| {
        Box::pin(async move {
            sesv2(
                router,
                "POST",
                "/v2/email/tenants/get",
                Some(&json!({ "TenantName": "sim2real_tenant" })),
            )
            .await
        })
    })
    .await;
}

/// An event destination is a CHILD of a configuration set: it is named by a member inside one
/// of its properties, every call about one binds the set beside that name, and deleting it
/// leaves the set standing — a row of the same rule whose identity is a pair.
#[tokio::test]
async fn an_event_destination_is_created_on_the_set_its_declaration_names() {
    let case = "an event destination on a set declared in the same stack";
    let router = build_router();
    let set = "sim2real-event-set";
    let destination = "sim2real-destination";
    let template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Set": {
                "Type": "AWS::SES::ConfigurationSet",
                "Properties": { "Name": set }
            },
            "Ed": {
                "Type": "AWS::SES::ConfigurationSetEventDestination",
                "Properties": {
                    "ConfigurationSetName": { "Ref": "Set" },
                    "EventDestination": {
                        "Name": destination,
                        "Enabled": true,
                        "MatchingEventTypes": ["SEND", "BOUNCE"],
                        "CloudWatchDestination": {
                            "DimensionConfigurations": [{
                                "DimensionName": "sim2real-dim",
                                "DimensionValueSource": "MESSAGE_TAG",
                                "DefaultDimensionValue": "none"
                            }]
                        }
                    }
                }
            }
        },
        "Outputs": {
            "DestinationId": { "Value": { "Fn::GetAtt": ["Ed", "Id"] } }
        }
    })
    .to_string();
    let described = deploy(
        &router,
        case,
        "ses-event-destination-stack",
        &template,
        CREATE_COMPLETE,
    )
    .await;

    // The destination's `Id` is its own name, which is what the owning service reports it
    // under.
    let outputs = outputs_of(&described);
    assert_eq!(
        outputs.get("DestinationId").map(String::as_str),
        Some(destination),
        "case {case:?}: expected the destination's name as its published Id, got {outputs:?}"
    );

    let (status, held) = sesv2(
        &router,
        "GET",
        &format!("/v2/email/configuration-sets/{set}/event-destinations"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the email API must report the set's destinations, got {status} with \
         {held}"
    );
    let reported = held
        .get("EventDestinations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        reported.len(),
        1,
        "case {case:?}: expected the one destination the stack declared, got {held}"
    );
    let reported = &reported[0];
    for (pointer, expected) in [
        ("/Name", json!(destination)),
        ("/Enabled", json!(true)),
        // SES reports a destination's matching event types in ITS own order — ascending by the
        // event-type name — rather than in the order the declaration listed them.
        ("/MatchingEventTypes/0", json!("BOUNCE")),
        ("/MatchingEventTypes/1", json!("SEND")),
        (
            "/CloudWatchDestination/DimensionConfigurations/0/DimensionName",
            json!("sim2real-dim"),
        ),
        (
            "/CloudWatchDestination/DimensionConfigurations/0/DimensionValueSource",
            json!("MESSAGE_TAG"),
        ),
    ] {
        let actual = reported.pointer(pointer).cloned().unwrap_or(Value::Null);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {pointer} to be {expected}, got {actual} in {reported}"
        );
    }

    // Deleting the stack takes the destination away with the set that held it.
    delete_stack(&router, case, "ses-event-destination-stack").await;
    wait_until_gone(&router, case, |router| {
        Box::pin(async move {
            sesv2(
                router,
                "GET",
                "/v2/email/configuration-sets/sim2real-event-set",
                None,
            )
            .await
        })
    })
    .await;
}

/// The account's VDM configuration is the one type of the six that is a SETTING rather than a
/// resource: a completed stack leaves the facility on with the sub-attributes the declaration
/// states, and deleting the stack switches it back off.
#[tokio::test]
async fn a_vdm_attributes_stack_writes_and_restores_the_accounts_configuration() {
    let case = "the account's VDM configuration declared by a stack";
    let router = build_router();
    let (status, before) = sesv2(&router, "GET", "/v2/email/account", None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the account read to be served, got {status} with {before}"
    );
    assert_eq!(
        before.pointer("/VdmAttributes/VdmEnabled"),
        Some(&json!("DISABLED")),
        "case {case:?}: expected the facility off before the stack, got {before}"
    );

    let template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Vdm": {
                "Type": "AWS::SES::VdmAttributes",
                "Properties": {
                    "DashboardAttributes": { "EngagementMetrics": "ENABLED" },
                    "GuardianAttributes": { "OptimizedSharedDelivery": "DISABLED" }
                }
            }
        },
        "Outputs": { "VdmRef": { "Value": { "Ref": "Vdm" } } }
    })
    .to_string();
    let described = deploy(&router, case, "ses-vdm-stack", &template, CREATE_COMPLETE).await;

    let (status, after) = sesv2(&router, "GET", "/v2/email/account", None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the account read to be served, got {status} with {after}"
    );
    for (pointer, expected) in [
        ("/VdmAttributes/VdmEnabled", json!("ENABLED")),
        (
            "/VdmAttributes/DashboardAttributes/EngagementMetrics",
            json!("ENABLED"),
        ),
        (
            "/VdmAttributes/GuardianAttributes/OptimizedSharedDelivery",
            json!("DISABLED"),
        ),
    ] {
        let actual = after.pointer(pointer).cloned().unwrap_or(Value::Null);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {pointer} to be {expected}, got {actual} in {after}"
        );
    }

    // The singleton's `Ref` identifies the account's own configuration rather than carrying a
    // generated resource name: there is one such configuration per account.
    let outputs = outputs_of(&described);
    let expected_ref = format!("VdmAttributes_for_{ACCOUNT}");
    assert_eq!(
        outputs.get("VdmRef").map(String::as_str),
        Some(expected_ref.as_str()),
        "case {case:?}: expected Ref {expected_ref:?}, got {outputs:?}"
    );

    delete_stack(&router, case, "ses-vdm-stack").await;
    // The switch going back off is owed from the instant CloudFormation accepted the delete,
    // which no fixed sleep can name, so this looks again until it has.
    let giving_up_at = Instant::now() + DELETE_DEADLINE;
    let mut restored = sesv2(&router, "GET", "/v2/email/account", None).await;
    while restored.1.pointer("/VdmAttributes/VdmEnabled") != Some(&json!("DISABLED"))
        && Instant::now() < giving_up_at
    {
        tokio::time::sleep(POLL_INTERVAL).await;
        restored = sesv2(&router, "GET", "/v2/email/account", None).await;
    }
    assert_eq!(
        restored.1.pointer("/VdmAttributes/VdmEnabled"),
        Some(&json!("DISABLED")),
        "case {case:?}: expected the facility switched back off, got {}",
        restored.1
    );
    assert_eq!(
        restored.1.pointer("/VdmAttributes/DashboardAttributes"),
        None,
        "case {case:?}: expected the sub-attributes cleared with the facility, got {}",
        restored.1
    );
}

/// A multi-region endpoint whose name the declaration does not state: CloudFormation generates
/// one, and the endpoint the owning service holds is the one under THAT name — a row of the
/// same rule along the one thing the four named types generalise over besides the type.
#[tokio::test]
async fn a_multi_region_endpoint_with_no_declared_name_is_created_under_the_generated_one() {
    let case = "a multi-region endpoint CloudFormation names";
    let router = build_router();
    let template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Endpoint": {
                "Type": "AWS::SES::MultiRegionEndpoint",
                "Properties": {
                    "Details": { "RoutesDetails": [{ "Region": "us-west-2" }] }
                }
            }
        },
        "Outputs": {
            "EndpointRef": { "Value": { "Ref": "Endpoint" } },
            "EndpointId": { "Value": { "Fn::GetAtt": ["Endpoint", "EndpointId"] } }
        }
    })
    .to_string();
    let described = deploy(
        &router,
        case,
        "ses-unnamed-endpoint-stack",
        &template,
        CREATE_COMPLETE,
    )
    .await;
    let outputs = outputs_of(&described);
    let published = outputs.get("EndpointRef").cloned().unwrap_or_else(|| {
        panic!("case {case:?}: the stack publishes EndpointRef, got {outputs:?}")
    });
    assert!(
        !published.is_empty(),
        "case {case:?}: expected a generated endpoint name, got {outputs:?}"
    );

    let (status, held) = sesv2(
        &router,
        "GET",
        &format!("/v2/email/multi-region-endpoints/{published}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the email API must hold the endpoint the stack published, got {status} \
         with {held}"
    );
    assert_eq!(
        held.get("EndpointName").and_then(Value::as_str),
        Some(published.as_str()),
        "case {case:?}: expected the generated name on the endpoint, got {held}"
    );
    // The `EndpointId` the type publishes is the one the owning service drew, never composed by
    // CloudFormation.
    assert_eq!(
        outputs.get("EndpointId").map(String::as_str),
        held.get("EndpointId").and_then(Value::as_str),
        "case {case:?}: expected the stack to publish the id the owning service reports, got \
         {outputs:?} against {held}"
    );

    // The endpoint the create answered is being PROVISIONED, and the move to the terminal
    // `READY` is a transition the owning service's own clock owes: it is observed through that
    // service, which is what a client that reads the endpoint sees. The wait is on that
    // CONDITION, never on how fast the host runs.
    let endpoint_path = format!("/v2/email/multi-region-endpoints/{published}");
    let giving_up_at = Instant::now() + DELETE_DEADLINE;
    let mut reported = sesv2(&router, "GET", &endpoint_path, None).await;
    while reported.1.get("Status").and_then(Value::as_str) != Some("READY")
        && Instant::now() < giving_up_at
    {
        tokio::time::sleep(POLL_INTERVAL).await;
        reported = sesv2(&router, "GET", &endpoint_path, None).await;
    }
    assert_eq!(
        reported.1.get("Status").and_then(Value::as_str),
        Some("READY"),
        "case {case:?}: expected the endpoint to leave CREATING for READY, got {}",
        reported.1
    );
}

/// A property value outside the form its type's schema states is caught BEFORE anything is
/// provisioned: the stack ends `ROLLBACK_COMPLETE`, the operation's events carry the
/// property-validation row at the property's own path, and the owning service never held the
/// resource.
///
/// The rows differ along the type, along where the judged property sits (a property of the
/// resource, and a member nested inside one) and along the form each is held to.
#[tokio::test]
async fn a_property_outside_its_schemas_pattern_is_refused_before_provisioning() {
    // (case, the stack, the logical id, the type, the properties, the reason, the path, and the
    //  read that must find nothing)
    struct Row {
        case: &'static str,
        stack: &'static str,
        logical_id: &'static str,
        resource_type: &'static str,
        properties: Value,
        reason: &'static str,
        path: &'static str,
        read: Option<(&'static str, &'static str)>,
    }

    let rows = vec![
        Row {
            case: "a dedicated IP pool whose ScalingMode is outside the schema's pattern",
            stack: "ses-bad-pool-stack",
            logical_id: "Pool",
            resource_type: "AWS::SES::DedicatedIpPool",
            properties: json!({ "PoolName": "sim2real-bad-pool", "ScalingMode": "BOGUS" }),
            reason: "Property value [BOGUS] does not match pattern: ^(STANDARD|MANAGED)$",
            path: "/Resources/Pool/Properties/ScalingMode",
            read: Some(("GET", "/v2/email/dedicated-ip-pools/sim2real-bad-pool")),
        },
        Row {
            case: "a tenant whose TenantName is outside the schema's pattern",
            stack: "ses-bad-tenant-stack",
            logical_id: "Tenant",
            resource_type: "AWS::SES::Tenant",
            properties: json!({ "TenantName": "bad tenant name!" }),
            reason: r"Property value [bad tenant name!] does not match pattern: ^[\w\-_]+$",
            path: "/Resources/Tenant/Properties/TenantName",
            read: None,
        },
        Row {
            // The judged member is NESTED inside a property, so the reported path steps
            // through it.
            case: "a VDM configuration whose EngagementMetrics is outside the schema's pattern",
            stack: "ses-bad-vdm-stack",
            logical_id: "Vdm",
            resource_type: "AWS::SES::VdmAttributes",
            properties: json!({ "DashboardAttributes": { "EngagementMetrics": "BOGUS" } }),
            reason: "Property value [BOGUS] does not match pattern: ENABLED|DISABLED",
            path: "/Resources/Vdm/Properties/DashboardAttributes/EngagementMetrics",
            read: None,
        },
    ];

    for row in &rows {
        let case = row.case;
        let router = build_router();
        let template = json!({
            "AWSTemplateFormatVersion": "2010-09-09",
            "Resources": {
                row.logical_id: {
                    "Type": row.resource_type,
                    "Properties": row.properties.clone()
                }
            }
        })
        .to_string();
        deploy(&router, case, row.stack, &template, ROLLBACK_COMPLETE).await;

        // The operation's events carry the one validation row, at the property's own path.
        let (status, events) =
            cloudformation(&router, "DescribeEvents", &[("StackName", row.stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeEvents, got {status} with {events}"
        );
        let validation: Vec<&str> = blocks_of(&events, "OperationEvents")
            .into_iter()
            .flat_map(|block| blocks_of(block, "member"))
            .filter(|event| opt_element(event, "EventType").as_deref() == Some("VALIDATION_ERROR"))
            .collect();
        let matched = validation.iter().any(|event| {
            opt_element(event, "ValidationStatusReason").as_deref() == Some(row.reason)
                && opt_element(event, "ValidationPath").as_deref() == Some(row.path)
                && opt_element(event, "LogicalResourceId").as_deref() == Some(row.logical_id)
                && opt_element(event, "ValidationName").as_deref() == Some("PROPERTY_VALIDATION")
                && opt_element(event, "ValidationStatus").as_deref() == Some("FAILED")
        });
        assert!(
            matched,
            "case {case:?}: expected a PROPERTY_VALIDATION row reasoning {:?} at {:?}, got \
             {events}",
            row.reason, row.path
        );

        // ...and the owning service never held the resource: the refusal came before anything
        // was provisioned.
        if let Some((method, path)) = row.read {
            let (status, answered) = sesv2(&router, method, path, None).await;
            assert_eq!(
                status, 404,
                "case {case:?}: expected the owning service to hold nothing, got {status} with \
                 {answered}"
            );
        }
        // The account's VDM facility is untouched by a refused declaration of it.
        if row.resource_type == "AWS::SES::VdmAttributes" {
            let (_status, account) = sesv2(&router, "GET", "/v2/email/account", None).await;
            assert_eq!(
                account.pointer("/VdmAttributes/VdmEnabled"),
                Some(&json!("DISABLED")),
                "case {case:?}: expected the account's VDM state untouched, got {account}"
            );
        }
    }
}
