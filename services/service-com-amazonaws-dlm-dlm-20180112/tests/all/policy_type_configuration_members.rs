// SPDX-License-Identifier: CC0-1.0

//! Which configuration members the TYPE of policy a request writes admits, end
//! to end over HTTP.
//!
//! The rule under test: a configuration member whose own documentation admits
//! policies of one `PolicyDetails$PolicyType` only is refused for a policy of
//! another type — `InvalidRequestException` (HTTP 400, `Code`
//! `InvalidParameter`) naming the type the policy manages and the members
//! refused — and nothing is stored or changed; a policy of the type that admits
//! the member stores it and every read reports it. It is the policy-type half of
//! `Parameters`' "The set of valid parameters depends on the combination of
//! policy type and target resource type", whose target half this crate already
//! enforces.
//!
//! Sources, from `smithy_query(query="shape", shape="PolicyDetails")`,
//! `smithy_query(query="shape", shape="Schedule")`,
//! `smithy_query(query="shape", shape="CreateRule")`,
//! `smithy_query(query="shape", shape="CrossRegionCopyRule")`,
//! `smithy_query(query="shape", shape="ShareRule")`,
//! `smithy_query(query="shape", shape="FastRestoreRule")`,
//! `smithy_query(query="shape", shape="DeprecateRule")` and
//! `smithy_query(query="shape", shape="Parameters")`:
//!
//! * `[Custom snapshot policies only]` — `CreateRule$Location`,
//!   `CreateRule$Scripts`, `Schedule$FastRestoreRule`,
//!   `CrossRegionCopyRule$Target`, `Schedule$ShareRules` (`ShareRule`),
//!   `Parameters$ExcludeBootVolume` and `Parameters$ExcludeDataVolumeTags`;
//! * `[Custom AMI policies only]` — `Schedule$DeprecateRule`,
//!   `CrossRegionCopyRule$DeprecateRule` and `Parameters$NoReboot`;
//! * `[Custom snapshot and AMI policies only]` —
//!   `PolicyDetails$ResourceLocations`, `PolicyDetails$TargetTags`,
//!   `PolicyDetails$Schedules`, `PolicyDetails$Parameters` and
//!   `PolicyDetails$ResourceTypes`, whose sentence names "snapshot and AMI
//!   lifecycle policies";
//! * `[Event-based policies only]` — `PolicyDetails$EventSource` and
//!   `PolicyDetails$Actions`.
//!
//! The rows span what the rule generalises over: every one of those members,
//! both directions of the snapshot/AMI restriction and both directions of the
//! event-based one, every member of `PolicyTypeValues` as the type of the policy
//! written, a member of each structure that carries one (the configuration, a
//! schedule, its creation rule, its cross-Region copy rule, the optional
//! parameters), the first and a later element of `Schedules`, two entries of the
//! `LocationValues` catalog, several refused members at once, and both the
//! create and the update path.
//!
//! A refused member is named by the one convention this crate reports a refused
//! parameter by (`refused_parameter_element_names.rs` pins it): the model's own
//! member name, qualified by the structure that carries it and subscripted onto
//! every collection on the way, so each row states the name it expects in full.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_dlm_dlm_20180112::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region these requests are signed for.
const REGION: &str = "us-west-2";

/// A destination Region for a cross-Region copy, matching `TargetRegion`'s
/// `^([a-z]+-){2,3}\d$`.
const OTHER_REGION: &str = "eu-west-1";

/// The modelled client error this service answers for a refused parameter, its
/// `@httpError` status and its `Code`.
const INVALID_REQUEST_EXCEPTION: &str = "InvalidRequestException";
const INVALID_REQUEST_STATUS: u16 = 400;
const INVALID_PARAMETER_CODE: &str = "InvalidParameter";

/// Every `PolicyTypeValues` member, verbatim from the model
/// (`smithy_query(query="shape", shape="PolicyTypeValues")`): the type that
/// "manages the lifecycle of Amazon EBS snapshots", the one that manages
/// "EBS-backed AMIs", and the one that "performs specific actions when a defined
/// event occurs".
const SNAPSHOT_POLICY_TYPE: &str = "EBS_SNAPSHOT_MANAGEMENT";
const IMAGE_POLICY_TYPE: &str = "IMAGE_MANAGEMENT";
const EVENT_BASED_POLICY_TYPE: &str = "EVENT_BASED_POLICY";

/// The two types a schedule-driven configuration can manage, which is what each
/// row below is driven on: the type its member admits AND the other one.
const CUSTOM_POLICY_TYPES: [&str; 2] = [SNAPSHOT_POLICY_TYPE, IMAGE_POLICY_TYPE];

/// `ResourceTypeValues` members, verbatim from the model
/// (`smithy_query(query="shape", shape="ResourceTypeValues")`).
const INSTANCE_TARGET: &str = "INSTANCE";
const VOLUME_TARGET: &str = "VOLUME";

/// Two `LocationValues` entries other than the `CLOUD` the service materializes
/// (`smithy_query(query="shape", shape="LocationValues")`: `CLOUD`,
/// `OUTPOST_LOCAL`, `LOCAL_ZONE`), so an accepted row reports the value the
/// request stated rather than the default.
const OUTPOST_LOCATION: &str = "OUTPOST_LOCAL";
const LOCAL_ZONE_LOCATION: &str = "LOCAL_ZONE";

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
        self.body["Message"]
            .as_str()
            .or_else(|| self.body["message"].as_str())
            .unwrap_or_default()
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

/// `CreateLifecyclePolicy` with `details` as the configuration.
async fn create(router: &MultiServiceRouter, description: &str, details: &Value) -> Answer {
    call(
        router,
        "POST",
        "/policies",
        Some(json!({
            "ExecutionRoleArn": role_arn(),
            "Description": description,
            "State": "ENABLED",
            "PolicyDetails": details,
        })),
    )
    .await
}

/// `UpdateLifecyclePolicy`, replacing the policy's configuration.
async fn update(router: &MultiServiceRouter, id: &str, details: &Value) -> Answer {
    call(
        router,
        "PATCH",
        &format!("/policies/{id}"),
        Some(json!({"PolicyDetails": details})),
    )
    .await
}

/// The configuration `GetLifecyclePolicy` reports for `id`.
async fn read_details(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let answer = call(router, "GET", &format!("/policies/{id}"), None).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected HTTP 200 from GetLifecyclePolicy, got {} with {:?}",
        answer.status, answer.body
    );
    at(&answer.body, "/Policy/PolicyDetails")
}

/// How many policies the store holds, read through `GetLifecyclePolicies`.
async fn policy_count(router: &MultiServiceRouter) -> usize {
    call(router, "GET", "/policies", None).await.body["Policies"]
        .as_array()
        .map(Vec::len)
        .unwrap_or_default()
}

fn at(value: &Value, pointer: &str) -> Value {
    value.pointer(pointer).cloned().unwrap_or(Value::Null)
}

/// The refusal wording this service answers for members the type of policy does
/// not admit: the fixed text, the policy type wrapped in braces, and the
/// parameter name of each member refused.
fn invalid_for_policy_type(policy_type: &str, members: &[&str]) -> String {
    format!(
        "The following parameter(s) are invalid for Policy Type {{{policy_type}}}: {}",
        members.join(", ")
    )
}

/// Assert `answer` is the modelled refusal naming exactly `members` for
/// `policy_type`.
fn assert_refused_for_policy_type(
    case: &str,
    answer: &Answer,
    policy_type: &str,
    members: &[&str],
) {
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
        at(&answer.body, "/Code")
    );
    let expected = invalid_for_policy_type(policy_type, members);
    assert_eq!(
        answer.message(),
        expected,
        "case {case:?}: expected {expected:?}, got {:?}",
        answer.message()
    );
    // Neither structured list: the members refused are not parameters of the
    // request itself, and none of them was omitted or stated beside a parameter
    // it cannot be combined with.
    for list in ["RequiredParameters", "MutuallyExclusiveParameters"] {
        let reported = at(&answer.body, &format!("/{list}"));
        assert_eq!(
            reported,
            Value::Null,
            "case {case:?}: {list} must be absent, got {reported:?}"
        );
    }
}

/// A schedule the service accepts on its own: an interval-driven creation rule
/// (`CreateRule$Interval`'s supported values include 24) and count-based
/// retention of more than one snapshot, which is the floor a rule acting on
/// retained snapshots raises.
fn good_schedule(name: &str) -> Value {
    json!({
        "Name": name,
        "CreateRule": {"Interval": 24, "IntervalUnit": "HOURS"},
        "RetainRule": {"Count": 2},
    })
}

/// A complete custom configuration of `policy_type` targeting `target` and
/// carrying `schedules`.
fn details_for(policy_type: &str, target: &str, schedules: Value) -> Value {
    json!({
        "PolicyType": policy_type,
        // `ResourceTypeValuesList` is `@length(min: 1, max: 1)`, so a custom
        // policy targets exactly one resource type.
        "ResourceTypes": [target],
        "TargetTags": [{"Key": "backup", "Value": "daily"}],
        "Schedules": schedules,
    })
}

/// The base configuration of the rows whose member sits on a schedule or its
/// creation rule: one schedule.
fn one_schedule_details(policy_type: &str, target: &str) -> Value {
    details_for(policy_type, target, json!([good_schedule("daily")]))
}

/// The same with a SECOND schedule, so a member stated on a later element of
/// `Schedules` is judged too.
fn two_schedule_details(policy_type: &str, target: &str) -> Value {
    details_for(
        policy_type,
        target,
        json!([good_schedule("daily"), good_schedule("weekly")]),
    )
}

/// The base configuration of the rows whose member sits on a cross-Region copy
/// rule: one schedule carrying one such rule. `CrossRegionCopyRule$Encrypted` is
/// `@required`, and the rule acts on retained snapshots, so the schedule retains
/// more than none of them.
fn copy_rule_details(policy_type: &str, target: &str) -> Value {
    let mut schedule = good_schedule("copied");
    schedule["CrossRegionCopyRules"] = json!([{"Encrypted": false}]);
    details_for(policy_type, target, json!([schedule]))
}

/// The base configuration of the rows whose member sits in `Parameters`.
fn parameter_details(policy_type: &str, target: &str) -> Value {
    let mut details = one_schedule_details(policy_type, target);
    details["Parameters"] = json!({});
    details
}

/// An event-based policy's configuration: the event that activates it and the
/// action it performs.
fn event_based_details() -> Value {
    json!({
        "PolicyType": EVENT_BASED_POLICY_TYPE,
        "EventSource": {
            "Type": "MANAGED_CWE",
            "Parameters": {
                "EventType": "shareSnapshot",
                "SnapshotOwner": ["000000000000"],
                "DescriptionRegex": "^.*$",
            },
        },
        "Actions": [{
            "Name": "copy",
            "CrossRegionCopy": [{
                "Target": OTHER_REGION,
                "EncryptionConfiguration": {"Encrypted": false},
                "RetainRule": {"Interval": 1, "IntervalUnit": "DAYS"},
            }],
        }],
    })
}

/// `details` with `value` stated at `member` of the structure `parent` points at.
fn stating(mut details: Value, parent: &str, member: &str, value: &Value) -> Value {
    let holder = details
        .pointer_mut(parent)
        .expect("the base configuration carries the member's parent structure");
    holder[member] = value.clone();
    details
}

/// One configuration member the documentation admits for policies of ONE type,
/// with that type and a complete configuration to state it inside.
struct TypeRestricted {
    case: &'static str,
    /// The member's own wire name, as the request states it.
    member: &'static str,
    /// The parameter name a refusal spells it by: the member's name qualified by
    /// the structure that carries it, with each list element subscripted onto
    /// its collection by 1-based position.
    named: &'static str,
    /// The `PolicyTypeValues` member its documentation admits.
    admitted: &'static str,
    /// The resource type the policy targets, the same for both policy types so
    /// the only thing a row varies is the type.
    target: &'static str,
    /// A complete configuration for a policy of the given type and target,
    /// WITHOUT this member.
    base: fn(&str, &str) -> Value,
    /// The JSON pointer, inside the configuration, of the structure that carries
    /// the member.
    parent: &'static str,
    /// The value a request states for it.
    value: Value,
}

/// Every configuration member documented for one policy type only, each with a
/// value its own shape admits.
///
/// `Schedule$ArchiveRule` is not among them: it is "[Custom snapshot policies
/// that target volumes only]", so for the AMI type — which these rows drive on
/// an instance-targeting policy, the resource AMIs are created from — the
/// target-resource-type rule refuses it first, with its own wording
/// (`policy_configuration_validation.rs` pins that refusal).
fn type_restricted_members() -> Vec<TypeRestricted> {
    vec![
        TypeRestricted {
            case: "a creation rule naming its destination",
            member: "Location",
            named: "PolicyDetails.Schedules[1].CreateRule.Location",
            admitted: SNAPSHOT_POLICY_TYPE,
            target: INSTANCE_TARGET,
            base: one_schedule_details,
            parent: "/Schedules/0/CreateRule",
            value: json!(OUTPOST_LOCATION),
        },
        TypeRestricted {
            // The same member on a volume-targeting policy, at another entry of
            // the `LocationValues` catalog: the rule is about the policy TYPE,
            // whatever the policy targets.
            case: "a creation rule naming its destination, on a volume-targeting policy",
            member: "Location",
            named: "PolicyDetails.Schedules[1].CreateRule.Location",
            admitted: SNAPSHOT_POLICY_TYPE,
            target: VOLUME_TARGET,
            base: one_schedule_details,
            parent: "/Schedules/0/CreateRule",
            value: json!(LOCAL_ZONE_LOCATION),
        },
        TypeRestricted {
            // In the form the documentation names for VSS backups: "If you are
            // automating VSS Backups" the handler is `AWS_VSS_BACKUP` and
            // `Stages` is omitted (`smithy_query(query="shape", shape="Script")`).
            case: "Scripts automating VSS backups on the creation rule",
            member: "Scripts",
            named: "PolicyDetails.Schedules[1].CreateRule.Scripts",
            admitted: SNAPSHOT_POLICY_TYPE,
            target: INSTANCE_TARGET,
            base: one_schedule_details,
            parent: "/Schedules/0/CreateRule",
            value: json!([{"ExecutionHandler": "AWS_VSS_BACKUP"}]),
        },
        TypeRestricted {
            // The other documented form of the same member, on a LATER element
            // of `Schedules`: the rule is judged on every schedule, and the
            // refusal names the element that states it.
            case: "Scripts running a custom SSM document, on the second schedule",
            member: "Scripts",
            named: "PolicyDetails.Schedules[2].CreateRule.Scripts",
            admitted: SNAPSHOT_POLICY_TYPE,
            target: INSTANCE_TARGET,
            base: two_schedule_details,
            parent: "/Schedules/1/CreateRule",
            value: json!([{
                "Stages": ["PRE", "POST"],
                "ExecutionHandlerService": "AWS_SYSTEMS_MANAGER",
                "ExecutionHandler": "AWSEC2-CreateVssSnapshot",
                "ExecuteOperationOnScriptFailure": true,
                "ExecutionTimeout": 120,
                "MaximumRetryCount": 3,
            }]),
        },
        TypeRestricted {
            case: "a count-based FastRestoreRule on the schedule",
            member: "FastRestoreRule",
            named: "PolicyDetails.Schedules[1].FastRestoreRule",
            admitted: SNAPSHOT_POLICY_TYPE,
            target: INSTANCE_TARGET,
            base: one_schedule_details,
            parent: "/Schedules/0",
            value: json!({"Count": 1, "AvailabilityZones": ["us-west-2a"]}),
        },
        TypeRestricted {
            case: "a ShareRule on the schedule",
            member: "ShareRules",
            named: "PolicyDetails.Schedules[1].ShareRules",
            admitted: SNAPSHOT_POLICY_TYPE,
            target: INSTANCE_TARGET,
            base: one_schedule_details,
            parent: "/Schedules/0",
            value: json!([{"TargetAccounts": ["111122223333"]}]),
        },
        TypeRestricted {
            // A member of the cross-Region copy rule nested in a schedule, named
            // through both collections it is reached by.
            case: "a cross-Region copy rule naming its snapshot copy Target",
            member: "Target",
            named: "PolicyDetails.Schedules[1].CrossRegionCopyRules[1].Target",
            admitted: SNAPSHOT_POLICY_TYPE,
            target: INSTANCE_TARGET,
            base: copy_rule_details,
            parent: "/Schedules/0/CrossRegionCopyRules/0",
            value: json!(OTHER_REGION),
        },
        TypeRestricted {
            case: "Parameters excluding the boot volume",
            member: "ExcludeBootVolume",
            named: "PolicyDetails.Parameters.ExcludeBootVolume",
            admitted: SNAPSHOT_POLICY_TYPE,
            target: INSTANCE_TARGET,
            base: parameter_details,
            parent: "/Parameters",
            value: json!(true),
        },
        TypeRestricted {
            case: "Parameters excluding tagged data volumes",
            member: "ExcludeDataVolumeTags",
            named: "PolicyDetails.Parameters.ExcludeDataVolumeTags",
            admitted: SNAPSHOT_POLICY_TYPE,
            target: INSTANCE_TARGET,
            base: parameter_details,
            parent: "/Parameters",
            value: json!([{"Key": "data", "Value": "exclude"}]),
        },
        TypeRestricted {
            // The members restricted to the OTHER type, so the rule is exercised
            // in both directions. A count-based schedule deprecates by Count.
            case: "a DeprecateRule on the schedule",
            member: "DeprecateRule",
            named: "PolicyDetails.Schedules[1].DeprecateRule",
            admitted: IMAGE_POLICY_TYPE,
            target: INSTANCE_TARGET,
            base: one_schedule_details,
            parent: "/Schedules/0",
            value: json!({"Count": 1}),
        },
        TypeRestricted {
            // The same member name declared by ANOTHER structure: the parameter
            // name is what tells the two occurrences apart.
            case: "a DeprecateRule on the cross-Region copy rule",
            member: "DeprecateRule",
            named: "PolicyDetails.Schedules[1].CrossRegionCopyRules[1].DeprecateRule",
            admitted: IMAGE_POLICY_TYPE,
            target: INSTANCE_TARGET,
            base: copy_rule_details,
            parent: "/Schedules/0/CrossRegionCopyRules/0",
            value: json!({"Interval": 1, "IntervalUnit": "DAYS"}),
        },
        TypeRestricted {
            case: "Parameters leaving targeted instances running",
            member: "NoReboot",
            named: "PolicyDetails.Parameters.NoReboot",
            admitted: IMAGE_POLICY_TYPE,
            target: INSTANCE_TARGET,
            base: parameter_details,
            parent: "/Parameters",
            value: json!(true),
        },
    ]
}

/// RULE, create path — a member the documentation admits for one policy type
/// only is refused by a create for a policy of the other type, naming the type
/// and the member, and is accepted and reported back by a policy of the type
/// that admits it.
#[tokio::test]
async fn a_create_refuses_a_member_the_policy_type_does_not_admit() {
    let router = emulator();
    for row in type_restricted_members() {
        for policy_type in CUSTOM_POLICY_TYPES {
            let case = format!("{} on a {policy_type} policy", row.case);
            let case = case.as_str();
            let details = stating(
                (row.base)(policy_type, row.target),
                row.parent,
                row.member,
                &row.value,
            );
            let before = policy_count(&router).await;
            let answer = create(&router, "policy type members", &details).await;

            if policy_type == row.admitted {
                assert_eq!(
                    answer.status, 200,
                    "case {case:?}: expected HTTP 200, got {} with {:?}",
                    answer.status, answer.body
                );
                let pointer = format!("{}/{}", row.parent, row.member);
                let stored = read_details(&router, case, &answer.policy_id()).await;
                assert_eq!(
                    at(&stored, &pointer),
                    row.value,
                    "case {case:?}: expected {pointer} to report {:?}, got {:?}",
                    row.value,
                    at(&stored, &pointer)
                );
                assert_eq!(
                    policy_count(&router).await,
                    before + 1,
                    "case {case:?}: an accepted create must store its policy"
                );
            } else {
                assert_refused_for_policy_type(case, &answer, policy_type, &[row.named]);
                assert_eq!(
                    policy_count(&router).await,
                    before,
                    "case {case:?}: a refused create must leave no policy behind"
                );
            }
        }
    }
}

/// RULE, update path — the same for a replacement configuration: the member is
/// refused for the type the addressed policy manages, which the update cannot
/// change, and the stored configuration is left exactly as it was.
#[tokio::test]
async fn an_update_refuses_a_member_the_policy_type_does_not_admit() {
    let router = emulator();
    for row in type_restricted_members() {
        for policy_type in CUSTOM_POLICY_TYPES {
            let case = format!("{} on a {policy_type} policy, updated", row.case);
            let case = case.as_str();
            let base = (row.base)(policy_type, row.target);
            let created = create(&router, "policy type members on update", &base).await;
            assert_eq!(
                created.status, 200,
                "case {case:?}: expected HTTP 200 from CreateLifecyclePolicy, got {} with {:?}",
                created.status, created.body
            );
            let id = created.policy_id();
            let stored_before = read_details(&router, case, &id).await;

            let replacement = stating(base, row.parent, row.member, &row.value);
            let answer = update(&router, &id, &replacement).await;
            let pointer = format!("{}/{}", row.parent, row.member);

            if policy_type == row.admitted {
                assert_eq!(
                    answer.status, 200,
                    "case {case:?}: expected HTTP 200, got {} with {:?}",
                    answer.status, answer.body
                );
                let stored = read_details(&router, case, &id).await;
                assert_eq!(
                    at(&stored, &pointer),
                    row.value,
                    "case {case:?}: expected {pointer} to report {:?}, got {:?}",
                    row.value,
                    at(&stored, &pointer)
                );
            } else {
                assert_refused_for_policy_type(case, &answer, policy_type, &[row.named]);
                let stored = read_details(&router, case, &id).await;
                assert_eq!(
                    stored, stored_before,
                    "case {case:?}: a refused update must leave the stored configuration \
                     unchanged, it became {stored:?}"
                );
                assert_eq!(
                    at(&stored, &pointer),
                    Value::Null,
                    "case {case:?}: no read may report {pointer}, got {:?}",
                    at(&stored, &pointer)
                );
            }
        }
    }
}

/// The refusal names EVERY place the request states a member the policy's type
/// does not admit, in the order the configuration declares them.
#[tokio::test]
async fn the_refusal_names_every_member_the_policy_type_does_not_admit() {
    let router = emulator();

    // Every snapshot-only member at once on an AMI policy: the structures that
    // carry one, named in the order `PolicyDetails` declares them (`Schedules`
    // before `Parameters`) and each shape declares its own — the `CreateRule`'s
    // members, then the schedule's own rules, then the two `Parameters` ones.
    let case = "an AMI policy stating every snapshot-only member";
    let mut schedule = good_schedule("daily");
    schedule["CreateRule"]["Location"] = json!(OUTPOST_LOCATION);
    schedule["CreateRule"]["Scripts"] = json!([{"ExecutionHandler": "AWS_VSS_BACKUP"}]);
    schedule["FastRestoreRule"] = json!({"Count": 1, "AvailabilityZones": ["us-west-2a"]});
    schedule["CrossRegionCopyRules"] = json!([{"Target": OTHER_REGION, "Encrypted": false}]);
    schedule["ShareRules"] = json!([{"TargetAccounts": ["111122223333"]}]);
    let mut details = details_for(IMAGE_POLICY_TYPE, INSTANCE_TARGET, json!([schedule]));
    details["Parameters"] = json!({
        "ExcludeBootVolume": true,
        "ExcludeDataVolumeTags": [{"Key": "data", "Value": "exclude"}],
    });
    let before = policy_count(&router).await;
    let answer = create(&router, "every snapshot-only member", &details).await;
    assert_refused_for_policy_type(
        case,
        &answer,
        IMAGE_POLICY_TYPE,
        &[
            "PolicyDetails.Schedules[1].CreateRule.Location",
            "PolicyDetails.Schedules[1].CreateRule.Scripts",
            "PolicyDetails.Schedules[1].FastRestoreRule",
            "PolicyDetails.Schedules[1].CrossRegionCopyRules[1].Target",
            "PolicyDetails.Schedules[1].ShareRules",
            "PolicyDetails.Parameters.ExcludeBootVolume",
            "PolicyDetails.Parameters.ExcludeDataVolumeTags",
        ],
    );
    assert_eq!(
        policy_count(&router).await,
        before,
        "case {case:?}: a refused create must leave no policy behind"
    );

    // And every AMI-only member at once on a snapshot policy. The same member
    // name stated on two schedules and on a copy rule is a parameter to correct
    // in each of those places, so each is named by its own path.
    let case = "a snapshot policy stating every AMI-only member";
    let mut first = good_schedule("daily");
    first["DeprecateRule"] = json!({"Count": 1});
    let mut second = good_schedule("weekly");
    second["CrossRegionCopyRules"] =
        json!([{"Target": OTHER_REGION, "Encrypted": false, "DeprecateRule": {"Interval": 1, "IntervalUnit": "DAYS"}}]);
    let mut details = details_for(
        SNAPSHOT_POLICY_TYPE,
        INSTANCE_TARGET,
        json!([first, second]),
    );
    details["Parameters"] = json!({"NoReboot": true});
    let before = policy_count(&router).await;
    let answer = create(&router, "every AMI-only member", &details).await;
    assert_refused_for_policy_type(
        case,
        &answer,
        SNAPSHOT_POLICY_TYPE,
        &[
            "PolicyDetails.Schedules[1].DeprecateRule",
            "PolicyDetails.Schedules[2].CrossRegionCopyRules[1].DeprecateRule",
            "PolicyDetails.Parameters.NoReboot",
        ],
    );
    assert_eq!(
        policy_count(&router).await,
        before,
        "case {case:?}: a refused create must leave no policy behind"
    );
}

/// RULE, the event-based direction — the members documented for custom snapshot
/// and AMI policies are refused for an event-based policy, which is configured
/// from an `EventSource` and `Actions` instead, and the members nested inside a
/// refused container are not named again.
#[tokio::test]
async fn an_event_based_policy_refuses_the_snapshot_and_ami_members() {
    let router = emulator();

    // The event-based configuration on its own is accepted, so the rows below
    // refuse the members rather than the kind of policy.
    let case = "an event-based policy configured from its own members";
    let accepted = create(&router, "event based policy", &event_based_details()).await;
    assert_eq!(
        accepted.status, 200,
        "case {case:?}: expected HTTP 200, got {} with {:?}",
        accepted.status, accepted.body
    );
    let stored = read_details(&router, case, &accepted.policy_id()).await;
    assert_eq!(
        at(&stored, "/PolicyType"),
        json!(EVENT_BASED_POLICY_TYPE),
        "case {case:?}: the stored configuration must report its type, got {stored:?}"
    );

    // The same configuration plus every member a custom snapshot or AMI policy
    // is configured from. The schedule it carries states an AMI-only
    // `DeprecateRule` and a snapshot-only `ShareRules`, and the `Parameters` an
    // AMI-only `NoReboot`: the refusal names the containers alone, since those
    // are the parameters the caller has to remove.
    let case = "an event-based policy stating the snapshot and AMI members";
    let mut schedule = good_schedule("daily");
    schedule["DeprecateRule"] = json!({"Count": 1});
    schedule["ShareRules"] = json!([{"TargetAccounts": ["111122223333"]}]);
    let mut details = event_based_details();
    details["ResourceTypes"] = json!([VOLUME_TARGET]);
    details["ResourceLocations"] = json!(["CLOUD"]);
    details["TargetTags"] = json!([{"Key": "backup", "Value": "daily"}]);
    details["Schedules"] = json!([schedule]);
    details["Parameters"] = json!({"NoReboot": true});
    let before = policy_count(&router).await;
    let answer = create(&router, "event based with custom members", &details).await;
    assert_refused_for_policy_type(
        case,
        &answer,
        EVENT_BASED_POLICY_TYPE,
        &[
            "PolicyDetails.ResourceTypes",
            "PolicyDetails.ResourceLocations",
            "PolicyDetails.TargetTags",
            "PolicyDetails.Schedules",
            "PolicyDetails.Parameters",
        ],
    );
    assert_eq!(
        policy_count(&router).await,
        before,
        "case {case:?}: a refused create must leave no policy behind"
    );
}

/// RULE, the mirror image — the `[Event-based policies only]` members are
/// refused for a policy of either snapshot or AMI type, on the create and on an
/// update that replaces an accepted configuration.
#[tokio::test]
async fn a_snapshot_or_ami_policy_refuses_the_event_based_members() {
    let router = emulator();
    let event_based = event_based_details();

    for policy_type in CUSTOM_POLICY_TYPES {
        let case = format!("a {policy_type} policy stating the event-based members");
        let case = case.as_str();
        let base = one_schedule_details(policy_type, INSTANCE_TARGET);
        let mut details = base.clone();
        details["EventSource"] = event_based["EventSource"].clone();
        details["Actions"] = event_based["Actions"].clone();

        let before = policy_count(&router).await;
        let answer = create(&router, "custom policy with event members", &details).await;
        assert_refused_for_policy_type(
            case,
            &answer,
            policy_type,
            &["PolicyDetails.EventSource", "PolicyDetails.Actions"],
        );
        assert_eq!(
            policy_count(&router).await,
            before,
            "case {case:?}: a refused create must leave no policy behind"
        );

        // And on the update path, against the type the stored policy manages.
        let created = create(&router, "custom policy updated with event members", &base).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected HTTP 200 from CreateLifecyclePolicy, got {} with {:?}",
            created.status, created.body
        );
        let id = created.policy_id();
        let stored_before = read_details(&router, case, &id).await;
        let refused = update(&router, &id, &details).await;
        assert_refused_for_policy_type(
            case,
            &refused,
            policy_type,
            &["PolicyDetails.EventSource", "PolicyDetails.Actions"],
        );
        let stored = read_details(&router, case, &id).await;
        assert_eq!(
            stored, stored_before,
            "case {case:?}: a refused update must leave the stored configuration unchanged, \
             it became {stored:?}"
        );
    }
}
