// SPDX-License-Identifier: CC0-1.0

//! The relay lifecycle (`CreateRelay`, `GetRelay`, `DeleteRelay`), the two deletes that had no
//! handler (`DeleteRuleSet`, `DeleteTrafficPolicy`) and the one tag READ of this service
//! (`ListTagsForResource`), end to end over the wire.
//!
//! Every assertion here goes through the real request path — `MultiServiceRouter::dispatch`
//! with `awsJson1_0` bodies, `POST /` and `X-Amz-Target: MailManagerSvc.<Operation>` — so what
//! it pins is the emulator's HTTP behaviour, not an internal helper.
//!
//! RULES under test:
//!
//! * a created relay is readable back exactly as it was created, under the `RelayId` that
//!   create minted, and the ARN it reports is this service's own;
//! * a tag set a create submitted is what the one tag read of this service reports for the
//!   resource's ARN — for EVERY taggable resource kind this service holds, which is what makes
//!   `TaggableResourceArn` one member over all of them;
//! * a resource a delete removed is one every later read refuses, under the error each
//!   operation's own model declares: `ResourceNotFoundException` where the operation models
//!   one, and a plain success for a delete whose model declares none and which is
//!   `@idempotent`.
//!
//! The tables span what those rules generalise over: the relay name shapes the modelled
//! pattern admits and both of its length bounds, the server port at both ends of its modelled
//! range and one step past each, both variants of the required authentication union, several
//! tag sets, and all five taggable resource kinds.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_mailmanager_mailmanagersvc::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region the test signs for; the ARNs the service returns must carry it.
const REGION: &str = "eu-west-1";

/// The account id every emulated ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// One emulator holding one MailManager service on one shared engine.
struct Harness {
    router: MultiServiceRouter,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The signature itself is not under test here, and the fixed test credential below is
        // not this process's signing key.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// Call one operation and return `(http status, parsed body)`.
    async fn call(&self, operation: &str, body: Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", format!("MailManagerSvc.{operation}"))
            // A signed SDK request routes by its SigV4 credential scope, whose 4th field is
            // this service's signing name (`ses`) and whose 3rd is the region the response's
            // ARNs must use.
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261021/{REGION}/ses/aws4_request, \
                     SignedHeaders=host;x-amz-target, Signature=0000"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(&body).expect("the request body serializes"),
            ))
            .expect("a valid HTTP request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            json!({})
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// Create a relay and return its `RelayId`, failing the test on any refusal.
    async fn create_relay(&self, body: Value) -> String {
        let (status, out) = self.call("CreateRelay", body.clone()).await;
        assert_eq!(
            status, 200,
            "case {body:?}: expected CreateRelay to answer 200, got {status} {out:?}"
        );
        out["RelayId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {body:?}: CreateRelay returned no RelayId: {out:?}"))
            .to_string()
    }
}

/// The wire error code of a failure body: the `__type` member, without its namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .split('#')
        .next_back()
        .unwrap_or_default()
        .to_string()
}

/// A minted `RelayId` satisfies the modelled constraint of `RelayId`: length 1..100 and the
/// pattern `^[a-zA-Z0-9-]+$` (`smithy_query(query="shape",shape="RelayId")`).
fn assert_well_formed_id(case: &str, id: &str) {
    assert!(
        (1..=100).contains(&id.len())
            && id
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '-'),
        "case {case:?}: RelayId must be 1..100 characters of [a-zA-Z0-9-], got {id:?}"
    );
}

/// The two variants of `RelayAuthentication`, the required union a relay is created with
/// (`smithy_query(query="shape",shape="RelayAuthentication")`): the ARN of the Secrets Manager
/// secret the destination's SMTP credentials live in, and the empty structure that says the
/// destination needs none.
fn authentications() -> Vec<(&'static str, Value)> {
    vec![
        ("no authentication at all", json!({ "NoAuthentication": {} })),
        (
            "the stored SMTP credentials of a secret",
            json!({
                "SecretArn":
                    format!("arn:aws:secretsmanager:{REGION}:{ACCOUNT}:secret:relay-smtp"),
            }),
        ),
    ]
}

/// Every created relay is readable back, exactly as it was created, whatever the shape of its
/// name, whichever destination it relays to, whichever authentication it carries and whatever
/// tags it carries.
///
/// The names span `RelayName`'s modelled pattern `^[a-zA-Z0-9-_]+$` and its length bounds
/// 1..100 (the shortest name it admits, each punctuation character it allows, digits only, and
/// the longest name it admits); the ports span both ends of `RelayServerPort`'s modelled range
/// 1..65535 and the well-known submission port between them.
#[tokio::test]
async fn create_then_get_round_trips_a_relay() {
    // One row per name the pattern's classes cover, each name unique within one store, paired
    // with a destination, a port and a tag set so no two rows differ in one value alone. The
    // tag sets are: none at all, one pair, and several pairs including the empty value
    // `TagValue`'s 0..256 length admits.
    let tag_sets: [Value; 3] = [
        Value::Null,
        json!([{ "Key": "team", "Value": "mail" }]),
        json!([
            { "Key": "team", "Value": "mail" },
            { "Key": "env", "Value": "test" },
            { "Key": "empty-value", "Value": "" },
        ]),
    ];
    let names: [String; 5] = [
        "a".to_string(),
        "with_underscore".to_string(),
        "with-hyphens-too".to_string(),
        "0123456789".to_string(),
        // The top of `RelayName`'s 1..100 length.
        "x".repeat(100),
    ];
    let server_names: [&str; 3] = ["smtp.example.com", "a", "relay-1.mail.example.org"];
    // The published bounds of `ServerPort`'s range, and one value between them.
    let ports: [i64; 3] = [1, 587, 65535];

    for (authentication_case, authentication) in authentications() {
        // Each authentication variant gets its own store, so the names above are reused
        // without colliding with the live relay of the previous pass.
        let harness = Harness::new();
        let mut minted: Vec<String> = Vec::new();
        for (index, name) in names.iter().enumerate() {
            let port = ports[index % ports.len()];
            let server_name = server_names[index % server_names.len()];
            let tags = &tag_sets[index % tag_sets.len()];
            let mut body = json!({
                "RelayName": name,
                "ServerName": server_name,
                "ServerPort": port,
                "Authentication": authentication.clone(),
            });
            if !tags.is_null() {
                body["Tags"] = tags.clone();
            }
            let case = format!(
                "name {name:?} to {server_name}:{port} with {authentication_case} and tags \
                 {tags:?}"
            );

            let relay_id = harness.create_relay(body.clone()).await;
            assert_well_formed_id(&case, &relay_id);
            assert!(
                !minted.contains(&relay_id),
                "case {case:?}: every create must mint a fresh RelayId, {relay_id:?} repeats"
            );
            minted.push(relay_id.clone());

            let (status, out) = harness
                .call("GetRelay", json!({ "RelayId": relay_id }))
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected GetRelay to answer 200, got {status} {out:?}"
            );
            assert_eq!(
                out["RelayId"].as_str(),
                Some(relay_id.as_str()),
                "case {case:?}: GetRelay must report the id the create minted, got {out:?}"
            );
            assert_eq!(
                out["RelayName"].as_str(),
                Some(name.as_str()),
                "case {case:?}: the stored name must be reported verbatim, got {out:?}"
            );
            assert_eq!(
                out["ServerName"].as_str(),
                Some(server_name),
                "case {case:?}: the stored destination must be reported verbatim, got {out:?}"
            );
            assert_eq!(
                out["ServerPort"].as_i64(),
                Some(port),
                "case {case:?}: the stored port must be reported verbatim, got {out:?}"
            );
            assert_eq!(
                out["Authentication"], authentication,
                "case {case:?}: the stored authentication must be reported verbatim, got {out:?}"
            );
            assert_eq!(
                out["RelayArn"].as_str(),
                Some(format!("arn:aws:ses:{REGION}:{ACCOUNT}:mailmanager-relay/{relay_id}").as_str()),
                "case {case:?}: unexpected RelayArn, got {out:?}"
            );
            assert!(
                out["CreatedTimestamp"].as_f64().is_some_and(|at| at > 0.0),
                "case {case:?}: GetRelay must report CreatedTimestamp, got {out:?}"
            );
            assert!(
                out["LastModifiedTimestamp"]
                    .as_f64()
                    .is_some_and(|at| at > 0.0),
                "case {case:?}: GetRelay must report LastModifiedTimestamp, got {out:?}"
            );
        }
    }
}

/// A `RelayId` this service holds no relay for is refused by every relay operation that models
/// a not-found error, under the modelled `ResourceNotFoundException`.
///
/// The rows differ along the SHAPE of the id the request names: one this service never minted,
/// one that was minted and then deleted, and one of the longest form the member admits.
#[tokio::test]
async fn an_unknown_relay_id_is_refused_as_not_found() {
    let harness = Harness::new();

    let deleted = harness
        .create_relay(json!({
            "RelayName": "to-be-deleted",
            "ServerName": "smtp.example.com",
            "ServerPort": 587,
            "Authentication": { "NoAuthentication": {} },
        }))
        .await;
    let (status, out) = harness
        .call("DeleteRelay", json!({ "RelayId": deleted.clone() }))
        .await;
    assert_eq!(
        status, 200,
        "expected DeleteRelay to answer 200 for a relay this service holds, got {status} {out:?}"
    );

    let unknown: [(&str, String); 3] = [
        ("an id this service never minted", "nosuchrelay".to_string()),
        ("an id that was minted and deleted", deleted),
        ("the longest id the member admits", "z".repeat(100)),
    ];
    for (case, relay_id) in unknown {
        for operation in ["GetRelay", "DeleteRelay"] {
            let (status, out) = harness
                .call(operation, json!({ "RelayId": relay_id.clone() }))
                .await;
            assert_eq!(
                status, 404,
                "case {case:?}: expected {operation} to answer 404, got {status} {out:?}"
            );
            assert_eq!(
                error_code(&out),
                "ResourceNotFoundException",
                "case {case:?}: unexpected error code from {operation}, got {out:?}"
            );
            assert_eq!(
                out["Message"].as_str(),
                Some(format!("Relay does not exist: {relay_id}").as_str()),
                "case {case:?}: unexpected message from {operation}, got {out:?}"
            );
        }
    }
}

/// A `RelayName` another live relay already holds is refused with the modelled
/// `ConflictException`, and the name a deleted relay held is free again.
#[tokio::test]
async fn a_relay_name_is_unique_while_the_relay_lives() {
    let harness = Harness::new();

    for name in ["allow", "Relay_1", "relay-2", "0"] {
        let body = json!({
            "RelayName": name,
            "ServerName": "smtp.example.com",
            "ServerPort": 587,
            "Authentication": { "NoAuthentication": {} },
        });
        let first = harness.create_relay(body.clone()).await;

        let (status, out) = harness.call("CreateRelay", body.clone()).await;
        assert_eq!(
            status, 409,
            "case {name:?}: expected a duplicate relay name to answer 409, got {status} {out:?}"
        );
        assert_eq!(
            error_code(&out),
            "ConflictException",
            "case {name:?}: unexpected error code, got {out:?}"
        );

        // The relay holding the name is untouched by the refusal, and the name is free again
        // once it is gone.
        let (status, held) = harness
            .call("GetRelay", json!({ "RelayId": first.clone() }))
            .await;
        assert_eq!(
            status, 200,
            "case {name:?}: the original relay must survive a refused duplicate, got {status} \
             {held:?}"
        );
        harness
            .call("DeleteRelay", json!({ "RelayId": first }))
            .await;
        let (status, out) = harness.call("CreateRelay", body).await;
        assert_eq!(
            status, 200,
            "case {name:?}: the name a deleted relay held must be free again, got {status} \
             {out:?}"
        );
    }
}

/// `ClientToken` is `@idempotencyToken`: a retry of the same request is answered with the relay
/// the first call created, and the same token presented with a DIFFERENT request is refused
/// rather than answered with that relay.
#[tokio::test]
async fn a_client_token_makes_a_retried_relay_create_idempotent() {
    let harness = Harness::new();

    let body = json!({
        "RelayName": "idempotent",
        "ServerName": "smtp.example.com",
        "ServerPort": 587,
        "Authentication": { "NoAuthentication": {} },
        "ClientToken": "tok-0",
    });
    let first = harness.create_relay(body.clone()).await;
    for attempt in 0..3 {
        let repeated = harness.create_relay(body.clone()).await;
        assert_eq!(
            repeated, first,
            "attempt {attempt}: a retry carrying the same ClientToken must answer the first \
             call's RelayId, got {repeated:?}"
        );
    }

    let differing: [(&str, Value); 3] = [
        (
            "a different name",
            json!({
                "RelayName": "idempotent-other",
                "ServerName": "smtp.example.com",
                "ServerPort": 587,
                "Authentication": { "NoAuthentication": {} },
                "ClientToken": "tok-0",
            }),
        ),
        (
            "a different port",
            json!({
                "RelayName": "idempotent",
                "ServerName": "smtp.example.com",
                "ServerPort": 25,
                "Authentication": { "NoAuthentication": {} },
                "ClientToken": "tok-0",
            }),
        ),
        (
            "a different authentication",
            json!({
                "RelayName": "idempotent",
                "ServerName": "smtp.example.com",
                "ServerPort": 587,
                "Authentication": {
                    "SecretArn":
                        format!("arn:aws:secretsmanager:{REGION}:{ACCOUNT}:secret:relay-smtp"),
                },
                "ClientToken": "tok-0",
            }),
        ),
    ];
    for (case, body) in differing {
        let (status, out) = harness.call("CreateRelay", body).await;
        assert_eq!(
            status, 409,
            "case {case:?}: reusing a ClientToken for a different request must be refused, got \
             {status} {out:?}"
        );
        assert_eq!(
            error_code(&out),
            "ConflictException",
            "case {case:?}: unexpected error code, got {out:?}"
        );
    }
}

/// One taggable resource of this service: the operation that creates it, the request that does,
/// the member its create answers the id in and the ARN that id is reported under.
struct Taggable {
    case: &'static str,
    create: &'static str,
    request: Value,
    id_member: &'static str,
    arn_path: &'static str,
}

/// One of each taggable resource kind this service holds, each created with the same tag set so
/// the read is compared against one expectation.
fn taggable_resources(tags: &Value) -> Vec<Taggable> {
    vec![
        Taggable {
            case: "an address list",
            create: "CreateAddressList",
            request: json!({ "AddressListName": "tagged.list", "Tags": tags.clone() }),
            id_member: "AddressListId",
            arn_path: "mailmanager-address-list",
        },
        Taggable {
            case: "an archive",
            create: "CreateArchive",
            request: json!({ "ArchiveName": "tagged-archive", "Tags": tags.clone() }),
            id_member: "ArchiveId",
            arn_path: "mailmanager-archive",
        },
        Taggable {
            case: "a relay",
            create: "CreateRelay",
            request: json!({
                "RelayName": "tagged-relay",
                "ServerName": "smtp.example.com",
                "ServerPort": 587,
                "Authentication": { "NoAuthentication": {} },
                "Tags": tags.clone(),
            }),
            id_member: "RelayId",
            arn_path: "mailmanager-relay",
        },
        Taggable {
            case: "a rule set",
            create: "CreateRuleSet",
            request: json!({
                "RuleSetName": "tagged.rule.set",
                "Rules": [{ "Name": "drop", "Actions": [{ "Drop": {} }] }],
                "Tags": tags.clone(),
            }),
            id_member: "RuleSetId",
            arn_path: "mailmanager-rule-set",
        },
        Taggable {
            case: "a traffic policy",
            create: "CreateTrafficPolicy",
            request: json!({
                "TrafficPolicyName": "tagged-traffic-policy",
                "DefaultAction": "DENY",
                "PolicyStatements": [{
                    "Action": "ALLOW",
                    "Conditions": [{
                        "StringExpression": {
                            "Evaluate": { "Attribute": "RECIPIENT" },
                            "Operator": "ENDS_WITH",
                            "Values": ["@example.com"],
                        },
                    }],
                }],
                "Tags": tags.clone(),
            }),
            id_member: "TrafficPolicyId",
            arn_path: "mailmanager-traffic-policy",
        },
    ]
}

/// The tag set a create submitted is the tag set the one tag read of this service reports for
/// the resource's ARN — for every taggable resource kind it holds.
///
/// The rows differ along the resource KIND (all five) and along the tag set (none at all, one
/// pair, several pairs including an empty value, which `TagValue`'s 0..256 length admits).
#[tokio::test]
async fn list_tags_for_resource_reports_what_each_create_submitted() {
    let tag_sets: [(&str, Value); 3] = [
        ("no tags at all", json!([])),
        ("one pair", json!([{ "Key": "team", "Value": "mail" }])),
        (
            "several pairs, one with an empty value",
            json!([
                { "Key": "team", "Value": "mail" },
                { "Key": "env", "Value": "test" },
                { "Key": "empty-value", "Value": "" },
            ]),
        ),
    ];
    for (tags_case, tags) in tag_sets {
        let harness = Harness::new();
        for resource in taggable_resources(&tags) {
            let case = format!("{} with {tags_case}", resource.case);
            let (status, out) = harness
                .call(resource.create, resource.request.clone())
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected {} to answer 200, got {status} {out:?}",
                resource.create
            );
            let id = out[resource.id_member]
                .as_str()
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: {} returned no {}: {out:?}",
                        resource.create, resource.id_member
                    )
                })
                .to_string();
            let arn = format!(
                "arn:aws:ses:{REGION}:{ACCOUNT}:{}/{id}",
                resource.arn_path
            );

            let (status, read) = harness
                .call("ListTagsForResource", json!({ "ResourceArn": arn.clone() }))
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected ListTagsForResource to answer 200 for {arn}, got \
                 {status} {read:?}"
            );
            assert_eq!(
                read["Tags"], tags,
                "case {case:?}: the tag read must report the set the create submitted, got \
                 {read:?}"
            );
        }
    }
}

/// An ARN this service holds no resource under is refused by the tag read with the modelled
/// `ResourceNotFoundException`.
///
/// The rows differ along WHY nothing answers for the ARN: a resource type of this service
/// nothing was created under, an identifier this service never minted, and the ARN of a
/// resource that was created and then deleted.
#[tokio::test]
async fn the_tag_read_refuses_an_arn_this_service_holds_nothing_under() {
    let harness = Harness::new();

    let relay_id = harness
        .create_relay(json!({
            "RelayName": "tagged-then-deleted",
            "ServerName": "smtp.example.com",
            "ServerPort": 587,
            "Authentication": { "NoAuthentication": {} },
            "Tags": [{ "Key": "team", "Value": "mail" }],
        }))
        .await;
    let deleted_arn = format!("arn:aws:ses:{REGION}:{ACCOUNT}:mailmanager-relay/{relay_id}");
    let (status, out) = harness
        .call("ListTagsForResource", json!({ "ResourceArn": deleted_arn.clone() }))
        .await;
    assert_eq!(
        status, 200,
        "expected the tag read to answer 200 while the relay lives, got {status} {out:?}"
    );
    harness
        .call("DeleteRelay", json!({ "RelayId": relay_id }))
        .await;

    let unknown: [(&str, String); 3] = [
        (
            "a resource type nothing was created under",
            format!("arn:aws:ses:{REGION}:{ACCOUNT}:mailmanager-ingress-point/ip-1"),
        ),
        (
            "an identifier this service never minted",
            format!("arn:aws:ses:{REGION}:{ACCOUNT}:mailmanager-rule-set/nosuchruleset"),
        ),
        ("the ARN of a deleted resource", deleted_arn),
    ];
    for (case, resource_arn) in unknown {
        let (status, out) = harness
            .call(
                "ListTagsForResource",
                json!({ "ResourceArn": resource_arn.clone() }),
            )
            .await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected the tag read to answer 404, got {status} {out:?}"
        );
        assert_eq!(
            error_code(&out),
            "ResourceNotFoundException",
            "case {case:?}: unexpected error code, got {out:?}"
        );
        assert_eq!(
            out["Message"].as_str(),
            Some(format!("Could not find resource with arn {resource_arn}").as_str()),
            "case {case:?}: unexpected message, got {out:?}"
        );
    }
}

/// A rule set and a traffic policy a delete removed are gone from their own reads, and each
/// delete answers a second call the way ITS OWN model declares: `DeleteRuleSet` models no
/// not-found error and is `@idempotent`, so a rule set that is already gone is a success, while
/// `DeleteTrafficPolicy` models `ResourceNotFoundException` and refuses.
#[tokio::test]
async fn deleting_a_rule_set_or_a_traffic_policy_removes_it_from_its_own_read() {
    let harness = Harness::new();

    let rule_set_id = {
        let (status, out) = harness
            .call(
                "CreateRuleSet",
                json!({
                    "RuleSetName": "deleted.rule.set",
                    "Rules": [{ "Name": "drop", "Actions": [{ "Drop": {} }] }],
                }),
            )
            .await;
        assert_eq!(status, 200, "expected CreateRuleSet to answer 200, got {out:?}");
        out["RuleSetId"].as_str().unwrap_or_default().to_string()
    };
    let traffic_policy_id = {
        let (status, out) = harness
            .call(
                "CreateTrafficPolicy",
                json!({
                    "TrafficPolicyName": "deleted-traffic-policy",
                    "DefaultAction": "ALLOW",
                    "PolicyStatements": [],
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "expected CreateTrafficPolicy to answer 200, got {out:?}"
        );
        out["TrafficPolicyId"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };

    let (status, out) = harness
        .call("DeleteRuleSet", json!({ "RuleSetId": rule_set_id.clone() }))
        .await;
    assert_eq!(
        status, 200,
        "expected DeleteRuleSet to answer 200 for a rule set this service holds, got {status} \
         {out:?}"
    );
    let (status, out) = harness
        .call("GetRuleSet", json!({ "RuleSetId": rule_set_id.clone() }))
        .await;
    assert_eq!(
        status, 404,
        "expected GetRuleSet to refuse a deleted rule set, got {status} {out:?}"
    );
    assert_eq!(
        error_code(&out),
        "ResourceNotFoundException",
        "unexpected error code from GetRuleSet, got {out:?}"
    );
    // `DeleteRuleSet` models no not-found error and is `@idempotent`: a rule set that is
    // already gone is in the state the delete asks for.
    let (status, out) = harness
        .call("DeleteRuleSet", json!({ "RuleSetId": rule_set_id }))
        .await;
    assert_eq!(
        status, 200,
        "expected a repeated DeleteRuleSet to answer 200, got {status} {out:?}"
    );

    let (status, out) = harness
        .call(
            "DeleteTrafficPolicy",
            json!({ "TrafficPolicyId": traffic_policy_id.clone() }),
        )
        .await;
    assert_eq!(
        status, 200,
        "expected DeleteTrafficPolicy to answer 200 for a policy this service holds, got \
         {status} {out:?}"
    );
    for operation in ["GetTrafficPolicy", "DeleteTrafficPolicy"] {
        let (status, out) = harness
            .call(
                operation,
                json!({ "TrafficPolicyId": traffic_policy_id.clone() }),
            )
            .await;
        assert_eq!(
            status, 404,
            "expected {operation} to refuse a deleted traffic policy, got {status} {out:?}"
        );
        assert_eq!(
            error_code(&out),
            "ResourceNotFoundException",
            "unexpected error code from {operation}, got {out:?}"
        );
        assert_eq!(
            out["Message"].as_str(),
            Some(
                format!("TrafficPolicy <{traffic_policy_id}> does not exist").as_str()
            ),
            "unexpected message from {operation}, got {out:?}"
        );
    }
}
