// SPDX-License-Identifier: CC0-1.0

//! The KIND of policy an `UpdateLifecyclePolicy` replacement configuration is
//! judged as and stored as, end to end over HTTP.
//!
//! The rule under test: one update reads the kind of policy a replacement
//! configuration configures ONCE — the kind the addressed policy already is,
//! which the update cannot change ("You cannot update the policy type or the
//! resource type"), and for a DEFAULT policy the kind of default policy named by
//! the resource type the replacement restates or, where it omits that member,
//! the one the policy already holds — and BOTH decisions that kind governs
//! follow it: which configuration members the replacement must state for the
//! request to be accepted, and which members the service materializes onto what
//! is stored. So a replacement accepted as one kind's complete configuration is
//! stored as that same kind's configuration, and the one configuration is judged
//! by the kind of policy it replaces rather than by anything it states itself.
//!
//! Every case drives the router, so each one exercises routing,
//! deserialization, the handler, the persisted record and serialization — the
//! only path on which "accepted as one kind, stored as another" can be seen.
//!
//! The rows span what the rule generalises over: both `DefaultPolicyTypeValues`
//! members, both kinds of custom snapshot/AMI policy, a replacement that
//! restates the resource type and one that omits it, a replacement that is
//! complete for the kind it replaces and ones omitting each member that kind is
//! built from.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_dlm_dlm_20180112::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region these requests are signed for.
const REGION: &str = "eu-central-1";

/// An `ExecutionRoleArn` satisfying `^arn:aws(-[a-z]{1,3}){0,2}:iam::\d+:role/`
/// in the emulator's own account, so `iam:PassRole` is granted.
fn role_arn() -> String {
    format!(
        "arn:aws:iam::{}:role/AWSDataLifecycleManagerDefaultRole",
        engine::emulator_account_id()
    )
}

/// The two `PolicyLanguage` values, each the one its kind of policy names.
///
/// Source: `smithy_query(query="doc", shape="PolicyDetails",
/// member="PolicyLanguage")` — "`SIMPLIFIED` To create a default policy",
/// "`STANDARD` To create a custom policy".
const SIMPLIFIED: &str = "SIMPLIFIED";
const STANDARD: &str = "STANDARD";

/// The `PolicyTypeValues` members a snapshot and an AMI policy carry.
///
/// Source: `smithy_query(query="shape", shape="PolicyTypeValues")`.
const SNAPSHOT_TYPE: &str = "EBS_SNAPSHOT_MANAGEMENT";
const IMAGE_TYPE: &str = "IMAGE_MANAGEMENT";

/// The in-Region resource location a custom snapshot or AMI policy is stored
/// with: `PolicyDetails$ResourceLocations` ("If the source resources are located
/// in a Region, specify `CLOUD`").
const CLOUD: &str = "CLOUD";

/// The modelled client error a refused parameter is answered with, its
/// `@httpError` status and its `Code`.
const INVALID_REQUEST_EXCEPTION: &str = "InvalidRequestException";
const INVALID_REQUEST_STATUS: u16 = 400;
const INVALID_PARAMETER_CODE: &str = "InvalidParameter";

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
}

/// A SigV4 credential scope naming this service — what routes the request to dlm.
fn signed_for(region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/dlm/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("dlm.{REGION}.amazonaws.com"))
        .header("authorization", signed_for(REGION));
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

async fn create(router: &MultiServiceRouter, request: Value) -> Answer {
    call(router, "POST", "/policies", Some(request)).await
}

async fn get(router: &MultiServiceRouter, id: &str) -> Answer {
    call(router, "GET", &format!("/policies/{id}"), None).await
}

async fn update(router: &MultiServiceRouter, id: &str, request: Value) -> Answer {
    call(router, "PATCH", &format!("/policies/{id}"), Some(request)).await
}

fn at(value: &Value, pointer: &str) -> Value {
    value.pointer(pointer).cloned().unwrap_or(Value::Null)
}

/// A create of a DEFAULT policy of `resource_type`, stated in the request body.
fn default_policy_create(resource_type: &str) -> Value {
    json!({
        "ExecutionRoleArn": role_arn(),
        "Description": "a default policy",
        "State": "ENABLED",
        "DefaultPolicy": resource_type,
    })
}

/// A create of a CUSTOM policy of `policy_type` targeting `resource_type`.
fn custom_policy_create(policy_type: &str, resource_type: &str) -> Value {
    json!({
        "ExecutionRoleArn": role_arn(),
        "Description": "a custom policy",
        "State": "ENABLED",
        "PolicyDetails": custom_configuration(policy_type, resource_type),
    })
}

/// A COMPLETE custom snapshot or AMI configuration: the three members such a
/// policy is built from (`ResourceTypes`, `TargetTags`, `Schedules`), with every
/// member the service materializes left out.
fn custom_configuration(policy_type: &str, resource_type: &str) -> Value {
    json!({
        "PolicyType": policy_type,
        "ResourceTypes": [resource_type],
        "TargetTags": [{"Key": "backup", "Value": "daily"}],
        "Schedules": [{
            "Name": "daily",
            "CreateRule": {"Interval": 24, "IntervalUnit": "HOURS"},
            "RetainRule": {"Count": 7},
        }],
    })
}

/// The custom configuration above with `member` taken out of it, so the
/// replacement is incomplete for a custom policy by exactly that member.
fn custom_configuration_without(policy_type: &str, resource_type: &str, member: &str) -> Value {
    let mut details = custom_configuration(policy_type, resource_type);
    details
        .as_object_mut()
        .expect("the configuration is an object")
        .remove(member);
    details
}

/// The configuration a policy reports once a replacement has been stored as one
/// kind of policy's: the language and type that kind names, the resource type a
/// DEFAULT policy reports, and the resource locations a CUSTOM snapshot or AMI
/// policy's materialization stamps (`None` where the kind stamps none, which is
/// what tells the two materializations apart).
struct StoredKind {
    language: &'static str,
    policy_type: &'static str,
    resource_type: Option<&'static str>,
    resource_locations: Option<&'static str>,
}

/// What the update must answer, and what the policy must then report.
enum Expected {
    /// Accepted, and stored as this kind of policy's configuration.
    Stored(StoredKind),
    /// Refused, naming every member the kind read is built from that the
    /// replacement left out.
    Omitted(&'static [&'static str]),
}

/// One row: a policy to create, the configuration an update replaces it with,
/// and what must happen.
struct Row {
    case: &'static str,
    create: Value,
    replacement: Value,
    /// Members the accepted replacement itself stated, which the read must
    /// report beside the materialized ones — empty for a refused row.
    also_reports: Vec<(&'static str, Value)>,
    expected: Expected,
}

/// The table: one row per kind of policy a replacement can be judged against,
/// and per way a replacement can be complete or incomplete for it.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a default VOLUME policy whose replacement omits the resource type",
            create: default_policy_create("VOLUME"),
            replacement: json!({"CreateInterval": 3, "RetainInterval": 8}),
            also_reports: vec![
                ("/PolicyDetails/CreateInterval", json!(3)),
                ("/PolicyDetails/RetainInterval", json!(8)),
            ],
            expected: Expected::Stored(StoredKind {
                language: SIMPLIFIED,
                policy_type: SNAPSHOT_TYPE,
                resource_type: Some("VOLUME"),
                resource_locations: None,
            }),
        },
        Row {
            case: "a default VOLUME policy whose replacement restates the resource type",
            create: default_policy_create("VOLUME"),
            replacement: json!({"ResourceType": "VOLUME", "CreateInterval": 4}),
            also_reports: vec![("/PolicyDetails/CreateInterval", json!(4))],
            expected: Expected::Stored(StoredKind {
                language: SIMPLIFIED,
                policy_type: SNAPSHOT_TYPE,
                resource_type: Some("VOLUME"),
                resource_locations: None,
            }),
        },
        Row {
            // The drift this rule rules out: a replacement that omits the
            // resource type is accepted as an INSTANCE default policy's, so it
            // is stored as one — the AMI type, not the snapshot default.
            case: "a default INSTANCE policy whose replacement omits the resource type",
            create: default_policy_create("INSTANCE"),
            replacement: json!({"CreateInterval": 3, "RetainInterval": 8}),
            also_reports: vec![
                ("/PolicyDetails/CreateInterval", json!(3)),
                ("/PolicyDetails/RetainInterval", json!(8)),
            ],
            expected: Expected::Stored(StoredKind {
                language: SIMPLIFIED,
                policy_type: IMAGE_TYPE,
                resource_type: Some("INSTANCE"),
                resource_locations: None,
            }),
        },
        Row {
            case: "a default INSTANCE policy whose replacement restates the resource type",
            create: default_policy_create("INSTANCE"),
            replacement: json!({"ResourceType": "INSTANCE", "RetainInterval": 9}),
            also_reports: vec![("/PolicyDetails/RetainInterval", json!(9))],
            expected: Expected::Stored(StoredKind {
                language: SIMPLIFIED,
                policy_type: IMAGE_TYPE,
                resource_type: Some("INSTANCE"),
                resource_locations: None,
            }),
        },
        Row {
            case: "a custom snapshot policy whose replacement is complete",
            create: custom_policy_create(SNAPSHOT_TYPE, "VOLUME"),
            replacement: custom_configuration(SNAPSHOT_TYPE, "VOLUME"),
            also_reports: vec![("/PolicyDetails/Schedules/0/Name", json!("daily"))],
            expected: Expected::Stored(StoredKind {
                language: STANDARD,
                policy_type: SNAPSHOT_TYPE,
                resource_type: None,
                resource_locations: Some(CLOUD),
            }),
        },
        Row {
            case: "a custom AMI policy whose replacement is complete",
            create: custom_policy_create(IMAGE_TYPE, "INSTANCE"),
            replacement: custom_configuration(IMAGE_TYPE, "INSTANCE"),
            also_reports: vec![("/PolicyDetails/Schedules/0/Name", json!("daily"))],
            expected: Expected::Stored(StoredKind {
                language: STANDARD,
                policy_type: IMAGE_TYPE,
                resource_type: None,
                resource_locations: Some(CLOUD),
            }),
        },
        Row {
            case: "a custom snapshot policy whose replacement omits its schedules",
            create: custom_policy_create(SNAPSHOT_TYPE, "VOLUME"),
            replacement: custom_configuration_without(SNAPSHOT_TYPE, "VOLUME", "Schedules"),
            also_reports: Vec::new(),
            expected: Expected::Omitted(&["Schedules"]),
        },
        Row {
            case: "a custom AMI policy whose replacement omits its target tags",
            create: custom_policy_create(IMAGE_TYPE, "INSTANCE"),
            replacement: custom_configuration_without(IMAGE_TYPE, "INSTANCE", "TargetTags"),
            also_reports: Vec::new(),
            expected: Expected::Omitted(&["TargetTags"]),
        },
        Row {
            case: "a custom snapshot policy whose replacement omits its target resource types",
            create: custom_policy_create(SNAPSHOT_TYPE, "VOLUME"),
            replacement: custom_configuration_without(SNAPSHOT_TYPE, "VOLUME", "ResourceTypes"),
            also_reports: Vec::new(),
            expected: Expected::Omitted(&["ResourceTypes"]),
        },
    ]
}

/// A refusal naming every omitted parameter: the modelled error, its status, its
/// `Code`, the `RequiredParameters` list and a message naming each one.
fn assert_omitted(case: &str, members: &[&str], answer: &Answer) {
    assert_eq!(
        answer.status, INVALID_REQUEST_STATUS,
        "case {case:?}: expected HTTP {INVALID_REQUEST_STATUS}, got {} with {:?}",
        answer.status, answer.body
    );
    assert!(
        answer.error_code().ends_with(INVALID_REQUEST_EXCEPTION),
        "case {case:?}: expected the modelled {INVALID_REQUEST_EXCEPTION}, got {:?}",
        answer.error_code()
    );
    assert_eq!(
        at(&answer.body, "/Code"),
        json!(INVALID_PARAMETER_CODE),
        "case {case:?}: expected Code {INVALID_PARAMETER_CODE:?}, got {:?}",
        answer.body
    );
    let required = at(&answer.body, "/RequiredParameters");
    let message = at(&answer.body, "/Message");
    for member in members {
        assert!(
            required
                .as_array()
                .is_some_and(|names| names.contains(&json!(member))),
            "case {case:?}: RequiredParameters must name {member:?}, got {required:?}"
        );
        assert!(
            message.as_str().is_some_and(|text| text.contains(member)),
            "case {case:?}: the message must name {member:?}, got {message:?}"
        );
    }
}

/// The configuration the policy reports, against the kind the replacement was
/// stored as.
async fn assert_stored_as(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
    stored: &StoredKind,
    also_reports: &[(&str, Value)],
) {
    let StoredKind {
        language,
        policy_type,
        resource_type,
        resource_locations,
    } = stored;
    let read = get(router, id).await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: the policy must be readable, got {} with {:?}",
        read.status, read.body
    );
    for (pointer, expected) in [
        ("/PolicyDetails/PolicyLanguage", json!(language)),
        ("/PolicyDetails/PolicyType", json!(policy_type)),
        (
            "/PolicyDetails/ResourceType",
            resource_type.map(|value| json!(value)).unwrap_or(Value::Null),
        ),
        (
            "/PolicyDetails/ResourceLocations",
            resource_locations
                .map(|value| json!([value]))
                .unwrap_or(Value::Null),
        ),
    ] {
        let actual = at(read.policy(), pointer);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {pointer} {expected:?}, got {actual:?}"
        );
    }
    for (pointer, expected) in also_reports {
        let actual = at(read.policy(), pointer);
        assert_eq!(
            &actual, expected,
            "case {case:?}: expected {pointer} {expected:?}, got {actual:?}"
        );
    }
}

/// A replacement configuration is judged complete as the kind of policy it
/// replaces, and stored as that same kind's configuration.
#[tokio::test]
async fn a_replacement_is_stored_as_the_kind_it_was_judged_as() {
    let router = emulator();
    for Row {
        case,
        create: create_request,
        replacement,
        also_reports,
        expected,
    } in rows()
    {
        let created = create(&router, create_request).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: the create must be accepted, got {} with {:?}",
            created.status, created.body
        );
        let id = created.policy_id();

        let answer = update(&router, &id, json!({"PolicyDetails": replacement})).await;
        match expected {
            Expected::Stored(stored) => {
                assert_eq!(
                    answer.status, 200,
                    "case {case:?}: the update must be accepted, got {} with {:?}",
                    answer.status, answer.body
                );
                assert_stored_as(&router, case, &id, &stored, &also_reports).await;
            }
            Expected::Omitted(members) => assert_omitted(case, members, &answer),
        }
    }
}

/// ONE configuration, judged by the kind of policy it replaces: a configuration
/// stating none of the members a custom policy is built from is a complete
/// DEFAULT policy configuration (those members are `[Default policies only]`
/// ones, each with a documented default) and an incomplete CUSTOM one, so the
/// same request body is accepted for a default policy — and stored as a default
/// policy's — and refused for a custom policy.
#[tokio::test]
async fn one_configuration_is_judged_by_the_kind_of_policy_it_replaces() {
    let router = emulator();
    // Every `DefaultPolicyTypeValues` member, read against the type a default
    // policy of that kind manages.
    //
    // Source: `smithy_query(query="shape", shape="DefaultPolicyTypeValues")`,
    // read against `PolicyDetails$ResourceType` ("To create a default policy for
    // EBS snapshots ... specify `VOLUME`", "for EBS-backed AMIs ... specify
    // `INSTANCE`").
    for (resource_type, managed_type) in [("VOLUME", SNAPSHOT_TYPE), ("INSTANCE", IMAGE_TYPE)] {
        let case = format!("an empty configuration replacing a default {resource_type} policy");
        let id = create(&router, default_policy_create(resource_type))
            .await
            .policy_id();
        let answer = update(&router, &id, json!({"PolicyDetails": {}})).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: the update must be accepted, got {} with {:?}",
            answer.status, answer.body
        );
        assert_stored_as(
            &router,
            &case,
            &id,
            &StoredKind {
                language: SIMPLIFIED,
                policy_type: managed_type,
                resource_type: Some(resource_type),
                resource_locations: None,
            },
            &[],
        )
        .await;
    }

    for (policy_type, resource_type) in [(SNAPSHOT_TYPE, "VOLUME"), (IMAGE_TYPE, "INSTANCE")] {
        let case = format!("an empty configuration replacing a custom {policy_type} policy");
        let id = create(&router, custom_policy_create(policy_type, resource_type))
            .await
            .policy_id();
        let answer = update(&router, &id, json!({"PolicyDetails": {}})).await;
        assert_omitted(
            &case,
            &["ResourceTypes", "TargetTags", "Schedules"],
            &answer,
        );
        // And the refused update stored nothing: the policy still reports the
        // configuration it was created with.
        assert_stored_as(
            &router,
            &case,
            &id,
            &StoredKind {
                language: STANDARD,
                policy_type,
                resource_type: None,
                resource_locations: Some(CLOUD),
            },
            &[("/PolicyDetails/Schedules/0/Name", json!("daily"))],
        )
        .await;
    }
}
