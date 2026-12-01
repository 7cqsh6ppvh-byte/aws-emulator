// SPDX-License-Identifier: CC0-1.0

//! The CLASS of a lifecycle policy, end to end over HTTP.
//!
//! The rule under test: the class a `CreateLifecyclePolicy` states is persisted on
//! the one record of that policy, so every read projects it — the full
//! `LifecyclePolicy` a `GetLifecyclePolicy` reports and the `LifecyclePolicySummary`
//! a `GetLifecyclePolicies` reports alike — the `policyClass` filter selects the
//! policies of that class, and a policy created without one has no class and reports
//! none ("Returned only for policies that have a class"). `UpdateLifecyclePolicy`
//! declares no `PolicyClass` member, so a policy's class is fixed when it is created.
//!
//! And the count the class publishes: "You can create one MultiAvailabilityZone
//! policy per Region" (`smithy_query(query="doc",
//! shape="CreateLifecyclePolicyRequest", member="PolicyClass")`), so a create that
//! would give a region a second policy of that class is refused with the modelled
//! `LimitExceededException` and mints nothing.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same
//! path a client takes.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_dlm_dlm_20180112::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// An `ExecutionRoleArn` satisfying `^arn:aws(-[a-z]{1,4}){0,2}:iam::\d+:role/` in
/// the emulator's own account, so `iam:PassRole` is granted.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/AWSDataLifecycleManagerDefaultRole";

/// Every value `PolicyClassValues` admits (`smithy_query(query="shape",
/// shape="PolicyClassValues")`): today the class that "Creates a
/// MultiAvailabilityZone policy".
const POLICY_CLASSES: [&str; 1] = ["MULTI_AVAILABILITY_ZONE_POLICY"];

/// A token outside that set — one past the published values, which the member's
/// modelled enum admits no more than any other unlisted word.
const UNMODELLED_POLICY_CLASS: &str = "SINGLE_AVAILABILITY_ZONE_POLICY";

/// The modelled refusal of a create past the per-region count of a class, its
/// `@httpError` status, its `Code` and the `ResourceType` token it reports (the
/// crate's `OPERATIONS.md` error list: `LimitExceededException (HTTP 429)`).
const LIMIT_EXCEEDED_EXCEPTION: &str = "LimitExceededException";
const LIMIT_EXCEEDED_STATUS: u16 = 429;
const LIMIT_EXCEEDED_CODE: &str = "LimitExceeded";
const POLICY_RESOURCE_TYPE: &str = "LIFECYCLE_POLICY";

/// The modelled refusal of a parameter outside what the model admits, and its
/// status.
const INVALID_REQUEST_EXCEPTION: &str = "InvalidRequestException";
const INVALID_REQUEST_STATUS: u16 = 400;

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
    /// The `LifecyclePolicy` a `GetLifecyclePolicy` reported.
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

    /// The summaries `GetLifecyclePolicies` reported.
    fn summaries(&self) -> Vec<Value> {
        self.body["Policies"]
            .as_array()
            .unwrap_or_else(|| {
                panic!(
                    "GetLifecyclePolicies must return a Policies list, got {:?}",
                    self.body
                )
            })
            .clone()
    }

    /// The ids it reported, in the order it reported them.
    fn listed_ids(&self) -> Vec<String> {
        self.summaries()
            .iter()
            .map(|summary| summary["PolicyId"].as_str().unwrap_or_default().to_string())
            .collect()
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

async fn call_in(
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

async fn create_in(router: &MultiServiceRouter, region: &str, request: Value) -> Answer {
    call_in(router, region, "POST", "/policies", Some(request)).await
}

async fn get_in(router: &MultiServiceRouter, region: &str, id: &str) -> Answer {
    call_in(router, region, "GET", &format!("/policies/{id}"), None).await
}

async fn list_in(router: &MultiServiceRouter, region: &str, query: &str) -> Answer {
    call_in(router, region, "GET", &format!("/policies{query}"), None).await
}

/// The value a read reports at `name`, or `Value::Null` when it reports none.
fn member(value: &Value, name: &str) -> Value {
    value.get(name).cloned().unwrap_or(Value::Null)
}

/// The value at `pointer`, or `Value::Null`.
fn at(value: &Value, pointer: &str) -> Value {
    value.pointer(pointer).cloned().unwrap_or(Value::Null)
}

/// A custom EBS snapshot policy's `PolicyDetails`, as a client sends it.
fn snapshot_details() -> Value {
    json!({
        "PolicyType": "EBS_SNAPSHOT_MANAGEMENT",
        "ResourceTypes": ["VOLUME"],
        "TargetTags": [{"Key": "backup", "Value": "daily"}],
        "Schedules": [{
            "Name": "daily",
            "CreateRule": {"Interval": 24, "IntervalUnit": "HOURS"},
            "RetainRule": {"Count": 7},
        }],
    })
}

/// A custom EBS-backed AMI policy's `PolicyDetails`.
fn image_details() -> Value {
    json!({
        "PolicyType": "IMAGE_MANAGEMENT",
        "ResourceTypes": ["INSTANCE"],
        "TargetTags": [{"Key": "backup", "Value": "weekly"}],
        "Schedules": [{
            "Name": "weekly",
            "CreateRule": {"CronExpression": "cron(0 12 * * ? *)"},
            "RetainRule": {"Count": 2},
        }],
    })
}

/// A create request carrying `extra` on top of the three members the model marks
/// `@required`. The description is spelled in the characters
/// `PolicyDescription`'s `@pattern(^[0-9A-Za-z _-]+$)` admits, so a case name is
/// never what gets refused.
fn create_request(description: &str, extra: Value) -> Value {
    let spelled: String = description
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, ' ' | '_' | '-') {
                character
            } else {
                '-'
            }
        })
        .take(500)
        .collect();
    let mut request = json!({
        "ExecutionRoleArn": ROLE_ARN,
        "Description": if spelled.is_empty() { "a policy".to_string() } else { spelled },
        "State": "ENABLED",
    });
    let body = request.as_object_mut().expect("the request is an object");
    for (name, value) in extra.as_object().expect("the extra members are an object") {
        body.insert(name.clone(), value.clone());
    }
    request
}

/// One policy the rule is asserted over.
struct Case {
    label: &'static str,
    /// The region this policy is created in — one per row, since the class is
    /// bounded per region.
    region: &'static str,
    /// What the create states beside the required members.
    stated: Value,
    /// The class every read of it must report, or `Value::Null` for a policy that
    /// has none.
    reported_class: Value,
}

/// RULE — a policy's class is stored at create, reported by every read of it, left
/// alone by an update, and selected by the `policyClass` filter; a policy created
/// without one reports no class at all.
///
/// The rows span: every value `PolicyClassValues` publishes, a classed and a
/// classless policy of the same configuration, both custom policy types, both
/// creation-rule forms and a default policy (which states no class).
#[tokio::test]
async fn a_policys_class_is_stored_reported_and_filterable() {
    let router = emulator();
    let mut cases = vec![
        Case {
            label: "a custom snapshot policy created without a class",
            region: "eu-west-1",
            stated: json!({"PolicyDetails": snapshot_details()}),
            reported_class: Value::Null,
        },
        Case {
            label: "a custom AMI policy created without a class",
            region: "eu-central-1",
            stated: json!({"PolicyDetails": image_details()}),
            reported_class: Value::Null,
        },
        Case {
            label: "a default VOLUME policy, which states no class",
            region: "sa-east-1",
            stated: json!({"DefaultPolicy": "VOLUME"}),
            reported_class: Value::Null,
        },
    ];
    // One row per published class value, each in its own region: the class is
    // bounded per region, so two classed policies cannot share one.
    let classed_regions = ["us-east-1", "us-west-2", "ap-northeast-1", "ca-central-1"];
    for (class, region) in POLICY_CLASSES.iter().zip(classed_regions) {
        cases.push(Case {
            label: "a custom snapshot policy created with a class",
            region,
            stated: json!({"PolicyDetails": snapshot_details(), "PolicyClass": class}),
            reported_class: json!(class),
        });
    }

    for Case {
        label,
        region,
        stated,
        reported_class,
    } in cases
    {
        let created = create_in(&router, region, create_request(label, stated)).await;
        assert_eq!(
            created.status, 200,
            "case {label:?}: expected HTTP 200 from CreateLifecyclePolicy, got {} with {:?}",
            created.status, created.body
        );
        let id = created.policy_id();

        // The full read projects the stored class.
        let read = get_in(&router, region, &id).await;
        assert_eq!(
            read.status, 200,
            "case {label:?}: expected HTTP 200 from GetLifecyclePolicy, got {} with {:?}",
            read.status, read.body
        );
        assert_eq!(
            member(&read.body["Policy"], "PolicyClass"),
            reported_class,
            "case {label:?}: GetLifecyclePolicy must report the stored class, got {:?}",
            member(&read.body["Policy"], "PolicyClass")
        );

        // And the summary read reports the same class for the same policy.
        let listed = list_in(&router, region, "").await;
        let summary = listed
            .summaries()
            .into_iter()
            .find(|summary| summary["PolicyId"] == json!(id))
            .unwrap_or_else(|| {
                panic!("case {label:?}: the region must list the policy it holds, got {listed:?}",
                       listed = listed.body)
            });
        assert_eq!(
            member(&summary, "PolicyClass"),
            reported_class,
            "case {label:?}: the summary must report the same class as the full read, got {:?}",
            member(&summary, "PolicyClass")
        );

        // An update states no class, so the one the policy holds is left alone.
        let updated = call_in(
            &router,
            region,
            "PATCH",
            &format!("/policies/{id}"),
            Some(json!({"Description": "updated description"})),
        )
        .await;
        assert_eq!(
            updated.status, 200,
            "case {label:?}: expected HTTP 200 from UpdateLifecyclePolicy, got {} with {:?}",
            updated.status, updated.body
        );
        assert_eq!(
            member(&get_in(&router, region, &id).await.body["Policy"], "PolicyClass"),
            reported_class,
            "case {label:?}: an update must leave the policy's class as it was"
        );

        // The filter selects the policies OF a class: this policy is reported for
        // its own class and for no other, and a classless one for none.
        for class in POLICY_CLASSES {
            let filtered = list_in(&router, region, &format!("?policyClass={class}")).await;
            assert_eq!(
                filtered.status, 200,
                "case {label:?}: expected HTTP 200 from GetLifecyclePolicies, got {} with {:?}",
                filtered.status, filtered.body
            );
            let expected = reported_class == json!(class);
            assert_eq!(
                filtered.listed_ids().contains(&id),
                expected,
                "case {label:?}: policyClass={class} must {} this policy, got {:?}",
                if expected { "report" } else { "leave out" },
                filtered.listed_ids()
            );
        }
    }
}

/// RULE, the count half — a region holds one policy of a class, so a second create
/// asking for that class is refused with the modelled `LimitExceededException` and
/// mints nothing, while a classless create in that region and a classed create in
/// another region are both accepted. Deleting the policy releases the class again.
#[tokio::test]
async fn a_region_holds_one_policy_of_a_class() {
    let router = emulator();
    let home = "us-east-1";
    let away = "eu-west-1";

    for class in POLICY_CLASSES {
        let request = create_request(
            "the one policy of its class",
            json!({"PolicyDetails": snapshot_details(), "PolicyClass": class}),
        );
        let first = create_in(&router, home, request.clone()).await;
        assert_eq!(
            first.status, 200,
            "case {class:?}: the first policy of a class must be accepted, got {} with {:?}",
            first.status, first.body
        );
        let id = first.policy_id();

        // A second one of the same class, in the same region, is refused.
        let refused = create_in(&router, home, request.clone()).await;
        assert_eq!(
            refused.status, LIMIT_EXCEEDED_STATUS,
            "case {class:?}: expected HTTP {LIMIT_EXCEEDED_STATUS}, got {} with {:?}",
            refused.status, refused.body
        );
        assert!(
            refused.error_code().ends_with(LIMIT_EXCEEDED_EXCEPTION),
            "case {class:?}: expected the modelled {LIMIT_EXCEEDED_EXCEPTION}, got {:?}",
            refused.error_code()
        );
        assert_eq!(
            member(&refused.body, "Code"),
            json!(LIMIT_EXCEEDED_CODE),
            "case {class:?}: expected Code {LIMIT_EXCEEDED_CODE:?}, got {:?}",
            refused.body
        );
        assert_eq!(
            member(&refused.body, "ResourceType"),
            json!(POLICY_RESOURCE_TYPE),
            "case {class:?}: expected ResourceType {POLICY_RESOURCE_TYPE:?}, got {:?}",
            refused.body
        );
        assert!(
            member(&refused.body, "Message")
                .as_str()
                .is_some_and(|message| message.contains(class)),
            "case {class:?}: the refusal must name the class it bounds, got {:?}",
            member(&refused.body, "Message")
        );
        assert_eq!(
            list_in(&router, home, "").await.listed_ids(),
            vec![id.clone()],
            "case {class:?}: a refused create must mint nothing, got {:?}",
            list_in(&router, home, "").await.body
        );

        // A policy of NO class is still accepted in that region: the count bounds
        // the class, not the region's policies.
        let classless = create_in(
            &router,
            home,
            create_request(
                "a classless policy beside it",
                json!({"PolicyDetails": snapshot_details()}),
            ),
        )
        .await;
        assert_eq!(
            classless.status, 200,
            "case {class:?}: a create stating no class must be accepted, got {} with {:?}",
            classless.status, classless.body
        );

        // And another region holds its own policy of that class.
        let elsewhere = create_in(&router, away, request.clone()).await;
        assert_eq!(
            elsewhere.status, 200,
            "case {class:?}: another region must hold its own policy of the class, got {} \
             with {:?}",
            elsewhere.status, elsewhere.body
        );

        // Deleting the one that holds the class releases it.
        let deleted = call_in(&router, home, "DELETE", &format!("/policies/{id}"), None).await;
        assert_eq!(
            deleted.status, 200,
            "case {class:?}: expected HTTP 200 from DeleteLifecyclePolicy, got {} with {:?}",
            deleted.status, deleted.body
        );
        let again = create_in(&router, home, request).await;
        assert_eq!(
            again.status, 200,
            "case {class:?}: the class must be available again once its policy is deleted, \
             got {} with {:?}",
            again.status, again.body
        );
        // Leave the region holding nothing of this class for the next row.
        for id in list_in(&router, home, "").await.listed_ids() {
            call_in(&router, home, "DELETE", &format!("/policies/{id}"), None).await;
        }
        for id in list_in(&router, away, "").await.listed_ids() {
            call_in(&router, away, "DELETE", &format!("/policies/{id}"), None).await;
        }
    }
}

/// The cross-Region copy settings only a MultiAvailabilityZone policy carries:
/// `{"CopyInterval": {...}, "Destinations": [...]}`
/// (`smithy_query(query="shape", shape="CrossRegionCopyConfiguration")` —
/// `CopyInterval` is `{Interval, IntervalUnit}` with `CopyIntervalUnitValues`
/// `DAYS | HOURS`, and `Destinations` is 1..3 `CrossRegionCopyTarget`).
fn copy_configuration(interval: i64, unit: &str, destinations: &[&str]) -> Value {
    json!({
        "CopyInterval": {"Interval": interval, "IntervalUnit": unit},
        "Destinations": destinations
            .iter()
            .map(|region| json!({"TargetRegion": region}))
            .collect::<Vec<Value>>(),
    })
}

/// RULE — `CrossRegionCopyConfiguration` is the configuration parameter a
/// MultiAvailabilityZone policy alone carries: such a policy may state it in the
/// request body or inside `PolicyDetails`, the one stored copy is what every read
/// reports, and an update writes it; a policy of any other kind may state it
/// nowhere, and no request may state it in both places at once.
///
/// The rows span: both places a request can state it, both forms of its copy
/// interval, one and several destinations, the create and the update, and a
/// classed, a classless and a default policy.
#[tokio::test]
async fn the_cross_region_copy_configuration_belongs_to_a_multi_availability_zone_policy() {
    let router = emulator();
    let class = POLICY_CLASSES[0];

    // Accepted for a policy of the class, in either place, and reported back.
    // Each row gets its own region: a region holds one policy of a class.
    let accepted: Vec<(&str, &str, bool, Value)> = vec![
        (
            "stated in the request body, hourly copies to one Region",
            "us-east-1",
            true,
            copy_configuration(1, "HOURS", &["us-west-2"]),
        ),
        (
            "stated inside PolicyDetails, daily copies to three Regions",
            "us-west-2",
            false,
            copy_configuration(3, "DAYS", &["us-east-1", "eu-west-1", "ap-northeast-1"]),
        ),
    ];
    for (case, region, in_body, configuration) in accepted {
        let extra = if in_body {
            json!({
                "PolicyClass": class,
                "PolicyDetails": snapshot_details(),
                "CrossRegionCopyConfiguration": configuration,
            })
        } else {
            let mut details = snapshot_details();
            details["CrossRegionCopyConfiguration"] = configuration.clone();
            json!({"PolicyClass": class, "PolicyDetails": details})
        };
        let created = create_in(&router, region, create_request(case, extra)).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected HTTP 200 from CreateLifecyclePolicy, got {} with {:?}",
            created.status, created.body
        );
        let id = created.policy_id();
        let read = get_in(&router, region, &id).await;
        assert_eq!(
            at(read.policy(), "/PolicyDetails/CrossRegionCopyConfiguration"),
            configuration,
            "case {case:?}: the read must report the stored copy settings, got {:?}",
            at(read.policy(), "/PolicyDetails/CrossRegionCopyConfiguration")
        );

        // An update writes them, and the read reports what it wrote.
        let replacement = copy_configuration(12, "HOURS", &["eu-central-1"]);
        let updated = call_in(
            &router,
            region,
            "PATCH",
            &format!("/policies/{id}"),
            Some(json!({"CrossRegionCopyConfiguration": replacement})),
        )
        .await;
        assert_eq!(
            updated.status, 200,
            "case {case:?}: expected HTTP 200 from UpdateLifecyclePolicy, got {} with {:?}",
            updated.status, updated.body
        );
        assert_eq!(
            at(
                get_in(&router, region, &id).await.policy(),
                "/PolicyDetails/CrossRegionCopyConfiguration"
            ),
            copy_configuration(12, "HOURS", &["eu-central-1"]),
            "case {case:?}: the read must report the settings the update wrote"
        );
    }

    // Refused for every other kind of policy, wherever it is stated, and for a
    // request stating it in both places at once.
    let configuration = copy_configuration(1, "HOURS", &["us-west-2"]);
    let mut details_with_configuration = snapshot_details();
    details_with_configuration["CrossRegionCopyConfiguration"] = configuration.clone();
    let refused: Vec<(&str, Value)> = vec![
        (
            "a classless custom policy stating it in the request body",
            json!({
                "PolicyDetails": snapshot_details(),
                "CrossRegionCopyConfiguration": configuration.clone(),
            }),
        ),
        (
            "a classless custom policy stating it inside PolicyDetails",
            json!({"PolicyDetails": details_with_configuration.clone()}),
        ),
        (
            "a default policy stating it in the request body",
            json!({
                "DefaultPolicy": "VOLUME",
                "CrossRegionCopyConfiguration": configuration.clone(),
            }),
        ),
        (
            "a policy of the class stating it in both places at once",
            json!({
                "PolicyClass": class,
                "PolicyDetails": details_with_configuration,
                "CrossRegionCopyConfiguration": configuration.clone(),
            }),
        ),
    ];
    let region = "sa-east-1";
    for (case, extra) in refused {
        let answer = create_in(&router, region, create_request(case, extra)).await;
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
        assert!(
            member(&answer.body, "Message")
                .as_str()
                .is_some_and(|message| message.contains("CrossRegionCopyConfiguration")),
            "case {case:?}: the refusal must name the parameter, got {:?}",
            member(&answer.body, "Message")
        );
        assert_eq!(
            list_in(&router, region, "").await.listed_ids(),
            Vec::<String>::new(),
            "case {case:?}: a refused create must mint nothing, got {:?}",
            list_in(&router, region, "").await.body
        );
    }

    // And an update of a policy that is not of the class is refused too, leaving
    // the stored configuration as it was.
    let subject = create_in(
        &router,
        region,
        create_request(
            "a classless custom policy to patch",
            json!({"PolicyDetails": snapshot_details()}),
        ),
    )
    .await;
    assert_eq!(
        subject.status, 200,
        "the classless subject policy must be created, got {} with {:?}",
        subject.status, subject.body
    );
    let subject = subject.policy_id();
    let stored = at(get_in(&router, region, &subject).await.policy(), "/PolicyDetails");
    let patched = call_in(
        &router,
        region,
        "PATCH",
        &format!("/policies/{subject}"),
        Some(json!({"CrossRegionCopyConfiguration": configuration})),
    )
    .await;
    assert_eq!(
        patched.status, INVALID_REQUEST_STATUS,
        "patching the parameter onto a classless policy must be refused, got {} with {:?}",
        patched.status, patched.body
    );
    assert_eq!(
        at(get_in(&router, region, &subject).await.policy(), "/PolicyDetails"),
        stored,
        "a refused update must leave the stored configuration as it was"
    );
}

/// RULE, the other member the class admits — `Exclusions` is "[Default and
/// MultiAvailabilityZone policies only]", so a policy of the class states and
/// reports it while the rest of that set, `CrossRegionCopyTargets` included,
/// stays refused for one ("Use CrossRegionCopyConfiguration instead").
#[tokio::test]
async fn a_policy_of_the_class_states_the_exclusions_of_that_set_and_none_of_the_rest() {
    let router = emulator();
    let class = POLICY_CLASSES[0];
    let exclusions = json!({"ExcludeBootVolumes": true, "ExcludeVolumeTypes": ["gp2"]});

    let region = "us-east-1";
    let created = create_in(
        &router,
        region,
        create_request(
            "a policy of the class stating its exclusions",
            json!({
                "PolicyClass": class,
                "PolicyDetails": snapshot_details(),
                "Exclusions": exclusions,
            }),
        ),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "a policy of the class must take its exclusions, got {} with {:?}",
        created.status, created.body
    );
    assert_eq!(
        at(
            get_in(&router, region, &created.policy_id()).await.policy(),
            "/PolicyDetails/Exclusions"
        ),
        exclusions,
        "the read must report the exclusions the create stated"
    );

    // The rest of that set belongs to a default policy alone, whichever place a
    // request states it in.
    let others: Vec<(&str, &str, Value)> = vec![
        ("CrossRegionCopyTargets", "us-west-2", json!([{"TargetRegion": "us-east-1"}])),
        ("CreateInterval", "eu-west-1", json!(2)),
        ("RetainInterval", "eu-central-1", json!(7)),
        ("CopyTags", "ap-northeast-1", json!(true)),
        ("ExtendDeletion", "ca-central-1", json!(true)),
    ];
    for (member_name, region, value) in others {
        let case = format!("a policy of the class stating {member_name}");
        let mut extra = json!({"PolicyClass": class, "PolicyDetails": snapshot_details()});
        extra[member_name] = value;
        let answer = create_in(&router, region, create_request(&case, extra)).await;
        assert_eq!(
            answer.status, INVALID_REQUEST_STATUS,
            "case {case:?}: expected HTTP {INVALID_REQUEST_STATUS}, got {} with {:?}",
            answer.status, answer.body
        );
        assert!(
            member(&answer.body, "Message")
                .as_str()
                .is_some_and(|message| message.contains(member_name)),
            "case {case:?}: the refusal must name {member_name:?}, got {:?}",
            member(&answer.body, "Message")
        );
        assert_eq!(
            list_in(&router, region, "").await.listed_ids(),
            Vec::<String>::new(),
            "case {case:?}: a refused create must mint nothing"
        );
    }
}

/// A class outside the published value set is no class at all: the create is
/// refused with this service's own `InvalidRequestException` and stores nothing.
#[tokio::test]
async fn a_class_outside_the_published_set_is_refused() {
    let router = emulator();
    let region = "us-west-2";
    let refused = create_in(
        &router,
        region,
        create_request(
            "an unmodelled class",
            json!({
                "PolicyDetails": snapshot_details(),
                "PolicyClass": UNMODELLED_POLICY_CLASS,
            }),
        ),
    )
    .await;
    assert_eq!(
        refused.status, INVALID_REQUEST_STATUS,
        "case {UNMODELLED_POLICY_CLASS:?}: expected HTTP {INVALID_REQUEST_STATUS}, got {} \
         with {:?}",
        refused.status, refused.body
    );
    assert!(
        refused.error_code().ends_with(INVALID_REQUEST_EXCEPTION),
        "case {UNMODELLED_POLICY_CLASS:?}: expected the modelled {INVALID_REQUEST_EXCEPTION}, \
         got {:?}",
        refused.error_code()
    );
    assert_eq!(
        list_in(&router, region, "").await.listed_ids(),
        Vec::<String>::new(),
        "case {UNMODELLED_POLICY_CLASS:?}: a refused create must store nothing, got {:?}",
        list_in(&router, region, "").await.body
    );
}
