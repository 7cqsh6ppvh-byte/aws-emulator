// SPDX-License-Identifier: CC0-1.0

//! Where a schedule that copies its snapshots across Regions may create them,
//! end to end over HTTP.
//!
//! The rule under test: a schedule may specify cross-Region copy rules only when
//! it creates its snapshots IN a Region, and a create or an update stating copy
//! rules beside any other creation destination is refused with
//! `InvalidRequestException` (HTTP 400, `Code` `InvalidParameter`) before
//! anything is stored or changed.
//!
//! The sentence is `Schedule$CrossRegionCopyRules`'s note
//! (`smithy_query(query="doc", shape="Schedule",
//! member="CrossRegionCopyRules")`): "You can't specify cross-Region copy rules
//! for policies that create snapshots on an Outpost or in a Local Zone. If the
//! policy creates snapshots in a Region, then snapshots can be copied to up to
//! three Regions or Outposts." Nothing in the model expresses it — it relates
//! `CreateRule$Location` to the list beside it — and the permission its second
//! sentence grants is what the rows are read against: the in-Region destination
//! `CLOUD` may copy, every other destination may not.
//!
//! The table spans the class rather than the configuration an issue cited:
//!
//! * every `LocationValues` member as the destination — `CLOUD`, `LOCAL_ZONE`
//!   and `OUTPOST_LOCAL` (`smithy_query(query="shape",
//!   shape="LocationValues")`) — beside a schedule that states no destination at
//!   all, which asks for the member's documented default (`CLOUD`);
//! * every shape of the copy-rule list: absent, empty, one rule copying to a
//!   Region, one copying to an Outpost, the three the member's
//!   `@length(min: 0, max: 3)` admits, and one stating its destination in
//!   `TargetRegion` instead of `Target`
//!   (`smithy_query(query="shape", shape="CrossRegionCopyRule")`);
//! * each row through both write paths (the create and the update, which run the
//!   one rule), as the only schedule of its policy and as a later element of
//!   `Schedules` (`@length(min: 1, max: 4)`);
//! * schedules of ONE policy that create in different destinations, since the
//!   sentence relates a schedule's own two members;
//! * a policy whose type may not state a destination at all, which is refused
//!   for that member rather than for this sentence.
//!
//! Every refusal is checked to have stored and changed nothing, and every
//! accepted configuration is read back through `GetLifecyclePolicy`.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_dlm_dlm_20180112::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region these requests are signed for.
const REGION: &str = "us-east-1";

/// The modelled client error this service answers for a refused parameter, its
/// `@httpError` status and its `Code`.
const INVALID_REQUEST_EXCEPTION: &str = "InvalidRequestException";
const INVALID_REQUEST_STATUS: u16 = 400;
const INVALID_PARAMETER_CODE: &str = "InvalidParameter";

/// Every `LocationValues` member, from `smithy_query(query="shape",
/// shape="LocationValues")`, each paired with the `ResourceLocationValues`
/// member that names the same place (`smithy_query(query="shape",
/// shape="ResourceLocationValues")`), so a row's policy says its resources live
/// where its schedule creates their snapshots.
const LOCATIONS: [(&str, &str); 3] = [
    ("CLOUD", "CLOUD"),
    ("LOCAL_ZONE", "LOCAL_ZONE"),
    ("OUTPOST_LOCAL", "OUTPOST"),
];

/// The destination `CreateRule$Location` documents for a schedule that states
/// none — "Default: `CLOUD`" — and the one the second sentence of the note
/// allows to copy: "If the policy creates snapshots in a Region, then snapshots
/// can be copied to up to three Regions or Outposts."
const IN_REGION_LOCATION: &str = "CLOUD";

/// The fixed text of the refusal, which is the sentence that rules the
/// combination out.
const REFUSAL_SENTENCE: &str = "You can't specify cross-Region copy rules for policies that \
                                create snapshots on an Outpost or in a Local Zone.";

/// The name the schedule under test carries, so a refusal can be seen to blame
/// it and not another schedule of the same policy.
const SUBJECT_SCHEDULE: &str = "under-test";

/// The name the schedule beside it carries.
const OTHER_SCHEDULE: &str = "beside-it";

/// A destination Region for a copy rule, matching `Target`'s
/// `^[\w:\-\/\*]+$` and `TargetRegion`'s `^([a-z]+-){2,3}\d$`.
const OTHER_REGION: &str = "us-west-2";

/// Two more destination Regions, so a row can state the three copy rules
/// `Schedule$CrossRegionCopyRules` admits (`@length(min: 0, max: 3)`).
const MORE_REGIONS: [&str; 2] = ["eu-west-1", "ap-southeast-2"];

/// A destination Outpost for a copy rule: `Target` is "the target Region or the
/// Amazon Resource Name (ARN) of the target Outpost for the snapshot copies"
/// (`smithy_query(query="doc", shape="CrossRegionCopyRule", member="Target")`),
/// and the note allows copies "to up to three Regions or Outposts".
const OUTPOST_TARGET: &str = "arn:aws:outposts:us-west-2:123456789012:outpost/op-0123456789abcdef";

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

async fn create(router: &MultiServiceRouter, description: &str, details: Value) -> Answer {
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
    let request = json!({
        "ExecutionRoleArn": role_arn(),
        "Description": spelled,
        "State": "ENABLED",
        "PolicyDetails": details,
    });
    call(router, "POST", "/policies", Some(request)).await
}

async fn get(router: &MultiServiceRouter, id: &str) -> Answer {
    call(router, "GET", &format!("/policies/{id}"), None).await
}

async fn update(router: &MultiServiceRouter, id: &str, details: Value) -> Answer {
    call(
        router,
        "PATCH",
        &format!("/policies/{id}"),
        Some(json!({"PolicyDetails": details})),
    )
    .await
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

/// True when `stored` carries everything `stated` states: every member of an
/// object and every element of a list, compared the same way. Members the
/// service MATERIALIZES on top of what a request stated (a schedule's
/// `CopyTags`, the zero interval of a count-based retention rule, a copy rule's
/// `CopyTags`) are left out of the comparison, since this file is about where a
/// schedule may copy from and not about what is stamped.
fn carries(stored: &Value, stated: &Value) -> bool {
    match (stored, stated) {
        (Value::Object(stored), Value::Object(stated)) => stated
            .iter()
            .all(|(member, value)| stored.get(member).is_some_and(|held| carries(held, value))),
        (Value::Array(stored), Value::Array(stated)) => {
            stored.len() == stated.len()
                && stored
                    .iter()
                    .zip(stated)
                    .all(|(held, value)| carries(held, value))
        }
        (held, value) => held == value,
    }
}

/// A complete custom EBS snapshot policy configuration carrying `schedules`.
/// `CreateRule$Location` and `CrossRegionCopyRule$Target` are both "[Custom
/// snapshot policies only]" (`smithy_query(query="shape", shape="CreateRule")`
/// and `smithy_query(query="shape", shape="CrossRegionCopyRule")`), so every row
/// configures a snapshot policy. `resource_location` says where the targeted
/// resources live, which is where their snapshots are created.
fn snapshot_details(resource_location: Option<&str>, schedules: Vec<Value>) -> Value {
    let mut details = json!({
        "PolicyType": "EBS_SNAPSHOT_MANAGEMENT",
        "ResourceTypes": ["VOLUME"],
        "TargetTags": [{"Key": "backup", "Value": "daily"}],
        "Schedules": schedules,
    });
    if let Some(location) = resource_location {
        details["ResourceLocations"] = json!([location]);
    }
    details
}

/// One schedule: a daily creation rule creating snapshots in `location` (stated
/// only when the row states one), count-based retention of one snapshot — the
/// floor a schedule carrying a copy rule retains at ("you must specify a
/// retention count of `1` or more", `smithy_query(query="doc",
/// shape="RetainRule")`) — and `copy_rules` when the row carries them.
fn schedule(name: &str, location: Option<&str>, copy_rules: Option<Value>) -> Value {
    let mut create_rule = json!({"Interval": 24, "IntervalUnit": "HOURS"});
    if let Some(location) = location {
        create_rule["Location"] = json!(location);
    }
    let mut schedule = json!({
        "Name": name,
        "CreateRule": create_rule,
        "RetainRule": {"Count": 2},
    });
    if let Some(copy_rules) = copy_rules {
        schedule["CrossRegionCopyRules"] = copy_rules;
    }
    schedule
}

/// A cross-Region copy rule to `target`, stated in the member `snapshot`
/// policies use. `Encrypted` is `@required`
/// (`smithy_query(query="shape", shape="CrossRegionCopyRule")`).
fn copy_to(target: &str) -> Value {
    json!({"Target": target, "Encrypted": false})
}

/// What the service owes one request.
#[derive(Debug, Clone)]
enum Owed {
    /// The schedule creates its snapshots in a Region, or specifies no copy
    /// rule, so the configuration is applied.
    Accepted,
    /// Refused, naming the destination the schedule stated.
    Refused { location: &'static str },
}

/// One row: the destination the schedule under test creates in, the copy rules
/// beside it, and what the service owes.
struct LocationCase {
    case: String,
    /// The `CreateRule$Location` the row states, or `None` for a schedule that
    /// states none and so asks for the documented default.
    location: Option<&'static str>,
    /// The `ResourceLocationValues` member the policy states, paired with the
    /// destination above.
    resource_location: Option<&'static str>,
    /// The `CrossRegionCopyRules` the row states, or `None` for a schedule that
    /// states the member nowhere.
    copy_rules: Option<Value>,
    owed: Owed,
}

/// Assert `answer` satisfies `owed`, where `blamed` is how the refusal must name
/// the schedule at fault.
fn assert_owed(case: &str, answer: &Answer, owed: &Owed, blamed: &str) {
    match owed {
        Owed::Accepted => assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        ),
        Owed::Refused { location } => {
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
            let message = answer.message();
            for named in [
                "CreateRule.Location".to_string(),
                format!("{{{blamed}}}"),
                (*location).to_string(),
                REFUSAL_SENTENCE.to_string(),
            ] {
                assert!(
                    message.contains(&named),
                    "case {case:?}: the refusal must name {named:?}, got {message:?}"
                );
            }
            // The rule relates two members of a structure nested inside one
            // request parameter, not two of the request's own parameters, so
            // neither structured parameter list is filled in.
            for list in ["RequiredParameters", "MutuallyExclusiveParameters"] {
                let reported = at(&answer.body, &format!("/{list}"));
                assert_eq!(
                    reported,
                    Value::Null,
                    "case {case:?}: {list} must be absent, got {reported:?}"
                );
            }
        }
    }
}

/// A policy holding a configuration the service accepts, for the update rows to
/// patch.
async fn subject(router: &MultiServiceRouter) -> String {
    let created = create(
        router,
        "copy location subject",
        snapshot_details(None, vec![schedule(OTHER_SCHEDULE, None, None)]),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "the subject policy must be created, got {} with {:?}",
        created.status, created.body
    );
    created.policy_id()
}

/// Run every row against the create (as the only schedule and as the second of
/// two) and against the update, asserting a refused request stores and changes
/// nothing and an accepted one is read back carrying what it stated.
async fn assert_location_cases(rows: Vec<LocationCase>) {
    let router = emulator();
    let subject_id = subject(&router).await;
    let restored = snapshot_details(None, vec![schedule(OTHER_SCHEDULE, None, None)]);

    for row in rows {
        for position in [1usize, 2] {
            let subject_schedule =
                schedule(SUBJECT_SCHEDULE, row.location, row.copy_rules.clone());
            let mut schedules = Vec::new();
            if position == 2 {
                // The schedule beside it creates in the same destination and
                // copies nothing, so it never trips the rule itself.
                schedules.push(schedule(OTHER_SCHEDULE, row.location, None));
            }
            schedules.push(subject_schedule.clone());
            let details = snapshot_details(row.resource_location, schedules);

            let case = format!("{} (as schedule {position} of a create)", row.case);
            let before = policy_count(&router).await;
            let answer = create(&router, &case, details.clone()).await;
            assert_owed(&case, &answer, &row.owed, SUBJECT_SCHEDULE);
            match row.owed {
                Owed::Accepted => {
                    assert_eq!(
                        policy_count(&router).await,
                        before + 1,
                        "case {case:?}: an accepted create must store its policy"
                    );
                    let stored = at(
                        get(&router, &answer.policy_id()).await.policy(),
                        &format!("/PolicyDetails/Schedules/{}", position - 1),
                    );
                    assert!(
                        carries(&stored, &subject_schedule),
                        "case {case:?}: the stored schedule must carry what it stated \
                         ({subject_schedule:?}), got {stored:?}"
                    );
                }
                Owed::Refused { .. } => assert_eq!(
                    policy_count(&router).await,
                    before,
                    "case {case:?}: a refused create must store no policy"
                ),
            }

            // The update runs the same rule, so it owes the same answer, and a
            // refused one leaves the stored configuration exactly as it was.
            let stored_before = at(get(&router, &subject_id).await.policy(), "/PolicyDetails");
            let case = format!("{} (as schedule {position} of an update)", row.case);
            let answer = update(&router, &subject_id, details).await;
            assert_owed(&case, &answer, &row.owed, SUBJECT_SCHEDULE);
            let read = at(get(&router, &subject_id).await.policy(), "/PolicyDetails");
            match row.owed {
                Owed::Accepted => {
                    let stored = at(&read, &format!("/Schedules/{}", position - 1));
                    assert!(
                        carries(&stored, &subject_schedule),
                        "case {case:?}: an accepted update must store what it stated \
                         ({subject_schedule:?}), got {stored:?}"
                    );
                    // Leave the subject holding the accepted configuration
                    // again, so the next row compares against a known state.
                    let answer = update(&router, &subject_id, restored.clone()).await;
                    assert_eq!(
                        answer.status, 200,
                        "case {case:?}: the subject policy must be restored, got {} with {:?}",
                        answer.status, answer.body
                    );
                }
                Owed::Refused { .. } => assert_eq!(
                    read, stored_before,
                    "case {case:?}: a refused update must leave the stored configuration alone"
                ),
            }
        }
    }
}

/// Every shape of `CrossRegionCopyRules` a row drives, with whether it SPECIFIES
/// a cross-Region copy rule at all: the member absent, the empty list the
/// member's `@length(min: 0, max: 3)` admits, one rule copying to a Region, one
/// copying to an Outpost, the three rules the ceiling admits, and one stating
/// its destination in `TargetRegion`, the member "for snapshot policies created
/// before the Target parameter was introduced"
/// (`smithy_query(query="doc", shape="CrossRegionCopyRule",
/// member="TargetRegion")`).
fn copy_rule_shapes() -> Vec<(&'static str, Option<Value>, bool)> {
    let three: Vec<Value> = std::iter::once(OTHER_REGION)
        .chain(MORE_REGIONS)
        .map(copy_to)
        .collect();
    vec![
        ("no CrossRegionCopyRules member", None, false),
        ("an empty CrossRegionCopyRules list", Some(json!([])), false),
        (
            "one copy rule to a Region",
            Some(json!([copy_to(OTHER_REGION)])),
            true,
        ),
        (
            "one copy rule to an Outpost",
            Some(json!([copy_to(OUTPOST_TARGET)])),
            true,
        ),
        ("three copy rules", Some(Value::Array(three)), true),
        (
            "one copy rule stating TargetRegion",
            Some(json!([{"TargetRegion": OTHER_REGION, "Encrypted": false}])),
            true,
        ),
    ]
}

/// RULE: a schedule that creates its snapshots anywhere but in a Region may
/// specify no cross-Region copy rule, and one that creates them in a Region —
/// whether it says so or leaves the member at its documented default — may
/// specify up to three.
///
/// Every `LocationValues` member is driven against every shape of the copy-rule
/// list, through both write paths and at two positions of `Schedules`.
#[tokio::test]
async fn copy_rules_are_admitted_by_the_creation_destination() {
    let mut rows = Vec::new();
    for (location, resource_location) in LOCATIONS {
        for (shape, copy_rules, copies) in copy_rule_shapes() {
            rows.push(LocationCase {
                case: format!("a schedule creating in {location} with {shape}"),
                location: Some(location),
                resource_location: Some(resource_location),
                copy_rules,
                owed: if copies && location != IN_REGION_LOCATION {
                    Owed::Refused { location }
                } else {
                    Owed::Accepted
                },
            });
        }
    }
    assert_location_cases(rows).await;
}

/// RULE, for a schedule that states no destination: it asks for
/// `CreateRule$Location`'s documented default, `CLOUD`, so it creates in a
/// Region and may copy — which is also what makes the configuration a read of
/// such a policy reports (the materialized `CLOUD`) one the update accepts back.
#[tokio::test]
async fn a_schedule_stating_no_destination_may_copy() {
    let rows = copy_rule_shapes()
        .into_iter()
        .map(|(shape, copy_rules, _)| LocationCase {
            case: format!("a schedule stating no Location with {shape}"),
            location: None,
            resource_location: None,
            copy_rules,
            owed: Owed::Accepted,
        })
        .collect();
    assert_location_cases(rows).await;
}

/// RULE, per schedule: the destination judged is the one of the SAME schedule as
/// the copy rules, so one policy may hold a schedule creating outside a Region
/// beside a schedule that creates in a Region and copies — and the refusal names
/// whichever schedule carries both.
#[tokio::test]
async fn the_destination_is_judged_per_schedule() {
    let router = emulator();

    for (location, resource_location) in LOCATIONS {
        if location == IN_REGION_LOCATION {
            continue;
        }

        // The schedule that creates outside a Region copies nothing, and the one
        // that creates in a Region carries the copy rules: accepted, and read
        // back carrying both schedules.
        let case = format!("{location} without copy rules beside an in-Region schedule that copies");
        let details = snapshot_details(
            Some(resource_location),
            vec![
                schedule(OTHER_SCHEDULE, Some(location), None),
                schedule(
                    SUBJECT_SCHEDULE,
                    Some(IN_REGION_LOCATION),
                    Some(json!([copy_to(OTHER_REGION)])),
                ),
            ],
        );
        let answer = create(&router, &case, details.clone()).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        let stored = at(get(&router, &answer.policy_id()).await.policy(), "/PolicyDetails");
        assert!(
            carries(&at(&stored, "/Schedules"), &details["Schedules"]),
            "case {case:?}: both schedules must be stored as stated, got {:?}",
            at(&stored, "/Schedules")
        );

        // The two members swapped round: now the schedule creating outside a
        // Region is the one that copies, and it is the one the refusal blames.
        let case = format!("an in-Region schedule beside {location} with copy rules");
        let details = snapshot_details(
            Some(resource_location),
            vec![
                schedule(OTHER_SCHEDULE, Some(IN_REGION_LOCATION), None),
                schedule(
                    SUBJECT_SCHEDULE,
                    Some(location),
                    Some(json!([copy_to(OTHER_REGION)])),
                ),
            ],
        );
        let before = policy_count(&router).await;
        let answer = create(&router, &case, details).await;
        assert_owed(
            &case,
            &answer,
            &Owed::Refused { location },
            SUBJECT_SCHEDULE,
        );
        assert!(
            !answer.message().contains(&format!("{{{OTHER_SCHEDULE}}}")),
            "case {case:?}: the refusal must blame only the schedule that carries both, got {:?}",
            answer.message()
        );
        assert_eq!(
            policy_count(&router).await,
            before,
            "case {case:?}: a refused create must store no policy"
        );
    }
}

/// A policy whose type may not state a creation destination AT ALL is refused
/// for that member — the parameter the caller has to remove — and not for this
/// sentence: `CreateRule$Location` is "[Custom snapshot policies only]"
/// (`smithy_query(query="doc", shape="CreateRule", member="Location")`), so an
/// AMI policy has no creation destination for the sentence to be asked about.
#[tokio::test]
async fn an_ami_policy_is_refused_for_the_member_it_may_not_state() {
    let router = emulator();

    for (location, _) in LOCATIONS {
        let case = format!("an AMI policy whose schedule states Location {location}");
        let details = json!({
            "PolicyType": "IMAGE_MANAGEMENT",
            "ResourceTypes": ["INSTANCE"],
            "TargetTags": [{"Key": "backup", "Value": "daily"}],
            "Schedules": [schedule(
                SUBJECT_SCHEDULE,
                Some(location),
                Some(json!([{"TargetRegion": OTHER_REGION, "Encrypted": false}])),
            )],
        });
        let before = policy_count(&router).await;
        let answer = create(&router, &case, details).await;
        assert_eq!(
            answer.status, INVALID_REQUEST_STATUS,
            "case {case:?}: expected HTTP {INVALID_REQUEST_STATUS}, got {} with {:?}",
            answer.status, answer.body
        );
        let message = answer.message();
        assert!(
            message.contains("Location"),
            "case {case:?}: the refusal must name the member the policy type does not admit, \
             got {message:?}"
        );
        assert!(
            !message.contains(REFUSAL_SENTENCE),
            "case {case:?}: a policy that may not state a destination is not refused for the \
             copy-rule sentence, got {message:?}"
        );
        assert_eq!(
            policy_count(&router).await,
            before,
            "case {case:?}: a refused create must store no policy"
        );
    }
}
