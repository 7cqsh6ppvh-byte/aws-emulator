// SPDX-License-Identifier: CC0-1.0

//! WHICH values an enumerated member of a request is admitted with, over the enums this
//! service publishes a set of its own for and the members that target them.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a
//! response that is not computed from the shared store cannot pass.
//!
//! RULE: an enumerated input member is admitted exactly when its value is one the SET THIS
//! SERVICE PUBLISHES for that member's enum holds — the set its own refusal lists — and a
//! value outside it is refused 400, under the error code the served operation declares, with
//! the one-clause validation envelope naming the member and that set. The model a service
//! crate is generated from is a SNAPSHOT, so the published set is not always the snapshot's
//! membership: where the two differ, the published set decides both halves, and the set a
//! refusal states can therefore never list a value the operation would refuse (or omit one
//! it would accept).
//!
//! The rows span what the rule generalises over: an enum whose published set holds values the
//! snapshot does not declare, one whose published set holds FEWER values than the snapshot
//! declares, one whose published set is the snapshot's membership reordered, and one with no
//! published set at all; two to six values; a filter member of a listing, a configuration
//! member of a create and of an update; both refusal codes this service answers
//! (`InvalidParameterException` and `ValidationException`); and refused values of several
//! forms — a declared value the service does not accept, an unknown word, an accepted value
//! in the wrong case, and the empty string.

use serde_json::{json, Map, Value};

use crate::harness::Logs;

/// The refusal error of an operation that declares `InvalidParameterException`, which is all
/// but the newer families. Source: the crate root's `OPERATIONS.md`, each operation's error
/// set.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The refusal error of the delivery and scheduled-query families, which declare
/// `ValidationException` and no `InvalidParameterException`.
const VALIDATION: &str = "ValidationException";

/// The statuses `ListIntegrations` publishes for `IntegrationStatus`, in the order it
/// publishes them. WIDER than the snapshot in one direction and narrower in the other:
/// `smithy_query(query="shape",shape="IntegrationStatus")` declares `PROVISIONING`, `ACTIVE`
/// and `FAILED`, so the two setup statuses here are accepted though the snapshot does not
/// declare them, and `FAILED` is refused though it does.
const INTEGRATION_STATUSES: [&str; 4] = ["CREATE_FAILED", "ROLLBACK", "ACTIVE", "PROVISIONING"];

/// The schedule types `ListScheduledQueries` publishes for `ScheduleType`, in the order it
/// publishes them: WIDER than the snapshot, which declares only the two managed kinds
/// (`smithy_query(query="shape",shape="ScheduleType")`).
const SCHEDULE_TYPES: [&str; 3] = ["SCHEDULED", "AWS_MANAGED", "CUSTOMER_MANAGED"];

/// The frequencies the anomaly-detector create and update publish for
/// `EvaluationFrequency`, in the order they publish them: NARROWER than the snapshot, which
/// also declares a one-minute value
/// (`smithy_query(query="shape",shape="EvaluationFrequency")`).
const EVALUATION_FREQUENCIES: [&str; 5] = [
    "FIVE_MIN",
    "FIFTEEN_MIN",
    "TEN_MIN",
    "THIRTY_MIN",
    "ONE_HOUR",
];

/// The statuses `DescribeExportTasks` publishes for `ExportTaskStatusCode`: the snapshot's
/// whole membership, restated in the order AWS lists it
/// (`smithy_query(query="shape",shape="ExportTaskStatusCode")`).
const EXPORT_TASK_STATUSES: [&str; 6] = [
    "PENDING_CANCEL",
    "COMPLETED",
    "CANCELLED",
    "PENDING",
    "FAILED",
    "RUNNING",
];

/// The tiers `PutStorageTierPolicy` states for `StorageTier`, an enum this service publishes
/// no set of its own for: the snapshot's values in ascending order
/// (`smithy_query(query="shape",shape="StorageTier")` declares `STANDARD`,
/// `INTELLIGENT_TIERING`).
const STORAGE_TIERS: [&str; 2] = ["INTELLIGENT_TIERING", "STANDARD"];

/// The log group the rows that need one watch or read.
const GROUP: &str = "published-enum-value-sets";

/// The scheduled query the schedule-type rows list, which a caller created and which is
/// therefore `CUSTOMER_MANAGED`.
const QUERY: &str = "published-set-query";

/// The execution role a scheduled query's create names, inside the modelled bound on that
/// member so the schedule type is the only thing a request of this suite can be refused for.
const EXECUTION_ROLE_ARN: &str = "arn:aws:iam::123456789012:role/scheduled-query";

/// One enumerated member under test: the operation that carries it, the set this service
/// publishes for its enum, the values outside that set the row submits, the refusal code the
/// operation answers, and how a request naming one value is built.
struct Member {
    case: &'static str,
    operation: &'static str,
    member: &'static str,
    code: &'static str,
    published: &'static [&'static str],
    refused: &'static [&'static str],
    /// The whole request body carrying `value` at the member, every other member of it
    /// inside its own constraints so the enumerated one is the only thing that can be
    /// refused.
    body: Box<dyn Fn(&str) -> Value>,
}

/// The log group every row that needs one watches, created, in the ARN form the modelled
/// `LogGroupArn` pattern admits.
async fn watched_group(logs: &Logs) -> String {
    logs.ok("CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;
    let (_arn, log_group_arn) = logs.group_arns(GROUP).await;
    log_group_arn
}

/// One detector of this account, for the rows that UPDATE one.
async fn created_detector(logs: &Logs, group_arn: &str) -> String {
    let created = logs
        .ok(
            "CreateLogAnomalyDetector",
            &json!({"logGroupArnList": [group_arn], "evaluationFrequency": "ONE_HOUR"}),
        )
        .await;
    created
        .get("anomalyDetectorArn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("a create answers anomalyDetectorArn, got {created}"))
        .to_string()
}

/// A scheduled query this account holds, created over the wire like any client's.
async fn created_query(logs: &Logs) {
    logs.ok(
        "CreateScheduledQuery",
        &json!({
            "name": QUERY,
            "queryLanguage": "CWLI",
            "queryString": "fields @message",
            "scheduleExpression": "cron(0 * * * ? *)",
            "executionRoleArn": EXECUTION_ROLE_ARN,
        }),
    )
    .await;
}

/// The rows, built once the fixtures each one needs are in the store.
async fn members(logs: &Logs) -> Vec<Member> {
    let group_arn = watched_group(logs).await;
    let detector_arn = created_detector(logs, &group_arn).await;
    created_query(logs).await;
    let watched = group_arn.clone();
    vec![
        Member {
            case: "the integration status a listing filters on",
            operation: "ListIntegrations",
            member: "integrationStatus",
            code: INVALID_PARAMETER,
            published: &INTEGRATION_STATUSES,
            // `FAILED` is the status the snapshot declares and the service does not accept.
            refused: &["FAILED", "NOT_A_STATUS", "active", ""],
            body: Box::new(|value| json!({"integrationStatus": value})),
        },
        Member {
            case: "the schedule type a listing filters on",
            operation: "ListScheduledQueries",
            member: "scheduleType",
            code: VALIDATION,
            published: &SCHEDULE_TYPES,
            refused: &["SELF_MANAGED", "customer_managed", ""],
            body: Box::new(|value| json!({"scheduleType": value})),
        },
        Member {
            case: "the evaluation frequency a detector is created with",
            operation: "CreateLogAnomalyDetector",
            member: "evaluationFrequency",
            code: INVALID_PARAMETER,
            published: &EVALUATION_FREQUENCIES,
            // `ONE_MIN` is the frequency the snapshot declares and the service does not
            // accept.
            refused: &["ONE_MIN", "TWO_MIN", "five_min", ""],
            body: Box::new(move |value| {
                json!({"logGroupArnList": [watched.clone()], "evaluationFrequency": value})
            }),
        },
        Member {
            case: "the evaluation frequency a detector is updated to",
            operation: "UpdateLogAnomalyDetector",
            member: "evaluationFrequency",
            code: INVALID_PARAMETER,
            published: &EVALUATION_FREQUENCIES,
            refused: &["ONE_MIN", "TWO_MIN", "five_min", ""],
            body: Box::new(move |value| {
                json!({
                    "anomalyDetectorArn": detector_arn.clone(),
                    "enabled": true,
                    "evaluationFrequency": value,
                })
            }),
        },
        Member {
            case: "an enum whose published set is the snapshot's, restated",
            operation: "DescribeExportTasks",
            member: "statusCode",
            code: INVALID_PARAMETER,
            published: &EXPORT_TASK_STATUSES,
            refused: &["NOT_A_STATUS", "running", ""],
            body: Box::new(|value| json!({"statusCode": value})),
        },
        Member {
            case: "an enum with no published set of its own",
            operation: "PutStorageTierPolicy",
            member: "storageTier",
            code: INVALID_PARAMETER,
            published: &STORAGE_TIERS,
            refused: &["GLACIER", "standard", ""],
            body: Box::new(|value| json!({"storageTier": value})),
        },
    ]
}

/// Every value the set this service publishes for an enum holds is ADMITTED at every member
/// targeting that enum, and every value outside it is refused with the clause that lists
/// exactly that set — so the set a refusal states is the set the operation accepts, in both
/// directions and whether or not it is the membership the model snapshot declares.
#[tokio::test]
async fn every_published_value_is_admitted_and_every_other_value_refused() {
    let logs = Logs::new();
    for row in members(&logs).await {
        let Member {
            case,
            operation,
            member,
            code: expected_code,
            published,
            refused,
            body,
        } = row;
        for value in published {
            let (status, answered) = logs.call(operation, &body(value)).await;
            assert_eq!(
                status, 200,
                "case {case:?} ({value:?}): a published value is admitted, got {status} \
                 {answered}"
            );
        }
        let expected = format!(
            "1 validation error detected: Value at '{member}' failed to satisfy constraint: \
             Member must satisfy enum value set: [{}]",
            published.join(", ")
        );
        for value in refused {
            let (code, message) = logs.refusal(operation, &body(value)).await;
            assert_eq!(
                code, expected_code,
                "case {case:?} ({value:?}): expected {expected_code:?}, got {code:?} \
                 {message:?}"
            );
            assert_eq!(
                message, expected,
                "case {case:?} ({value:?}): expected {expected:?}, got {message:?}"
            );
        }
    }
}

/// A listing filtered by a status or a schedule type no resource of the account is in
/// answers an EMPTY page rather than a refusal — the members its wire answer carries
/// present and empty — and a filter naming a value a resource IS in selects that resource.
#[tokio::test]
async fn a_published_filter_value_answers_a_page_rather_than_a_refusal() {
    let logs = Logs::new();
    created_query(&logs).await;

    // (case, the status filter)
    for (case, status) in [
        ("the status a failed setup leaves an integration in", "CREATE_FAILED"),
        ("the status a rolled-back setup leaves one in", "ROLLBACK"),
        ("a status an integration of this account could be in", "PROVISIONING"),
    ] {
        let page = logs
            .ok("ListIntegrations", &json!({"integrationStatus": status}))
            .await;
        for member in ["integrationSummaries", "integrations"] {
            let listed = page.get(member).and_then(Value::as_array).map(Vec::len);
            assert_eq!(
                listed,
                Some(0),
                "case {case:?}: {member} is reported empty, got {page}"
            );
        }
    }

    // (case, the schedule-type filter, the query names the page must report)
    for (case, schedule_type, expected) in [
        ("the schedule type the snapshot does not declare", "SCHEDULED", Vec::new()),
        ("the schedule type a managed query carries", "AWS_MANAGED", Vec::new()),
        (
            "the schedule type the created query carries",
            "CUSTOMER_MANAGED",
            vec![QUERY.to_string()],
        ),
    ] {
        let page = logs
            .ok("ListScheduledQueries", &json!({"scheduleType": schedule_type}))
            .await;
        let listed: Vec<String> = page
            .get("scheduledQueries")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: a page reports scheduledQueries, got {page}"))
            .iter()
            .filter_map(|query| query.get("name").and_then(Value::as_str))
            .map(str::to_string)
            .collect();
        assert_eq!(
            listed, expected,
            "case {case:?}: expected {expected:?}, got {listed:?}"
        );
    }
}

/// A create or an update naming a frequency the service does not accept WRITES NOTHING: no
/// detector appears for the refused create, and the detector the refused update named keeps
/// the frequency it held — while an accepted value is stored and read back.
#[tokio::test]
async fn a_frequency_outside_the_published_set_creates_and_updates_nothing() {
    let logs = Logs::new();
    let group_arn = watched_group(&logs).await;

    // The frequency the snapshot declares and the service does not accept: the create is
    // refused, so the account holds no detector at all afterwards.
    let (code, message) = logs
        .refusal(
            "CreateLogAnomalyDetector",
            &json!({"logGroupArnList": [&group_arn], "evaluationFrequency": "ONE_MIN"}),
        )
        .await;
    assert_eq!(
        code, INVALID_PARAMETER,
        "case \"a refused create\": expected {INVALID_PARAMETER}, got {code} {message:?}"
    );
    let listed = detectors(&logs).await;
    assert!(
        listed.is_empty(),
        "case \"a refused create\": the account holds no detector, got {listed:?}"
    );

    // An accepted frequency is stored, and read back through the listing.
    let created = logs
        .ok(
            "CreateLogAnomalyDetector",
            &json!({"logGroupArnList": [&group_arn], "evaluationFrequency": "FIVE_MIN"}),
        )
        .await;
    let arn = created
        .get("anomalyDetectorArn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("a create answers anomalyDetectorArn, got {created}"))
        .to_string();
    let listed = detectors(&logs).await;
    assert_eq!(
        listed,
        vec!["FIVE_MIN".to_string()],
        "case \"an accepted create\": the detector is listed with the frequency it was \
         created with, got {listed:?}"
    );

    // The same value on the update: refused, and the stored frequency is the one the create
    // wrote.
    let mut body = Map::new();
    body.insert("anomalyDetectorArn".to_string(), json!(arn));
    body.insert("enabled".to_string(), json!(true));
    body.insert("evaluationFrequency".to_string(), json!("ONE_MIN"));
    let (code, message) = logs
        .refusal("UpdateLogAnomalyDetector", &Value::Object(body))
        .await;
    assert_eq!(
        code, INVALID_PARAMETER,
        "case \"a refused update\": expected {INVALID_PARAMETER}, got {code} {message:?}"
    );
    let listed = detectors(&logs).await;
    assert_eq!(
        listed,
        vec!["FIVE_MIN".to_string()],
        "case \"a refused update\": the stored frequency is unchanged, got {listed:?}"
    );

    // An accepted update replaces it, which is what makes the refusal above a refusal
    // rather than a member this operation ignores.
    logs.ok(
        "UpdateLogAnomalyDetector",
        &json!({
            "anomalyDetectorArn": arn,
            "enabled": true,
            "evaluationFrequency": "THIRTY_MIN",
        }),
    )
    .await;
    let listed = detectors(&logs).await;
    assert_eq!(
        listed,
        vec!["THIRTY_MIN".to_string()],
        "case \"an accepted update\": the stored frequency follows it, got {listed:?}"
    );
}

/// The `evaluationFrequency` of every detector the account holds, as `ListLogAnomalyDetectors`
/// reports them.
async fn detectors(logs: &Logs) -> Vec<String> {
    let page = logs.ok("ListLogAnomalyDetectors", &json!({})).await;
    page.get("anomalyDetectors")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("a listing reports anomalyDetectors, got {page}"))
        .iter()
        .map(|detector| {
            detector
                .get("evaluationFrequency")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("a detector reports evaluationFrequency, got {detector}"))
                .to_string()
        })
        .collect()
}
