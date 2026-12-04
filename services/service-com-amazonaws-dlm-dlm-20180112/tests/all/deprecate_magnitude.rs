// SPDX-License-Identifier: CC0-1.0

//! How much an AMI deprecation rule may deprecate, end to end over HTTP.
//!
//! The rule under test: a deprecation rule deprecates no more than the retention
//! rule it deprecates WITHIN retains, and no more than the ceiling its own member
//! publishes. A create or an update stating a deprecation above either bound is
//! refused with `InvalidRequestException` (HTTP 400, `Code` `InvalidParameter`)
//! before anything is stored or changed; any other deprecation is accepted,
//! stored and read back.
//!
//! Each member that carries a deprecation magnitude states the bound on itself:
//!
//! * `DeprecateRule$Count` — "If the schedule has a count-based retention rule,
//!   this parameter specifies the number of oldest AMIs to deprecate. The count
//!   must be less than or equal to the schedule's retention count, and it can't
//!   be greater than 1000." (`smithy_query(query="doc", shape="DeprecateRule",
//!   member="Count")`).
//! * `DeprecateRule$Interval` — "If the schedule has an age-based retention rule,
//!   this parameter specifies the period after which to deprecate AMIs created by
//!   the schedule. The period must be less than or equal to the schedule's
//!   retention period, and it can't be greater than 10 years. This is equivalent
//!   to 120 months, 520 weeks, or 3650 days."
//!   (`smithy_query(query="doc", shape="DeprecateRule", member="Interval")`).
//! * `CrossRegionCopyDeprecateRule$Interval` — "The period after which to
//!   deprecate the cross-Region AMI copies. The period must be less than or equal
//!   to the cross-Region AMI copy retention period, and it can't be greater than
//!   10 years." (`smithy_query(query="doc", shape="CrossRegionCopyDeprecateRule",
//!   member="Interval")`).
//!
//! Neither bound is expressible in the model: the deprecation and the retention
//! are plain members of sibling structures, `DeprecateRule$Count` is
//! `@range(min: 1, max: 1000)` and both `Interval` members are `@range(min: 1)`,
//! so every value below reaches the service.
//!
//! The tables span the class rather than the two requests the issue cited: both
//! documented modes, every member of `RetentionIntervalUnitValues` on each side
//! of the comparison (so a deprecation and a retention stated in different units
//! are compared as spans of time), the bound and the value one past it, the
//! ceiling of the count's range, a schedule that states no retention for the
//! deprecation to be measured against, the schedule's own rule and a
//! cross-Region copy rule's, the first and a later element of
//! `CrossRegionCopyRules`, and both the create and the update.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_dlm_dlm_20180112::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region these requests are signed for.
const REGION: &str = "us-west-2";

/// The Regions a schedule's cross-Region copy rules target, none of them the one
/// the request is made in, one per element `Schedule$CrossRegionCopyRules` admits
/// (`@length(min: 0, max: 3)`). `CrossRegionCopyRule$TargetRegion` is the AMI
/// policy's member for the destination
/// (`smithy_query(query="shape", shape="CrossRegionCopyRule")`), and each value
/// satisfies its `@pattern(^([a-z]+-){2,3}\d$)`.
const COPY_TARGET_REGIONS: [&str; 3] = ["us-east-1", "eu-west-1", "ap-south-1"];

/// The modelled client error this service answers for a refused parameter, its
/// `@httpError` status and its `Code`.
const INVALID_REQUEST_EXCEPTION: &str = "InvalidRequestException";
const INVALID_REQUEST_STATUS: u16 = 400;
const INVALID_PARAMETER_CODE: &str = "InvalidParameter";

/// `IntervalUnitValues` offers `HOURS` alone
/// (`smithy_query(query="shape", shape="IntervalUnitValues")`).
const CREATE_INTERVAL_UNIT: &str = "HOURS";

/// The ceiling both deprecation `Interval` members publish, in years: "it can't
/// be greater than 10 years".
const DEPRECATE_MAX_YEARS: i64 = 10;

/// `StandardTierRetainRuleCount` is `@range(min: 0, max: 1000)` and
/// `DeprecateRule$Count` is `@range(min: 1, max: 1000)`, so 1000 is the ceiling
/// of both sides of the count comparison.
const COUNT_CEILING: i64 = 1000;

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

async fn create(router: &MultiServiceRouter, request: Value) -> Answer {
    call(router, "POST", "/policies", Some(request)).await
}

async fn get(router: &MultiServiceRouter, id: &str) -> Answer {
    call(router, "GET", &format!("/policies/{id}"), None).await
}

async fn update(router: &MultiServiceRouter, id: &str, request: Value) -> Answer {
    call(router, "PATCH", &format!("/policies/{id}"), Some(request)).await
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

/// A create request carrying `configuration` on top of the three members the
/// model marks `@required`. The description is spelled in the characters
/// `PolicyDescription`'s `@pattern(^[0-9A-Za-z _-]+$)` admits and clipped to its
/// `@length(max: 500)`, so a case name is never what is refused.
fn create_request(description: &str, configuration: Value) -> Value {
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
    json!({
        "ExecutionRoleArn": role_arn(),
        "Description": spelled,
        "State": "ENABLED",
        "PolicyDetails": configuration,
    })
}

/// A complete custom AMI policy configuration carrying `schedules`.
///
/// `Schedule$DeprecateRule` and `CrossRegionCopyRule$DeprecateRule` are both
/// `[Custom AMI policies only]` (`smithy_query(query="shape", shape="Schedule")`),
/// so every configuration under test is an AMI policy.
fn image_details(schedules: Vec<Value>) -> Value {
    json!({
        "PolicyType": "IMAGE_MANAGEMENT",
        "ResourceTypes": ["INSTANCE"],
        "TargetTags": [{"Key": "backup", "Value": "daily"}],
        "Schedules": schedules,
    })
}

/// The name every schedule under test carries, which a refusal must name.
const SCHEDULE_NAME: &str = "under-test";

/// The schedule the deprecation rules under test are carried by: the interval
/// form of the creation rule, `retain_rule` when the schedule states one, and
/// `members` on top.
fn schedule_with(retain_rule: Option<Value>, members: Value) -> Value {
    let mut schedule = json!({
        "Name": SCHEDULE_NAME,
        "CreateRule": {"Interval": 24, "IntervalUnit": CREATE_INTERVAL_UNIT},
    });
    if let Some(retain_rule) = retain_rule {
        schedule["RetainRule"] = retain_rule;
    }
    for (member, value) in members.as_object().expect("a schedule is a JSON object") {
        schedule[member] = value.clone();
    }
    schedule
}

/// A span of time stated as one of the `RetentionIntervalUnitValues` units
/// (`smithy_query(query="shape", shape="RetentionIntervalUnitValues")`: `DAYS`,
/// `WEEKS`, `MONTHS`, `YEARS`).
#[derive(Debug, Clone, Copy)]
struct Period {
    interval: i64,
    unit: &'static str,
}

impl Period {
    /// This span measured in twelfths of a day, the unit two periods stated in
    /// different units are comparable in.
    ///
    /// The conversion is the equivalence the members themselves publish — "10
    /// years ... equivalent to 120 months, 520 weeks, or 3650 days": a week is 7
    /// days, a year is 365 days, and a month is a twelfth of that year.
    fn measured(self) -> i64 {
        let day = 12;
        let year = 365 * day;
        let unit = match self.unit {
            "DAYS" => day,
            "WEEKS" => 7 * day,
            "MONTHS" => year / 12,
            "YEARS" => year,
            other => panic!("{other:?} is not a RetentionIntervalUnitValues member"),
        };
        self.interval * unit
    }

    /// The two members that state this span, as a rule states them.
    fn rule(self) -> Value {
        json!({"Interval": self.interval, "IntervalUnit": self.unit})
    }

    /// How a refusal reports this span.
    fn reported(self) -> String {
        format!("{} {}", self.interval, self.unit)
    }
}

/// A period of `interval` `unit`.
fn period(interval: i64, unit: &'static str) -> Period {
    Period { interval, unit }
}

/// What the service owes one deprecation: the member a refusal names and the two
/// magnitudes it reports, or nothing when the deprecation is accepted.
struct Refusal {
    member: String,
    deprecated: String,
    bound: String,
}

/// One deprecation under test: the retention it is measured against, the rule
/// stating it, and what the service owes it.
struct Case {
    case: String,
    /// The schedule's `RetainRule`, when it states one.
    retain_rule: Option<Value>,
    /// The `Schedule` members that carry the deprecation rule.
    members: Value,
    /// The JSON pointer, relative to the stored schedule, a read reports the
    /// deprecation magnitude at, and the magnitude it must report there.
    stored: (String, Value),
    owed: Option<Refusal>,
}

/// Every count-based deprecation around the bound its schedule's retention count
/// sets, plus the ceiling of the count's range and a schedule retaining nothing
/// that the deprecation can be measured against.
fn count_cases() -> Vec<Case> {
    let rows: Vec<(Option<i64>, i64)> = vec![
        (Some(2), 1),
        // At the bound: "less than or equal to" admits the equal count.
        (Some(2), 2),
        (Some(2), 3),
        // The request the issue reproduced: a schedule retaining 2 AMIs and
        // deprecating 1000 of them.
        (Some(2), COUNT_CEILING),
        (Some(1), 2),
        // Both sides at the ceiling of their ranges.
        (Some(COUNT_CEILING), COUNT_CEILING),
        // A schedule that states no retention states no bound for the
        // deprecation either.
        (None, 5),
    ];
    rows.into_iter()
        .map(|(retained, deprecated)| Case {
            case: match retained {
                Some(retained) => {
                    format!("a schedule retaining {retained} AMIs deprecating {deprecated}")
                }
                None => format!("a schedule retaining nothing deprecating {deprecated}"),
            },
            retain_rule: retained.map(|retained| json!({"Count": retained})),
            members: json!({"DeprecateRule": {"Count": deprecated}}),
            stored: ("/DeprecateRule/Count".to_string(), json!(deprecated)),
            owed: retained
                .filter(|retained| deprecated > *retained)
                .map(|retained| Refusal {
                    member: "DeprecateRule.Count".to_string(),
                    deprecated: deprecated.to_string(),
                    bound: retained.to_string(),
                }),
        })
        .collect()
}

/// Every age-based deprecation around the bound its schedule's retention period
/// sets, with the two sides stated in each unit the retention members offer, so
/// the comparison is of spans of time and not of member values.
fn period_cases() -> Vec<Case> {
    let rows: Vec<(Option<Period>, Period)> = vec![
        (Some(period(3, "DAYS")), period(1, "DAYS")),
        // At the bound.
        (Some(period(3, "DAYS")), period(3, "DAYS")),
        // The request the issue reproduced: retained for 3 days, deprecated
        // after 30.
        (Some(period(3, "DAYS")), period(30, "DAYS")),
        // A week is longer than the three days retained, in another unit.
        (Some(period(3, "DAYS")), period(1, "WEEKS")),
        (Some(period(1, "MONTHS")), period(30, "DAYS")),
        (Some(period(1, "MONTHS")), period(4, "WEEKS")),
        (Some(period(1, "MONTHS")), period(1, "MONTHS")),
        (Some(period(1, "MONTHS")), period(31, "DAYS")),
        (Some(period(1, "YEARS")), period(12, "MONTHS")),
        (Some(period(1, "YEARS")), period(52, "WEEKS")),
        (Some(period(1, "YEARS")), period(13, "MONTHS")),
        (Some(period(2, "WEEKS")), period(14, "DAYS")),
        (Some(period(2, "WEEKS")), period(15, "DAYS")),
        // At the ceiling of the deprecation period, within the retention.
        (
            Some(period(DEPRECATE_MAX_YEARS, "YEARS")),
            period(DEPRECATE_MAX_YEARS, "YEARS"),
        ),
        // A schedule that states no retention states no bound for the
        // deprecation either.
        (None, period(5, "DAYS")),
    ];
    rows.into_iter()
        .map(|(retained, deprecated)| Case {
            case: match retained {
                Some(retained) => format!(
                    "a schedule retaining for {} deprecating after {}",
                    retained.reported(),
                    deprecated.reported()
                ),
                None => format!(
                    "a schedule retaining nothing deprecating after {}",
                    deprecated.reported()
                ),
            },
            retain_rule: retained.map(Period::rule),
            members: json!({"DeprecateRule": deprecated.rule()}),
            stored: (
                "/DeprecateRule/Interval".to_string(),
                json!(deprecated.interval),
            ),
            owed: retained
                .filter(|retained| deprecated.measured() > retained.measured())
                .map(|retained| Refusal {
                    member: "DeprecateRule.Interval".to_string(),
                    deprecated: deprecated.reported(),
                    bound: retained.reported(),
                }),
        })
        .collect()
}

/// Every age-based deprecation of a cross-Region AMI copy around the bound that
/// copy's own retention period sets, at the first and at a later element of
/// `CrossRegionCopyRules`, and one copy rule that states no retention.
fn copy_rule_cases() -> Vec<Case> {
    let rows: Vec<(Option<Period>, Period, usize)> = vec![
        (Some(period(3, "DAYS")), period(1, "DAYS"), 0),
        (Some(period(3, "DAYS")), period(3, "DAYS"), 0),
        // The request the issue reproduced: a copy kept 3 days, deprecated
        // after 30.
        (Some(period(3, "DAYS")), period(30, "DAYS"), 0),
        (Some(period(1, "MONTHS")), period(5, "WEEKS"), 0),
        (Some(period(2, "YEARS")), period(24, "MONTHS"), 0),
        // The same pair carried by the THIRD copy rule
        // (`@length(min: 0, max: 3)`), which is the element a refusal must name.
        (Some(period(3, "DAYS")), period(30, "DAYS"), 2),
        (Some(period(3, "DAYS")), period(3, "DAYS"), 2),
        (None, period(30, "DAYS"), 0),
    ];
    rows.into_iter()
        .map(|(retained, deprecated, position)| {
            let mut copy_rules: Vec<Value> = (0..position)
                .map(|leading| {
                    json!({
                        "TargetRegion": COPY_TARGET_REGIONS[leading],
                        "Encrypted": false,
                        "RetainRule": period(90, "DAYS").rule(),
                    })
                })
                .collect();
            let mut subject = json!({
                "TargetRegion": COPY_TARGET_REGIONS[position],
                "Encrypted": false,
                "DeprecateRule": deprecated.rule(),
            });
            if let Some(retained) = retained {
                subject["RetainRule"] = retained.rule();
            }
            copy_rules.push(subject);
            Case {
                case: match retained {
                    Some(retained) => format!(
                        "a copy rule at position {} keeping copies for {} deprecating after {}",
                        position + 1,
                        retained.reported(),
                        deprecated.reported()
                    ),
                    None => format!(
                        "a copy rule keeping copies for an unstated period deprecating after {}",
                        deprecated.reported()
                    ),
                },
                // A schedule carrying a `CrossRegionCopyRule` must retain at
                // least one AMI (`tests/all/schedule_retention_floor.rs`), and
                // that retention is not what bounds the COPY's deprecation.
                retain_rule: Some(json!({"Count": 2})),
                members: json!({"CrossRegionCopyRules": copy_rules}),
                stored: (
                    format!("/CrossRegionCopyRules/{position}/DeprecateRule/Interval"),
                    json!(deprecated.interval),
                ),
                owed: retained
                    .filter(|retained| deprecated.measured() > retained.measured())
                    .map(|retained| Refusal {
                        member: format!(
                            "CrossRegionCopyRules[{}].DeprecateRule.Interval",
                            position + 1
                        ),
                        deprecated: deprecated.reported(),
                        bound: retained.reported(),
                    }),
            }
        })
        .collect()
}

/// Assert `answer` is this service's modelled refusal of a deprecation above its
/// bound: the status and `Code` of `InvalidRequestException`, a message naming
/// the member, the schedule, the magnitude stated and the bound it exceeds, and
/// neither structured parameter list (each names the request's own parameters,
/// and this rule is about a structure nested inside one of them).
fn assert_refusal(case: &str, answer: &Answer, owed: &Refusal) {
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
    for expected in [
        owed.member.clone(),
        format!("{{{SCHEDULE_NAME}}}"),
        owed.deprecated.clone(),
        owed.bound.clone(),
    ] {
        assert!(
            message.contains(&expected),
            "case {case:?}: the refusal must name {expected:?}, got {message:?}"
        );
    }
    for list in ["RequiredParameters", "MutuallyExclusiveParameters"] {
        let reported = at(&answer.body, &format!("/{list}"));
        assert_eq!(
            reported,
            Value::Null,
            "case {case:?}: {list} must be absent, got {reported:?}"
        );
    }
}

/// Drive every row of `cases` through the create path: the configuration is
/// refused exactly when the deprecation exceeds the retention it deprecates
/// within, a refused create stores nothing, and an accepted one is read back
/// carrying what it stated.
async fn run_create_cases(cases: Vec<Case>) {
    let router = emulator();
    for case in cases {
        let details = image_details(vec![schedule_with(
            case.retain_rule.clone(),
            case.members.clone(),
        )]);
        let before = policy_count(&router).await;
        let answer = create(&router, create_request(&case.case, details)).await;

        if let Some(owed) = case.owed.as_ref() {
            assert_refusal(&case.case, &answer, owed);
            assert_eq!(
                policy_count(&router).await,
                before,
                "case {:?}: a refused create must store no policy",
                case.case
            );
            continue;
        }

        assert_eq!(
            answer.status, 200,
            "case {:?}: expected HTTP 200, got {} with {:?}",
            case.case, answer.status, answer.body
        );
        let stored = at(
            get(&router, &answer.policy_id()).await.policy(),
            "/PolicyDetails/Schedules/0",
        );
        let (pointer, magnitude) = &case.stored;
        assert_eq!(
            at(&stored, pointer),
            *magnitude,
            "case {:?}: the stored deprecation must be the one that was stated, got {:?}",
            case.case,
            at(&stored, pointer)
        );
        for member in case.members.as_object().expect("a rule set is an object").keys() {
            assert!(
                !at(&stored, &format!("/{member}")).is_null(),
                "case {:?}: the stored schedule must carry the {member} it stated, got {stored:?}",
                case.case
            );
        }
    }
}

/// RULE — a schedule's count-based deprecation deprecates no more AMIs than the
/// schedule retains.
#[tokio::test]
async fn a_count_based_deprecation_stays_within_the_retention_count() {
    run_create_cases(count_cases()).await;
}

/// RULE — a schedule's age-based deprecation deprecates no later than the period
/// the schedule retains for, whichever units the two sides are stated in.
#[tokio::test]
async fn an_age_based_deprecation_stays_within_the_retention_period() {
    run_create_cases(period_cases()).await;
}

/// RULE — a cross-Region copy rule's deprecation deprecates no later than the
/// period that copy rule keeps its copies for, and the refusal names the copy
/// rule that carries it.
#[tokio::test]
async fn a_copy_rule_deprecation_stays_within_the_copy_retention_period() {
    run_create_cases(copy_rule_cases()).await;
}

/// RULE — a deprecation period is also bounded by the ceiling its member
/// publishes, whichever retention is stated beside it: "it can't be greater than
/// 10 years. This is equivalent to 120 months, 520 weeks, or 3650 days."
///
/// Each published spelling of the ceiling is accepted and one past it refused. A
/// week being 7 days exactly, 520 weeks is 10 days SHORT of the ceiling, so the
/// value past it in weeks is 522 rather than 521.
#[tokio::test]
async fn a_deprecation_period_is_bounded_by_ten_years() {
    let router = emulator();
    // A retention far above every row, so the ceiling is the only bound at work.
    let retention = period(100, "YEARS");
    let rows: Vec<(Period, bool)> = vec![
        (period(DEPRECATE_MAX_YEARS, "YEARS"), false),
        (period(DEPRECATE_MAX_YEARS + 1, "YEARS"), true),
        (period(120, "MONTHS"), false),
        (period(121, "MONTHS"), true),
        (period(520, "WEEKS"), false),
        (period(522, "WEEKS"), true),
        (period(3650, "DAYS"), false),
        (period(3651, "DAYS"), true),
    ];

    for (deprecated, refused) in rows {
        let case = format!("a deprecation after {}", deprecated.reported());
        let details = image_details(vec![schedule_with(
            Some(retention.rule()),
            json!({"DeprecateRule": deprecated.rule()}),
        )]);
        let before = policy_count(&router).await;
        let answer = create(&router, create_request(&case, details)).await;

        if refused {
            assert_refusal(
                &case,
                &answer,
                &Refusal {
                    member: "DeprecateRule.Interval".to_string(),
                    deprecated: deprecated.reported(),
                    bound: format!("{DEPRECATE_MAX_YEARS} years"),
                },
            );
            assert_eq!(
                policy_count(&router).await,
                before,
                "case {case:?}: a refused create must store no policy"
            );
            continue;
        }

        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        let stored = at(
            get(&router, &answer.policy_id()).await.policy(),
            "/PolicyDetails/Schedules/0/DeprecateRule",
        );
        assert_eq!(
            at(&stored, "/Interval"),
            json!(deprecated.interval),
            "case {case:?}: the stored deprecation must be the one that was stated, got {stored:?}"
        );
    }
}

/// The update path applies the same bounds, a refused update leaves the stored
/// configuration exactly as it was, and the configuration a read REPORTS is one
/// the update accepts back unchanged.
#[tokio::test]
async fn an_update_cannot_patch_a_deprecation_past_its_bound() {
    let router = emulator();
    let accepted = image_details(vec![schedule_with(
        Some(json!({"Count": 7})),
        json!({"DeprecateRule": {"Count": 3}}),
    )]);
    let created = create(
        &router,
        create_request("deprecation magnitude subject", accepted.clone()),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "the subject policy must be created, got {} with {:?}",
        created.status, created.body
    );
    let id = created.policy_id();
    let reported = at(get(&router, &id).await.policy(), "/PolicyDetails");

    // The configuration the service reports is one it accepts back unchanged.
    let round_trip = update(&router, &id, json!({"PolicyDetails": reported.clone()})).await;
    assert_eq!(
        round_trip.status, 200,
        "the configuration the service reports must be one it accepts, got {} with {:?}",
        round_trip.status, round_trip.body
    );
    assert_eq!(
        at(get(&router, &id).await.policy(), "/PolicyDetails"),
        reported,
        "re-sending the reported configuration must leave it unchanged"
    );

    let refusals: Vec<Case> = count_cases()
        .into_iter()
        .chain(period_cases())
        .chain(copy_rule_cases())
        .filter(|case| case.owed.is_some())
        .collect();
    assert!(
        !refusals.is_empty(),
        "the tables must carry at least one refused deprecation"
    );

    for case in refusals {
        let owed = case.owed.as_ref().expect("a refused row states its refusal");
        let details = image_details(vec![schedule_with(
            case.retain_rule.clone(),
            case.members.clone(),
        )]);
        let answer = update(&router, &id, json!({"PolicyDetails": details})).await;
        let case_name = format!("{} (update)", case.case);
        assert_refusal(&case_name, &answer, owed);
        assert_eq!(
            at(get(&router, &id).await.policy(), "/PolicyDetails"),
            reported,
            "case {case_name:?}: a refused update must leave the stored configuration alone"
        );
    }

    // An update stating a deprecation within the retention is applied.
    let within = image_details(vec![schedule_with(
        Some(json!({"Count": 7})),
        json!({"DeprecateRule": {"Count": 7}}),
    )]);
    let answer = update(&router, &id, json!({"PolicyDetails": within})).await;
    assert_eq!(
        answer.status, 200,
        "an accepted update must answer HTTP 200, got {} with {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        at(
            get(&router, &id).await.policy(),
            "/PolicyDetails/Schedules/0/DeprecateRule/Count"
        ),
        json!(7),
        "an accepted update must store the deprecation it stated"
    );
}
