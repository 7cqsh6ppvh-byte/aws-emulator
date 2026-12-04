// SPDX-License-Identifier: CC0-1.0

//! The LANGUAGE a stored lifecycle policy's configuration is written in, end to
//! end over HTTP.
//!
//! The rule under test: `PolicyDetails$PolicyLanguage` names a language, and the
//! sentence it gives each value names the kinds of policy whose configuration is
//! written in that language — `SIMPLIFIED` "To create a default or
//! MultiAvailabilityZone policy", TWO kinds, against `STANDARD` "To create a
//! custom policy" (`smithy_query(query="doc", shape="PolicyDetails",
//! member="PolicyLanguage")`). A MultiAvailabilityZone policy is the policy
//! `PolicyClass` `MULTI_AVAILABILITY_ZONE_POLICY` creates and is NOT a default
//! policy (`LifecyclePolicy$DefaultPolicy` reports "`false` - the policy is a
//! custom policy or a MultiAvailabilityZone policy"), so:
//!
//! * every read of a policy reports `SIMPLIFIED` exactly when the policy is a
//!   default policy or carries that class, and `STANDARD` otherwise;
//! * a create stating `SIMPLIFIED` asks for a default policy only when it states
//!   no such class — stated beside one, it asks for a MultiAvailabilityZone
//!   policy, which is configured from the same members a custom policy is;
//! * the language a read reports is the policy's own, so an update restating it
//!   is accepted and one stating the other value is refused as a change of a
//!   member this operation cannot update.
//!
//! The rows span what the rule generalises over: each kind of policy the member's
//! two sentences name (a default policy, a custom policy and a
//! MultiAvailabilityZone policy), both ways a create can state the resource type
//! of a default policy (the request body and the configuration structure), both
//! catalog members as the language a create states and the case stating none at
//! all, and, for the class, two creation-rule forms.
//!
//! Every case drives the router, so each one exercises routing, deserialization,
//! the handler, the persisted record and serialization — the same path a client
//! takes, and the only one on which the two read projections of one policy can be
//! seen to agree.
//!
//! WHICH members a request may state for a policy of the class, and in which of
//! the two places it may state them, is not this file's rule: the rows state the
//! class's configuration the way this crate accepts one today (as `policy_class.rs`
//! already pins), and the admission of each `[... only]` member for that class is
//! the subject of its own open issue.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_dlm_dlm_20180112::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// Every `PolicyLanguageValues` member (`smithy_query(query="shape",
/// shape="PolicyLanguageValues")`).
const POLICY_LANGUAGE_VALUES: &[&str] = &["SIMPLIFIED", "STANDARD"];

/// The language the configuration of a DEFAULT or a MultiAvailabilityZone policy
/// is written in: `SIMPLIFIED` "To create a default or MultiAvailabilityZone
/// policy".
const SIMPLIFIED: &str = "SIMPLIFIED";

/// The language a CUSTOM policy's configuration is written in: `STANDARD` "To
/// create a custom policy".
const STANDARD: &str = "STANDARD";

/// The one class `PolicyClassValues` declares (`smithy_query(query="shape",
/// shape="PolicyClassValues")`), which "Creates a MultiAvailabilityZone policy".
const MULTI_AVAILABILITY_ZONE_POLICY: &str = "MULTI_AVAILABILITY_ZONE_POLICY";

/// The modelled client error this service answers for a refused parameter, and
/// its `@httpError` status.
const INVALID_REQUEST_EXCEPTION: &str = "InvalidRequestException";
const INVALID_REQUEST_STATUS: u16 = 400;

/// How this service refuses an update of a member it cannot change.
const CANNOT_BE_UPDATED: &str = "The following parameter(s) cannot be updated: PolicyLanguage";

/// An `ExecutionRoleArn` satisfying `^arn:aws(-[a-z]{1,4}){0,2}:iam::\d+:role/`
/// in the emulator's own account, so `iam:PassRole` is granted.
fn role_arn() -> String {
    format!(
        "arn:aws:iam::{}:role/AWSDataLifecycleManagerDefaultRole",
        engine::emulator_account_id()
    )
}

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    fn policy(&self) -> &Value {
        &self.body["Policy"]
    }

    fn policy_id(&self) -> String {
        self.body["PolicyId"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    /// The wire error code (`__type`), or the empty string on a success.
    fn error_code(&self) -> &str {
        self.body["__type"].as_str().unwrap_or_default()
    }

    fn message(&self) -> &str {
        self.body["Message"].as_str().unwrap_or_default()
    }
}

/// A SigV4 credential scope naming this service in `region` — what makes a call a
/// call to that region's endpoint.
fn signed_for(region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/dlm/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

async fn call(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("dlm.{region}.amazonaws.com"))
        .header("authorization", signed_for(region));
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

async fn create(router: &MultiServiceRouter, case: &str, region: &str, request: Value) -> String {
    let answer = call(router, region, "POST", "/policies", Some(request)).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected HTTP 200 from CreateLifecyclePolicy, got {} with {:?}",
        answer.status, answer.body
    );
    answer.policy_id()
}

async fn get(router: &MultiServiceRouter, case: &str, region: &str, id: &str) -> Answer {
    let answer = call(router, region, "GET", &format!("/policies/{id}"), None).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected HTTP 200 from GetLifecyclePolicy, got {} with {:?}",
        answer.status, answer.body
    );
    answer
}

async fn update(router: &MultiServiceRouter, region: &str, id: &str, request: Value) -> Answer {
    call(
        router,
        region,
        "PATCH",
        &format!("/policies/{id}"),
        Some(request),
    )
    .await
}

/// The `LifecyclePolicySummary` `GetLifecyclePolicies` reports for `id` in
/// `region`.
async fn summary(router: &MultiServiceRouter, case: &str, region: &str, id: &str) -> Value {
    let answer = call(router, region, "GET", "/policies", None).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected HTTP 200 from GetLifecyclePolicies, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body["Policies"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .find(|policy| policy["PolicyId"] == json!(id))
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: GetLifecyclePolicies must report {id}"))
}

fn at(value: &Value, pointer: &str) -> Value {
    value.pointer(pointer).cloned().unwrap_or(Value::Null)
}

/// The catalog member that is not `language`.
fn other_language(language: &str) -> &'static str {
    POLICY_LANGUAGE_VALUES
        .iter()
        .copied()
        .find(|candidate| *candidate != language)
        .expect("PolicyLanguageValues has more than one member")
}

/// One create, and the kind of policy it makes.
struct Case {
    /// What is particular about this row.
    case: &'static str,
    /// The region it is signed for: the class is bounded per region ("You can
    /// create one MultiAvailabilityZone policy per Region"), so every row that
    /// states one has a region to itself.
    region: &'static str,
    /// The create request body.
    create: Value,
    /// The language every read of the policy must report.
    language: &'static str,
    /// What `DefaultPolicy` must report for it.
    default_policy: bool,
    /// What `PolicyClass` must report for it — `Value::Null` for a policy created
    /// without one ("Returned only for policies that have a class").
    policy_class: Value,
}

/// A custom snapshot policy's configuration, whose schedule creates on a fixed
/// interval inside `CreateRule$Interval`'s supported set.
fn snapshot_details(resource_type: &str) -> Value {
    json!({
        "PolicyType": "EBS_SNAPSHOT_MANAGEMENT",
        "ResourceTypes": [resource_type],
        "TargetTags": [{"Key": "tier", "Value": "prod"}],
        "Schedules": [{
            "Name": "daily",
            "CreateRule": {"Interval": 24, "IntervalUnit": "HOURS"},
            "RetainRule": {"Count": 1},
        }],
    })
}

/// The same configuration with a cron-driven creation rule instead.
fn cron_snapshot_details(resource_type: &str) -> Value {
    let mut details = snapshot_details(resource_type);
    details["Schedules"][0]["CreateRule"] = json!({"CronExpression": "cron(0 12 * * ? *)"});
    details
}

/// A custom EBS-backed AMI policy's configuration.
fn image_details() -> Value {
    let mut details = snapshot_details("INSTANCE");
    details["PolicyType"] = json!("IMAGE_MANAGEMENT");
    details
}

/// `details` with `PolicyLanguage` stated as `language`, or stating none when it
/// is `None`.
fn with_language(details: &Value, language: Option<&str>) -> Value {
    let mut details = details.clone();
    if let Some(language) = language {
        details["PolicyLanguage"] = json!(language);
    }
    details
}

/// A create request carrying `extra` on top of the members every create states.
fn request(description: &str, extra: Value) -> Value {
    let mut body = json!({
        "ExecutionRoleArn": role_arn(),
        "Description": description,
        "State": "ENABLED",
    });
    for (member, value) in extra.as_object().expect("the extra members are an object") {
        body[member] = value.clone();
    }
    body
}

/// The table: one row per kind of policy the two sentences name, each stating the
/// language in one of the three ways a create can.
fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "a classless custom snapshot policy stating no language",
            region: "eu-west-1",
            create: request("custom snapshot", json!({"PolicyDetails": snapshot_details("VOLUME")})),
            language: STANDARD,
            default_policy: false,
            policy_class: Value::Null,
        },
        Case {
            case: "a classless custom snapshot policy stating the custom language",
            region: "eu-central-1",
            create: request(
                "custom snapshot stated",
                json!({"PolicyDetails": with_language(&snapshot_details("INSTANCE"), Some(STANDARD))}),
            ),
            language: STANDARD,
            default_policy: false,
            policy_class: Value::Null,
        },
        Case {
            case: "a classless custom AMI policy",
            region: "ap-southeast-1",
            create: request("custom ami", json!({"PolicyDetails": image_details()})),
            language: STANDARD,
            default_policy: false,
            policy_class: Value::Null,
        },
        Case {
            case: "a default VOLUME policy stated in the request body",
            region: "sa-east-1",
            create: request("default volume", json!({"DefaultPolicy": "VOLUME"})),
            language: SIMPLIFIED,
            default_policy: true,
            policy_class: Value::Null,
        },
        Case {
            case: "a default INSTANCE policy stated as a simplified structure",
            region: "ap-south-1",
            create: request(
                "default instance",
                json!({"PolicyDetails": {"PolicyLanguage": SIMPLIFIED, "ResourceType": "INSTANCE"}}),
            ),
            language: SIMPLIFIED,
            default_policy: true,
            policy_class: Value::Null,
        },
        Case {
            case: "a MultiAvailabilityZone policy stating no language",
            region: "us-east-1",
            create: request(
                "maz no language",
                json!({
                    "PolicyClass": MULTI_AVAILABILITY_ZONE_POLICY,
                    "PolicyDetails": snapshot_details("VOLUME"),
                }),
            ),
            language: SIMPLIFIED,
            default_policy: false,
            policy_class: json!(MULTI_AVAILABILITY_ZONE_POLICY),
        },
        Case {
            case: "a MultiAvailabilityZone policy stating the simplified language",
            region: "us-west-2",
            create: request(
                "maz simplified",
                json!({
                    "PolicyClass": MULTI_AVAILABILITY_ZONE_POLICY,
                    "PolicyDetails": with_language(&snapshot_details("VOLUME"), Some(SIMPLIFIED)),
                }),
            ),
            language: SIMPLIFIED,
            default_policy: false,
            policy_class: json!(MULTI_AVAILABILITY_ZONE_POLICY),
        },
        Case {
            case: "a cron-driven MultiAvailabilityZone policy stating the simplified language",
            region: "ca-central-1",
            create: request(
                "maz simplified cron",
                json!({
                    "PolicyClass": MULTI_AVAILABILITY_ZONE_POLICY,
                    "PolicyDetails": with_language(&cron_snapshot_details("VOLUME"), Some(SIMPLIFIED)),
                }),
            ),
            language: SIMPLIFIED,
            default_policy: false,
            policy_class: json!(MULTI_AVAILABILITY_ZONE_POLICY),
        },
    ]
}

/// Every policy reports the language of the kind of policy it is, and the kind
/// itself: a MultiAvailabilityZone policy is written in the simplified language
/// without being a default policy.
#[tokio::test]
async fn a_policys_reported_language_follows_the_kinds_the_member_names() {
    let router = emulator();
    let mut simplified_kinds: Vec<&str> = Vec::new();
    let mut reported: Vec<&str> = Vec::new();

    for row in cases() {
        let Case {
            case,
            region,
            create: body,
            language,
            default_policy,
            policy_class,
        } = row;
        let id = create(&router, case, region, body).await;
        let read = get(&router, case, region, &id).await;

        assert_eq!(
            at(read.policy(), "/PolicyDetails/PolicyLanguage"),
            json!(language),
            "case {case:?}: expected PolicyDetails.PolicyLanguage {language:?}, got {:?}",
            at(read.policy(), "/PolicyDetails/PolicyLanguage")
        );
        assert_eq!(
            at(read.policy(), "/DefaultPolicy"),
            json!(default_policy),
            "case {case:?}: expected DefaultPolicy {default_policy}, got {:?}",
            at(read.policy(), "/DefaultPolicy")
        );
        assert_eq!(
            at(read.policy(), "/PolicyClass"),
            policy_class,
            "case {case:?}: expected PolicyClass {policy_class:?}, got {:?}",
            at(read.policy(), "/PolicyClass")
        );

        // The two read projections of one policy agree about which kind it is.
        let listed = summary(&router, case, region, &id).await;
        assert_eq!(
            at(&listed, "/DefaultPolicy"),
            json!(default_policy),
            "case {case:?}: the summary must report DefaultPolicy {default_policy}, got {:?}",
            at(&listed, "/DefaultPolicy")
        );
        assert_eq!(
            at(&listed, "/PolicyClass"),
            policy_class,
            "case {case:?}: the summary must report PolicyClass {policy_class:?}, got {:?}",
            at(&listed, "/PolicyClass")
        );

        reported.push(language);
        if language == SIMPLIFIED {
            simplified_kinds.push(if default_policy {
                "a default policy"
            } else {
                "a MultiAvailabilityZone policy"
            });
        }
    }

    // Both catalog members are the reported language of some row, and the
    // simplified one is reported for BOTH kinds its sentence names.
    for language in POLICY_LANGUAGE_VALUES {
        assert!(
            reported.contains(language),
            "the table must report PolicyLanguage {language:?} for some policy, reported \
             {reported:?}"
        );
    }
    for kind in ["a default policy", "a MultiAvailabilityZone policy"] {
        assert!(
            simplified_kinds.contains(&kind),
            "the table must report the simplified language for {kind}, covered \
             {simplified_kinds:?}"
        );
    }
}

/// The configuration a read reports is accepted back: an update restating it,
/// language and all, is applied and the policy still reads as the kind it is.
#[tokio::test]
async fn the_reported_configuration_is_accepted_back_by_an_update() {
    let router = emulator();

    for row in cases() {
        let Case {
            case,
            region,
            create: body,
            language,
            default_policy,
            ..
        } = row;
        let id = create(&router, case, region, body).await;
        let reported = at(
            get(&router, case, region, &id).await.policy(),
            "/PolicyDetails",
        );
        assert_eq!(
            at(&reported, "/PolicyLanguage"),
            json!(language),
            "case {case:?}: the reported configuration must state PolicyLanguage {language:?}, \
             got {:?}",
            at(&reported, "/PolicyLanguage")
        );

        let answer = update(&router, region, &id, json!({"PolicyDetails": reported.clone()})).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: the configuration the read reported must be accepted back, got {} \
             with {:?}",
            answer.status, answer.body
        );

        let read = get(&router, case, region, &id).await;
        assert_eq!(
            at(read.policy(), "/PolicyDetails/PolicyLanguage"),
            json!(language),
            "case {case:?}: expected PolicyLanguage {language:?} after the update, got {:?}",
            at(read.policy(), "/PolicyDetails/PolicyLanguage")
        );
        assert_eq!(
            at(read.policy(), "/DefaultPolicy"),
            json!(default_policy),
            "case {case:?}: expected DefaultPolicy {default_policy} after the update, got {:?}",
            at(read.policy(), "/DefaultPolicy")
        );
    }
}

/// And the other catalog member is refused for every kind of policy: the language
/// follows the kind, which an update cannot change.
#[tokio::test]
async fn an_update_cannot_state_the_other_language() {
    let router = emulator();

    for row in cases() {
        let Case {
            case,
            region,
            create: body,
            language,
            ..
        } = row;
        let id = create(&router, case, region, body).await;
        let before = get(&router, case, region, &id).await;
        let stated = other_language(language);

        let answer = update(
            &router,
            region,
            &id,
            json!({
                "PolicyDetails": with_language(
                    &at(before.policy(), "/PolicyDetails"),
                    Some(stated),
                )
            }),
        )
        .await;
        assert_eq!(
            answer.status, INVALID_REQUEST_STATUS,
            "case {case:?}: stating PolicyLanguage {stated:?} on a policy written in {language:?} \
             must answer HTTP {INVALID_REQUEST_STATUS}, got {} with {:?}",
            answer.status, answer.body
        );
        assert!(
            answer.error_code().ends_with(INVALID_REQUEST_EXCEPTION),
            "case {case:?}: expected {INVALID_REQUEST_EXCEPTION}, got {:?}",
            answer.error_code()
        );
        assert_eq!(
            answer.message(),
            CANNOT_BE_UPDATED,
            "case {case:?}: expected {CANNOT_BE_UPDATED:?}, got {:?}",
            answer.message()
        );
        assert_eq!(
            get(&router, case, region, &id).await.policy(),
            before.policy(),
            "case {case:?}: a refused update must leave the stored policy exactly as it was"
        );
    }
}
