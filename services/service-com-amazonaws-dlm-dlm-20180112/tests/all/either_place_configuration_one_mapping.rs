// SPDX-License-Identifier: CC0-1.0

//! ONE configuration, written by either write path, read back the same way —
//! end to end over HTTP.
//!
//! The rule under test: the configuration a request may state in either of the
//! two places that declare it lands on the stored policy through ONE mapping —
//! which member of that configuration lands on which field of the record, and
//! how the destination list is normalised — so a `CreateLifecyclePolicy` that
//! states a configuration and an `UpdateLifecyclePolicy` that states the SAME
//! configuration leave a policy reporting the same configuration, member for
//! member, and a member neither states takes the default its own documentation
//! publishes on both paths.
//!
//! Both former callers of that mapping drive it here: a create states the
//! configuration (in the request body, and inside the structure for the
//! `[MultiAvailabilityZone policies only]` member), and an update states the
//! same configuration inside the structure it replaces the policy's
//! configuration with.
//!
//! Every case drives the router, so each one exercises routing,
//! deserialization, the handler, the persisted record and serialization — the
//! only path on which "written by the create but not by the update" can be seen.
//!
//! The rows span what the rule generalises over: which members the
//! configuration states (all of them, subsets of three and one, none at all),
//! both kinds of default policy, the member types (integer, boolean, list,
//! structure), both truth values of each boolean, both published bounds of each
//! interval, a destination list of one, two and three elements, each form of
//! exclusion the target resource type admits, and the
//! MultiAvailabilityZone-only member that is stated inside the structure
//! instead.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_dlm_dlm_20180112::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// `PolicyDetails$PolicyLanguage`: "`SIMPLIFIED` To create a default or
/// MultiAvailabilityZone policy."
const SIMPLIFIED: &str = "SIMPLIFIED";

/// The `PolicyClassValues` member that "Creates a MultiAvailabilityZone policy"
/// (`smithy_query(query="shape", shape="PolicyClassValues")`). One such policy
/// per Region, so the two subjects below live in two Regions.
const MULTI_AVAILABILITY_ZONE_POLICY: &str = "MULTI_AVAILABILITY_ZONE_POLICY";

/// The configuration members both request bodies and the `PolicyDetails`
/// structure declare for a DEFAULT policy, in the order the model declares them.
///
/// Source: `smithy_query(query="operation",
/// operation="CreateLifecyclePolicy,UpdateLifecyclePolicy")` read against
/// `smithy_query(query="shape", shape="PolicyDetails")` — each one's doc opens
/// with `[Default policies only]`.
const DEFAULT_POLICY_MEMBERS: [&str; 6] = [
    "CreateInterval",
    "RetainInterval",
    "CopyTags",
    "CrossRegionCopyTargets",
    "ExtendDeletion",
    "Exclusions",
];

/// An `ExecutionRoleArn` satisfying `^arn:aws(-[a-z]{1,3}){0,2}:iam::\d+:role/`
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
}

/// A SigV4 credential scope naming this service — what routes the request to dlm.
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

async fn create(router: &MultiServiceRouter, region: &str, request: Value) -> Answer {
    call(router, region, "POST", "/policies", Some(request)).await
}

async fn get(router: &MultiServiceRouter, region: &str, id: &str) -> Answer {
    call(router, region, "GET", &format!("/policies/{id}"), None).await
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

fn at(value: &Value, pointer: &str) -> Value {
    value.pointer(pointer).cloned().unwrap_or(Value::Null)
}

/// The default a `[Default policies only]` member takes when nothing states a
/// value: `CreateInterval` "If you do not specify a value, the default is 1",
/// `RetainInterval` 7, `CopyTags` and `ExtendDeletion` "the default is false",
/// and a policy with no destination list makes no cross-Region copies and
/// excludes nothing (`smithy_query(query="shape", shape="PolicyDetails")`).
fn documented_default(member: &str) -> Value {
    match member {
        "CreateInterval" => json!(1),
        "RetainInterval" => json!(7),
        "CopyTags" | "ExtendDeletion" => json!(false),
        "CrossRegionCopyTargets" | "Exclusions" => Value::Null,
        other => panic!("{other:?} is not a [Default policies only] member"),
    }
}

/// A destination list of `regions`, each spelling matching `TargetRegion`'s
/// `^([a-z]+-){2,3}\d$`. `CrossRegionCopyTargetList` is
/// `@length(min: 0, max: 3)`.
fn copy_targets(regions: &[&str]) -> Value {
    regions
        .iter()
        .map(|region| json!({"TargetRegion": region}))
        .collect::<Vec<Value>>()
        .into()
}

/// One row: the kind of default policy, and the configuration ONE create and
/// ONE update each state for it.
struct Row {
    case: &'static str,
    /// A `DefaultPolicyTypeValues` member (`VOLUME` | `INSTANCE`).
    resource_type: &'static str,
    /// The configuration members the request states, with their values; the
    /// others are stated nowhere.
    stated: Vec<(&'static str, Value)>,
}

/// The table: a configuration stating every member, subsets of it, and none of
/// it, for both kinds of default policy.
///
/// Every interval pair is a legal one — the bounds `CreateInterval` ("can range
/// from 1 to 7 days") and `RetainInterval` ("from 2 to 14 days") publish, with
/// the retention period greater than the creation frequency — and each form of
/// exclusion is one the row's target resource type admits
/// (`smithy_query(query="shape", shape="Exclusions")`: `ExcludeBootVolumes` and
/// `ExcludeVolumeTypes` for snapshots of volumes, `ExcludeTags` beside them).
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a VOLUME default policy stating every member",
            resource_type: "VOLUME",
            stated: vec![
                ("CreateInterval", json!(3)),
                ("RetainInterval", json!(10)),
                ("CopyTags", json!(true)),
                ("CrossRegionCopyTargets", copy_targets(&["us-west-2"])),
                ("ExtendDeletion", json!(true)),
                ("Exclusions", json!({"ExcludeBootVolumes": true})),
            ],
        },
        Row {
            case: "a VOLUME default policy at both published interval bounds, copying to three Regions",
            resource_type: "VOLUME",
            stated: vec![
                ("CreateInterval", json!(1)),
                ("RetainInterval", json!(14)),
                ("CopyTags", json!(false)),
                (
                    "CrossRegionCopyTargets",
                    copy_targets(&["us-west-2", "ap-south-1", "eu-west-3"]),
                ),
                ("ExtendDeletion", json!(false)),
                (
                    "Exclusions",
                    json!({"ExcludeVolumeTypes": ["gp2", "io1", "standard"]}),
                ),
            ],
        },
        Row {
            case: "a VOLUME default policy stating three members",
            resource_type: "VOLUME",
            stated: vec![
                ("CreateInterval", json!(7)),
                ("RetainInterval", json!(8)),
                ("CopyTags", json!(true)),
            ],
        },
        Row {
            case: "an INSTANCE default policy stating the retention floor and an exclusion",
            resource_type: "INSTANCE",
            stated: vec![
                ("RetainInterval", json!(2)),
                ("ExtendDeletion", json!(true)),
                (
                    "Exclusions",
                    json!({"ExcludeTags": [{"Key": "stage", "Value": "dev"}]}),
                ),
            ],
        },
        Row {
            case: "an INSTANCE default policy stating the destination list alone",
            resource_type: "INSTANCE",
            stated: vec![(
                "CrossRegionCopyTargets",
                copy_targets(&["us-east-1", "eu-central-1"]),
            )],
        },
        Row {
            case: "an INSTANCE default policy stating none of the members",
            resource_type: "INSTANCE",
            stated: Vec::new(),
        },
    ]
}

/// The value this row states for `member`, or `None` when it states none.
fn stated_value(row: &Row, member: &str) -> Option<Value> {
    row.stated
        .iter()
        .find(|(name, _)| *name == member)
        .map(|(_, value)| value.clone())
}

/// A create of a default policy stating this row's configuration in the request
/// body, beside `DefaultPolicy` — the body form of the resource type.
fn create_request(row: &Row) -> Value {
    let mut request = json!({
        "ExecutionRoleArn": role_arn(),
        "Description": "a default policy created with its configuration",
        "State": "ENABLED",
        "DefaultPolicy": row.resource_type,
    });
    for (member, value) in &row.stated {
        request[*member] = value.clone();
    }
    request
}

/// A create of a default policy of this row's kind holding no configuration of
/// its own: the subject the update below configures.
fn bare_create_request(row: &Row) -> Value {
    json!({
        "ExecutionRoleArn": role_arn(),
        "Description": "a default policy to configure by update",
        "State": "ENABLED",
        "DefaultPolicy": row.resource_type,
    })
}

/// An update replacing a policy's configuration with the SAME configuration the
/// create above states, inside the `PolicyDetails` structure. An update's body
/// declares no resource-type member and may not change the type anyway, so the
/// structure restates nothing but the language.
fn update_request(row: &Row) -> Value {
    let mut details = json!({"PolicyLanguage": SIMPLIFIED});
    for (member, value) in &row.stated {
        details[*member] = value.clone();
    }
    json!({"PolicyDetails": details})
}

/// Assert a read of `id` reports exactly the configuration `row` states, each
/// member it states nowhere at the default that member documents.
async fn assert_reports_the_configuration(
    router: &MultiServiceRouter,
    region: &str,
    id: &str,
    case: &str,
    row: &Row,
) -> Value {
    let read = get(router, region, id).await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: the policy must be readable, got {} with {:?}",
        read.status, read.body
    );
    for member in DEFAULT_POLICY_MEMBERS {
        let expected =
            stated_value(row, member).unwrap_or_else(|| documented_default(member));
        let pointer = format!("/PolicyDetails/{member}");
        let actual = at(read.policy(), &pointer);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {pointer} {expected:?}, got {actual:?}"
        );
    }
    for (pointer, expected) in [
        ("/DefaultPolicy", json!(true)),
        ("/PolicyDetails/ResourceType", json!(row.resource_type)),
        ("/PolicyDetails/PolicyLanguage", json!(SIMPLIFIED)),
    ] {
        let actual = at(read.policy(), pointer);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {pointer} {expected:?}, got {actual:?}"
        );
    }
    at(read.policy(), "/PolicyDetails")
}

/// A create that states a configuration and an update that states the same
/// configuration leave a policy reporting the same configuration.
#[tokio::test]
async fn the_create_and_the_update_apply_one_configuration_the_same_way() {
    let router = emulator();
    let region = "ca-central-1";
    for row in rows() {
        // The create path: the configuration stated by the request that mints
        // the policy.
        let case = format!("{} on the create path", row.case);
        let created = create(&router, region, create_request(&row)).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: the create must be accepted, got {} with {:?}",
            created.status, created.body
        );
        let created_id = created.policy_id();
        let by_create =
            assert_reports_the_configuration(&router, region, &created_id, &case, &row).await;

        // The update path: the same configuration stated by a request that
        // replaces the configuration of a policy holding none.
        let case = format!("{} on the update path", row.case);
        let subject = create(&router, region, bare_create_request(&row)).await;
        assert_eq!(
            subject.status, 200,
            "case {case:?}: the subject policy must be created, got {} with {:?}",
            subject.status, subject.body
        );
        let updated_id = subject.policy_id();
        let patched = update(&router, region, &updated_id, update_request(&row)).await;
        assert_eq!(
            patched.status, 200,
            "case {case:?}: the update must be accepted, got {} with {:?}",
            patched.status, patched.body
        );
        let by_update =
            assert_reports_the_configuration(&router, region, &updated_id, &case, &row).await;

        assert_eq!(
            by_create, by_update,
            "case {case:?}: one configuration written by either path must be reported \
             identically, got {by_create:?} from the create and {by_update:?} from the update"
        );
    }
}

/// A complete custom EBS snapshot configuration: the three members such a policy
/// is built from, with every member the service materializes left out.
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

/// The cross-Region copy settings a MultiAvailabilityZone policy states instead
/// of a destination list: `{"CopyInterval": {...}, "Destinations": [...]}`
/// (`smithy_query(query="shape", shape="CrossRegionCopyConfiguration")`).
fn copy_configuration(interval: i64, unit: &str, destinations: &[&str]) -> Value {
    json!({
        "CopyInterval": {"Interval": interval, "IntervalUnit": unit},
        "Destinations": destinations
            .iter()
            .map(|region| json!({"TargetRegion": region}))
            .collect::<Vec<Value>>(),
    })
}

/// A create of a MultiAvailabilityZone policy whose configuration structure
/// carries `extra` on top of the custom snapshot configuration.
fn multi_availability_zone_create(extra: Option<Value>) -> Value {
    let mut details = snapshot_details();
    if let Some(configuration) = extra {
        details["CrossRegionCopyConfiguration"] = configuration;
    }
    json!({
        "ExecutionRoleArn": role_arn(),
        "Description": "a MultiAvailabilityZone policy",
        "State": "ENABLED",
        "PolicyClass": MULTI_AVAILABILITY_ZONE_POLICY,
        "PolicyDetails": details,
    })
}

/// And the member of that same configuration a MultiAvailabilityZone policy
/// alone carries takes the same path: stated inside the structure, it is applied
/// by the create and by the update through the one mapping, and a replacement
/// stating it nowhere takes it back to the state of a policy that carries none.
#[tokio::test]
async fn the_multi_availability_zone_member_takes_the_same_path() {
    let router = emulator();
    // One policy of the class per Region, so the two subjects live in two.
    let created_in = "us-east-1";
    let updated_in = "us-west-2";
    let configuration = copy_configuration(12, "HOURS", &["eu-west-1", "ap-northeast-1"]);

    let case = "a MultiAvailabilityZone policy created with its copy settings";
    let created = create(
        &router,
        created_in,
        multi_availability_zone_create(Some(configuration.clone())),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: the create must be accepted, got {} with {:?}",
        created.status, created.body
    );
    let created_id = created.policy_id();
    let by_create = at(
        get(&router, created_in, &created_id).await.policy(),
        "/PolicyDetails/CrossRegionCopyConfiguration",
    );
    assert_eq!(
        by_create, configuration,
        "case {case:?}: expected the stored copy settings {configuration:?}, got {by_create:?}"
    );

    let case = "a MultiAvailabilityZone policy given its copy settings by an update";
    let subject = create(&router, updated_in, multi_availability_zone_create(None)).await;
    assert_eq!(
        subject.status, 200,
        "case {case:?}: the subject policy must be created, got {} with {:?}",
        subject.status, subject.body
    );
    let updated_id = subject.policy_id();
    let mut replacement = snapshot_details();
    replacement["CrossRegionCopyConfiguration"] = configuration.clone();
    let patched = update(
        &router,
        updated_in,
        &updated_id,
        json!({"PolicyDetails": replacement}),
    )
    .await;
    assert_eq!(
        patched.status, 200,
        "case {case:?}: the update must be accepted, got {} with {:?}",
        patched.status, patched.body
    );
    let by_update = at(
        get(&router, updated_in, &updated_id).await.policy(),
        "/PolicyDetails/CrossRegionCopyConfiguration",
    );
    assert_eq!(
        by_update, by_create,
        "case {case:?}: one configuration written by either path must be reported \
         identically, got {by_create:?} from the create and {by_update:?} from the update"
    );

    // And a replacement stating the member nowhere leaves the policy carrying
    // none of it, as the policy created without it carries none.
    let case = "a replacement stating no copy settings";
    let patched = update(
        &router,
        created_in,
        &created_id,
        json!({"PolicyDetails": snapshot_details()}),
    )
    .await;
    assert_eq!(
        patched.status, 200,
        "case {case:?}: the update must be accepted, got {} with {:?}",
        patched.status, patched.body
    );
    let after_reset = at(
        get(&router, created_in, &created_id).await.policy(),
        "/PolicyDetails/CrossRegionCopyConfiguration",
    );
    assert_eq!(
        after_reset,
        Value::Null,
        "case {case:?}: expected no copy settings, got {after_reset:?}"
    );
}
