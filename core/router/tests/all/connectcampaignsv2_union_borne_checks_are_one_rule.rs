// SPDX-License-Identifier: CC0-1.0

//! WHICH layer refuses a constrained leaf that arrives behind a union member, driven
//! end to end through one operation of every ConnectCampaignsV2 handler that checks one.
//!
//! The service states that rule in ONE place — the union section of its `state` module —
//! and every handler that calls one of the union-borne checks names which side of it its
//! own check is on rather than restating the rule. What the rule says is observable from
//! the wire, because the boundary walk weighs the WHOLE input and states every violation
//! it found in one sentence, while a handler's check runs only once the boundary has
//! admitted the request:
//!
//! * where the union member is a STRUCTURE, the walk descends into it and judges it
//!   against that structure's own generated schema, so a leaf of it is stated in the SAME
//!   refusal as a violation of another member of the request — and the handler's own check
//!   over it is a BACKSTOP;
//! * where the union member is a bare STRING, and for a map KEY wherever one arrives, no
//!   walk weighed the leaf, so it is stated only once every member the walk does reach is
//!   admissible — the handler's check is the FIRST and only line of defence.
//!
//! Each row below sends the same union-borne offender twice: alone, and beside a violation
//! of another member of the same request (the campaign name, the campaign id, the client
//! token or the instance id — each a constrained member the walk reaches). What the second
//! answer NAMES is what tells the two classes apart.
//!
//! It is cross-service because the campaign and the onboarded Connect instance these rows
//! are refused against exist only through Amazon Connect's own instance registry: the
//! fixture moves one instance through BOTH stores — registered with Connect, onboarded to
//! Campaigns — so each row's control request is answered by a handler that found its
//! resource rather than by a lookup that did not.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_connect_amazonconnectservice::state as connect_state;
use service_com_amazonaws_connectcampaignsv2_amazonconnectcampaignservicev2::state as campaigns_state;
use smithy_server_runtime::MultiServiceRouter;

/// The region every row signs for: one region holds every record the fixture writes, and
/// nothing in the rule under test is region-dependent.
const REGION: &str = "us-east-1";

/// How long the fixture waits for the clock-owed onboarding job to settle before giving
/// up: generous, because the wait is on the job's reported status and not on a span of
/// the clock.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// The instant every outbound request below expires at — far enough ahead that no row is
/// about expiry.
const FAR_FUTURE: &str = "2099-01-01T00:00:00Z";

/// A well-formed ARN one character SHORT of what `Arn` admits (`@length` 20..500, from
/// `smithy_query(query="shape", shape="Arn")`), so the clause it draws is the length
/// minimum and nothing else.
const TOO_SHORT_ARN: &str = "arn:a:a:aa-aa-1:a:x";

/// An ARN `Arn` admits, used wherever a row needs the same member to be admissible.
const GOOD_ARN: &str = "arn:aws:profile:us-east-1:000000000000:domains/d-1";

/// A value `LambdaArn` refuses on its `@pattern` (`smithy_query(query="shape",
/// shape="LambdaArn")`) and one it admits.
const BAD_LAMBDA_ARN: &str = "not-a-lambda-arn";
const GOOD_LAMBDA_ARN: &str = "arn:aws:lambda:us-east-1:000000000000:function:probe";

/// A key `AttributeName` refuses (`@pattern ^[a-zA-Z0-9\-_]+$`) and one it admits.
const BAD_ATTRIBUTE_KEY: &str = "bad key!";
const GOOD_ATTRIBUTE_KEY: &str = "CustomerId";

/// A key outside the model's `EventType` catalog, and one inside it (source:
/// `EVENT_TYPE_VALUES` in that crate's `ops::types`).
const BAD_EVENT_TYPE: &str = "NOT_AN_EVENT_TYPE";
const GOOD_EVENT_TYPE: &str = "Campaign-Telephony";

/// A `clientToken` outside `ClientToken`'s `@pattern` and one inside it.
const BAD_CLIENT_TOKEN: &str = "bad token!";
const GOOD_CLIENT_TOKEN: &str = "probe-token";

/// A campaign id outside `CampaignId`'s `@pattern` (`^[-:/a-zA-Z0-9]+$`).
const BAD_CAMPAIGN_ID: &str = "bad!id";

/// A `connectInstanceId` outside `InstanceId`'s `@pattern` (`^[-_.a-zA-Z0-9]+$`).
const BAD_INSTANCE_ID: &str = "bad!instance";

/// Which side of the one rule a union-borne check stands on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    /// The leaf sits inside a STRUCTURE behind the union member, so the boundary walk
    /// descends to it and the handler's check backstops that walk.
    Structure,
    /// The union member IS the string carrying the constraint, so no walk weighed it.
    BareString,
    /// A map's KEY, which no walk validates wherever it arrives.
    MapKey,
}

impl Class {
    /// Whether the centralized walk reaches this leaf, and so states it beside a
    /// violation of another member of the same request.
    fn reached_by_the_walk(self) -> bool {
        matches!(self, Class::Structure)
    }
}

/// One request to drive.
struct Request {
    method: &'static str,
    path: String,
    body: Value,
}

/// One union-borne leaf of one operation, with the three requests that place it.
struct Row {
    operation: &'static str,
    class: Class,
    /// The union-borne offender on its own, every other member admissible.
    alone: Request,
    /// The same offender beside a violation of another member, one the walk reaches.
    beside: Request,
    /// The same request with the union-borne leaf admissible too.
    admissible: Request,
    /// The member path a refusal names the union-borne leaf by.
    leaf: String,
    /// The member path the other violation is named by.
    other: &'static str,
}

/// The router under test together with the engine both services share.
struct Harness {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

/// Amazon Connect and ConnectCampaignsV2 mounted on ONE engine, as the assembled
/// emulator mounts them, over a fresh store.
fn harness() -> Harness {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signature verification is the core's concern; the authorization header below is a
    // routing signal only.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_connect_amazonconnectservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_connectcampaignsv2_amazonconnectcampaignservicev2::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    Harness { router, engine }
}

/// Drive one ConnectCampaignsV2 request and answer its status and parsed body.
async fn call(harness: &Harness, request: &Request) -> (u16, Value) {
    let payload = if request.body.is_null() {
        Bytes::new()
    } else {
        Bytes::from(serde_json::to_vec(&request.body).expect("a test body always serializes"))
    };
    let built = http::Request::builder()
        .method(request.method)
        .uri(format!("http://localhost{}", request.path))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/connect-campaigns/\
                 aws4_request, SignedHeaders=host, Signature=0123456789abcdef"
            ),
        )
        .header("content-type", "application/json")
        .body(payload)
        .expect("a well-formed test request");
    let response = harness.router.dispatch(built).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The error code a refusal carries (restJson1 puts it in `__type`).
fn error_code(body: &Value) -> &str {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
}

/// The message a refusal carries. `PutOutboundRequestBatch` nests its envelope in a
/// one-member JSON document, which the clause still reads as text, so every row can look
/// for the member paths in the same string.
fn message(body: &Value) -> &str {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
}

/// Give the account the Connect instance `instance` in Amazon Connect's OWN registry
/// inside the shared engine — the registry every Campaigns instance gate is resolved
/// against.
fn register_connect_instance(harness: &Harness, instance: &str) {
    assert!(
        connect_state::register_instance(&*harness.engine, REGION, instance),
        "instance {instance:?}: Amazon Connect's registry took no record"
    );
}

/// Onboard `instance` to Campaigns and return once its clock-owed job reports SUCCEEDED,
/// so the instance really holds a configuration.
async fn onboard(harness: &Harness, instance: &str) {
    register_connect_instance(harness, instance);
    let (status, body) = call(
        harness,
        &Request {
            method: "PUT",
            path: format!("/v2/connect-instance/{instance}/onboarding"),
            body: json!({"encryptionConfig": {"enabled": false}}),
        },
    )
    .await;
    assert_eq!(
        status, 200,
        "instance {instance}: expected the onboarding job to start, got {status} {body}"
    );
    // The wait is on the job's reported STATUS, not on a span of the clock: it is read
    // again until it has settled, under a deadline generous enough for a loaded host.
    let deadline = Instant::now() + campaigns_state::ONBOARDING_JOB_DURATION + SETTLE_DEADLINE;
    loop {
        let (status, body) = call(
            harness,
            &Request {
                method: "GET",
                path: format!("/v2/connect-instance/{instance}/onboarding"),
                body: Value::Null,
            },
        )
        .await;
        let reported = body
            .pointer("/connectInstanceOnboardingJobStatus/status")
            .and_then(Value::as_str);
        if status == 200 && reported == Some(campaigns_state::ONBOARDING_STATUS_SUCCEEDED) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "instance {instance}: the onboarding job never reported SUCCEEDED, last answer \
             {status} {body}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A campaign on `instance`, minted through the API that owns one, so the rows that
/// replace a source or buffer a batch run against a campaign the store really holds.
async fn create_campaign(harness: &Harness, instance: &str, name: &str) -> String {
    let (status, body) = call(
        harness,
        &Request {
            method: "PUT",
            path: "/v2/campaigns".to_string(),
            body: json!({
                "name": name,
                "connectInstanceId": instance,
                // `outboundMode` and `defaultOutboundConfig` are both required.
                "channelSubtypeConfig": {"telephony": {
                    "outboundMode": {"agentless": {}},
                    "defaultOutboundConfig": {"connectContactFlowId": "flow-0001"},
                }},
            }),
        },
    )
    .await;
    assert_eq!(
        status, 200,
        "campaign {name:?}: expected the create to be served, got {status} {body}"
    );
    body["id"]
        .as_str()
        .expect("a minted campaign id")
        .to_string()
}

/// A `CreateCampaign` body for `instance` under `name`, sourced from `source`.
fn create_body(instance: &str, name: &str, source: Value) -> Value {
    json!({
        "name": name,
        "connectInstanceId": instance,
        "channelSubtypeConfig": {"telephony": {
            "outboundMode": {"agentless": {}},
            "defaultOutboundConfig": {"connectContactFlowId": "flow-0001"},
        }},
        "source": source,
    })
}

/// One outbound request of a batch: an SMS channel carrying `template_arn` when given and
/// `keys` as its template-parameter map, under the client token `token`.
fn outbound_request(token: &str, template_arn: Option<&str>, keys: &[&str]) -> Value {
    let mut parameters = json!({
        "destinationPhoneNumber": "+15555550101",
        "templateParameters": keys
            .iter()
            .map(|key| ((*key).to_string(), json!("v")))
            .collect::<serde_json::Map<String, Value>>(),
    });
    if let Some(arn) = template_arn {
        parameters["templateArn"] = json!(arn);
    }
    json!({
        "clientToken": token,
        "expirationTime": FAR_FUTURE,
        "channelSubtypeParameters": {"sms": parameters},
    })
}

/// Every union-borne check this service makes, one row per leaf CLASS of each: the three
/// `Source` and `ChannelSubtypeParameters` call sites the rule is stated for, and the
/// `IntegrationConfig` / `IntegrationIdentifier` ones beside them.
fn rows(instance: &str, campaign: &str) -> Vec<Row> {
    let campaigns = "/v2/campaigns".to_string();
    let source_path = |id: &str| format!("/v2/campaigns/{id}/source");
    let batch_path = |id: &str| format!("/v2/campaigns/{id}/outbound-requests");
    let integrations = format!("/v2/connect-instance/{instance}/integrations");
    let bad_integrations = format!("/v2/connect-instance/{BAD_INSTANCE_ID}/integrations");
    let event_trigger = |arn: &str| json!({"eventTrigger": {"customerProfilesDomainArn": arn}});
    let segment = |arn: &str| json!({"customerProfilesSegmentArn": arn});
    let profiles = |key: &str| {
        json!({"customerProfiles": {
            "domainArn": GOOD_ARN,
            "objectTypeNames": {key: "type-name"},
        }})
    };
    let lambda = |arn: &str| json!({"lambda": {"functionArn": arn}});

    vec![
        Row {
            operation: "CreateCampaign",
            class: Class::Structure,
            alone: Request {
                method: "PUT",
                path: campaigns.clone(),
                body: create_body(instance, "structure-arm", event_trigger(TOO_SHORT_ARN)),
            },
            beside: Request {
                method: "PUT",
                path: campaigns.clone(),
                // The empty name is outside `CampaignName`'s `@length` 1..127.
                body: create_body(instance, "", event_trigger(TOO_SHORT_ARN)),
            },
            admissible: Request {
                method: "PUT",
                path: campaigns.clone(),
                body: create_body(instance, "structure-arm-admitted", event_trigger(GOOD_ARN)),
            },
            leaf: "source.eventTrigger.customerProfilesDomainArn".to_string(),
            other: "name",
        },
        Row {
            operation: "CreateCampaign",
            class: Class::BareString,
            alone: Request {
                method: "PUT",
                path: campaigns.clone(),
                body: create_body(instance, "bare-string-arm", segment(TOO_SHORT_ARN)),
            },
            beside: Request {
                method: "PUT",
                path: campaigns.clone(),
                body: create_body(instance, "", segment(TOO_SHORT_ARN)),
            },
            admissible: Request {
                method: "PUT",
                path: campaigns.clone(),
                body: create_body(instance, "bare-string-arm-admitted", segment(GOOD_ARN)),
            },
            leaf: "source.customerProfilesSegmentArn".to_string(),
            other: "name",
        },
        Row {
            operation: "UpdateCampaignSource",
            class: Class::Structure,
            alone: Request {
                method: "POST",
                path: source_path(campaign),
                body: json!({"source": event_trigger(TOO_SHORT_ARN)}),
            },
            beside: Request {
                method: "POST",
                // The id is outside `CampaignId`'s `@pattern`.
                path: source_path(BAD_CAMPAIGN_ID),
                body: json!({"source": event_trigger(TOO_SHORT_ARN)}),
            },
            admissible: Request {
                method: "POST",
                path: source_path(campaign),
                body: json!({"source": event_trigger(GOOD_ARN)}),
            },
            leaf: "source.eventTrigger.customerProfilesDomainArn".to_string(),
            other: "id",
        },
        Row {
            operation: "UpdateCampaignSource",
            class: Class::BareString,
            alone: Request {
                method: "POST",
                path: source_path(campaign),
                body: json!({"source": segment(TOO_SHORT_ARN)}),
            },
            beside: Request {
                method: "POST",
                path: source_path(BAD_CAMPAIGN_ID),
                body: json!({"source": segment(TOO_SHORT_ARN)}),
            },
            admissible: Request {
                method: "POST",
                path: source_path(campaign),
                body: json!({"source": segment(GOOD_ARN)}),
            },
            leaf: "source.customerProfilesSegmentArn".to_string(),
            other: "id",
        },
        Row {
            operation: "PutOutboundRequestBatch",
            class: Class::Structure,
            alone: Request {
                method: "PUT",
                path: batch_path(campaign),
                body: json!({"outboundRequests": [outbound_request(
                    GOOD_CLIENT_TOKEN,
                    Some(TOO_SHORT_ARN),
                    &[GOOD_ATTRIBUTE_KEY],
                )]}),
            },
            beside: Request {
                method: "PUT",
                path: batch_path(campaign),
                // The token is outside `ClientToken`'s `@pattern`.
                body: json!({"outboundRequests": [outbound_request(
                    BAD_CLIENT_TOKEN,
                    Some(TOO_SHORT_ARN),
                    &[GOOD_ATTRIBUTE_KEY],
                )]}),
            },
            admissible: Request {
                method: "PUT",
                path: batch_path(campaign),
                body: json!({"outboundRequests": [outbound_request(
                    GOOD_CLIENT_TOKEN,
                    Some(GOOD_ARN),
                    &[GOOD_ATTRIBUTE_KEY],
                )]}),
            },
            leaf: "outboundRequests.1.member.channelSubtypeParameters.sms.templateArn".to_string(),
            other: "outboundRequests.1.member.clientToken",
        },
        Row {
            operation: "PutOutboundRequestBatch",
            class: Class::MapKey,
            alone: Request {
                method: "PUT",
                path: batch_path(campaign),
                body: json!({"outboundRequests": [outbound_request(
                    GOOD_CLIENT_TOKEN,
                    Some(GOOD_ARN),
                    &[BAD_ATTRIBUTE_KEY],
                )]}),
            },
            beside: Request {
                method: "PUT",
                path: batch_path(campaign),
                body: json!({"outboundRequests": [outbound_request(
                    BAD_CLIENT_TOKEN,
                    Some(GOOD_ARN),
                    &[BAD_ATTRIBUTE_KEY],
                )]}),
            },
            admissible: Request {
                method: "PUT",
                path: batch_path(campaign),
                body: json!({"outboundRequests": [outbound_request(
                    GOOD_CLIENT_TOKEN,
                    Some(GOOD_ARN),
                    &[GOOD_ATTRIBUTE_KEY],
                )]}),
            },
            // A map key is named the way the walk's own path builder spells a map entry.
            leaf: format!(
                "outboundRequests.1.member.channelSubtypeParameters.sms.templateParameters.\
                 {BAD_ATTRIBUTE_KEY}.member"
            ),
            other: "outboundRequests.1.member.clientToken",
        },
        Row {
            operation: "PutConnectInstanceIntegration",
            class: Class::Structure,
            alone: Request {
                method: "PUT",
                path: integrations.clone(),
                body: json!({"integrationConfig": lambda(BAD_LAMBDA_ARN)}),
            },
            beside: Request {
                method: "PUT",
                // The instance id is outside `InstanceId`'s `@pattern`.
                path: bad_integrations.clone(),
                body: json!({"integrationConfig": lambda(BAD_LAMBDA_ARN)}),
            },
            admissible: Request {
                method: "PUT",
                path: integrations.clone(),
                body: json!({"integrationConfig": lambda(GOOD_LAMBDA_ARN)}),
            },
            leaf: "integrationConfig.lambda.functionArn".to_string(),
            other: "connectInstanceId",
        },
        Row {
            operation: "PutConnectInstanceIntegration",
            class: Class::MapKey,
            alone: Request {
                method: "PUT",
                path: integrations.clone(),
                body: json!({"integrationConfig": profiles(BAD_EVENT_TYPE)}),
            },
            beside: Request {
                method: "PUT",
                path: bad_integrations.clone(),
                body: json!({"integrationConfig": profiles(BAD_EVENT_TYPE)}),
            },
            admissible: Request {
                method: "PUT",
                path: integrations.clone(),
                body: json!({"integrationConfig": profiles(GOOD_EVENT_TYPE)}),
            },
            leaf: format!("integrationConfig.customerProfiles.objectTypeNames.{BAD_EVENT_TYPE}.member"),
            other: "connectInstanceId",
        },
        Row {
            operation: "DeleteConnectInstanceIntegration",
            class: Class::Structure,
            alone: Request {
                method: "POST",
                path: format!("{integrations}/delete"),
                body: json!({"integrationIdentifier": lambda(BAD_LAMBDA_ARN)}),
            },
            beside: Request {
                method: "POST",
                path: format!("{bad_integrations}/delete"),
                body: json!({"integrationIdentifier": lambda(BAD_LAMBDA_ARN)}),
            },
            admissible: Request {
                method: "POST",
                path: format!("{integrations}/delete"),
                body: json!({"integrationIdentifier": lambda(GOOD_LAMBDA_ARN)}),
            },
            leaf: "integrationIdentifier.lambda.functionArn".to_string(),
            other: "connectInstanceId",
        },
    ]
}

/// Every union-borne check stands on the side of the rule its own class gives it: a leaf
/// behind a STRUCTURE arm is stated beside another member's violation, a bare-string arm's
/// value and a map key are not.
#[tokio::test]
async fn each_union_borne_check_is_the_line_of_defence_the_one_rule_gives_it() {
    let harness = harness();
    let instance = "union-borne-instance";
    onboard(&harness, instance).await;
    let campaign = create_campaign(&harness, instance, "union-borne-campaign").await;

    for row in rows(instance, &campaign) {
        let case = format!("{} / {:?}", row.operation, row.class);

        // The offender on its own: refused as a bad request, naming the leaf — whichever
        // layer stated it.
        let (status, body) = call(&harness, &row.alone).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for the union-borne value on its own, got \
             {status} {body}"
        );
        assert!(
            error_code(&body).ends_with("ValidationException"),
            "case {case:?}: expected ValidationException, got {:?}",
            error_code(&body)
        );
        assert!(
            message(&body).contains(&format!("at '{}'", row.leaf)),
            "case {case:?}: expected the refusal to name {:?}, got {:?}",
            row.leaf,
            message(&body)
        );

        // The same offender beside a violation of a member the walk DOES reach. The
        // other member is always stated; the union-borne leaf is stated with it exactly
        // when the walk reached that leaf too, which is what makes the handler's check
        // over it a backstop rather than the first line of defence.
        let (status, body) = call(&harness, &row.beside).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 beside the other member's violation, got \
             {status} {body}"
        );
        assert!(
            message(&body).contains(&format!("at '{}'", row.other)),
            "case {case:?}: expected the refusal to name {:?}, got {:?}",
            row.other,
            message(&body)
        );
        assert_eq!(
            message(&body).contains(&format!("at '{}'", row.leaf)),
            row.class.reached_by_the_walk(),
            "case {case:?}: expected the centralized walk to reach {:?} to be {}, got {:?}",
            row.leaf,
            row.class.reached_by_the_walk(),
            message(&body)
        );

        // And the same request with that leaf admissible is NOT a bad request: each row
        // above refuses the VALUE rather than the request it travelled in. What such a
        // call then answers — the created or updated resource, a lifecycle refusal, a
        // record it holds nothing for — is the owning crate's own suites' subject.
        let (status, body) = call(&harness, &row.admissible).await;
        assert_ne!(
            status, 400,
            "case {case:?}: expected the admissible value to clear both layers, got \
             {status} {body}"
        );
    }
}

/// The two classes are refused with the SAME sentence apart from the member path, so which
/// layer weighed a value is not something a caller can tell: the bare-string arm's ARN is
/// stated by the handler's own check and the structure arm's by the boundary walk, and both
/// read as the one validation envelope this service words every refusal with.
#[tokio::test]
async fn the_two_layers_state_one_value_with_one_sentence() {
    let harness = harness();
    let instance = "one-sentence-instance";
    onboard(&harness, instance).await;

    let sentence = |leaf: &str| {
        format!(
            "1 validation error detected: Value '{TOO_SHORT_ARN}' at '{leaf}' failed to satisfy \
             constraint: Member must have length greater than or equal to 20"
        )
    };
    // (case, the source carrying the same too-short ARN, the member path it is named by)
    let cases: [(&str, Value, &str); 2] = [
        (
            "the bare-string arm, stated by the handler's own check",
            json!({"customerProfilesSegmentArn": TOO_SHORT_ARN}),
            "source.customerProfilesSegmentArn",
        ),
        (
            "the structure arm, stated by the boundary walk",
            json!({"eventTrigger": {"customerProfilesDomainArn": TOO_SHORT_ARN}}),
            "source.eventTrigger.customerProfilesDomainArn",
        ),
    ];
    for (case, source, leaf) in cases {
        let (status, body) = call(
            &harness,
            &Request {
                method: "PUT",
                path: "/v2/campaigns".to_string(),
                body: create_body(instance, "one-sentence", source),
            },
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {body}"
        );
        assert_eq!(
            message(&body),
            sentence(leaf),
            "case {case:?}: expected the one envelope naming {leaf:?}, got {:?}",
            message(&body)
        );
    }
}
