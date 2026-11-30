// SPDX-License-Identifier: CC0-1.0

//! A scheduled query's runs are performed AS its execution role, and no run predates the write
//! that configured it — end to end, with the IAM emulator mounted beside this service on one
//! engine, so the role a run assumes is the record `iam:CreateRole` wrote and the use a run
//! records is what `iam:GetRole` itself reports.
//!
//! RULE 1: `executionRoleArn` is "The ARN of the IAM role used to execute the query and deliver
//! results", so each run of a scheduled query is work performed AS that role: the ARN is
//! resolved AT EXECUTION TIME — a role the account did not hold when the query was created is
//! picked up by the first run that follows its creation — the run is performed as a SESSION of
//! it, which is the identity the run is reported under ("The ARN of the user who ran the
//! query"), and the role's own record carries that use, which `GetRole` reports as
//! `RoleLastUsed`: "the last time that an IAM role was used … the date and time and the Region
//! in which the role was last used". A role this emulator's IAM holds nothing about withholds
//! nothing: the run still happens.
//!
//! RULE 2: a scheduled query runs while it is ENABLED, so the runs it records are the instants
//! its schedule made due WHILE IT WAS RUNNING: no run is dated before the write that enabled it,
//! and the runs it recorded before that write keep the instants they happened at. The run after
//! the write is performed as the role that write named.
//!
//! The rows of each test span what its rule generalises over: for the first, when the role was
//! created relative to the query, whether it is held under a path, and whether it carries a
//! maximum session duration; for the second, the states the query passes through before the
//! write that enables it and what that write states.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::delivery_identity_authorization::{form_encode, xml_element};
use crate::harness::{now_ms, REGION};

/// The operations under test, and the reads they are proved through.
const CREATE: &str = "CreateScheduledQuery";
const UPDATE: &str = "UpdateScheduledQuery";
const GET: &str = "GetScheduledQuery";
const HISTORY: &str = "GetScheduledQueryHistory";
const DESCRIBE_QUERIES: &str = "DescribeQueries";

/// The access-key id every call presents; nothing signs, so it only fills the credential scope
/// the Region is read from.
const ACCESS_KEY: &str = "AKIDEXAMPLE";

/// The log group every query reads, and the stream its events are written to.
const GROUP: &str = "/aws/emulator/scheduled-query-execution-role";
const STREAM: &str = "runs";

/// The pipeline every query runs.
const QUERY_STRING: &str = "fields @timestamp, @message";

/// The schedule every query here runs on: the shortest period a rate expression states.
const SCHEDULE: &str = "rate(1 minute)";

/// The status a run that produced its results is reported under, from the model's
/// `ExecutionStatus` enum.
const COMPLETE: &str = "Complete";

/// The name of the session a run is performed under, which is the trailing segment of the
/// identity it acts as.
const SESSION_NAME: &str = "CloudWatchLogsScheduledQueryExecution";

/// How long a case is given to see a run the clock has made due, and how long it waits between
/// two looks. Generous on purpose: the CONDITION — a recorded run — is what is waited for,
/// never a fixed span.
const RUN_DEADLINE: Duration = Duration::from_secs(180);
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Milliseconds in one second, the conversion between the milliseconds a configuration's
/// instants are stated in and the seconds a history record states its own instant in.
const MILLIS_PER_SECOND: i64 = 1_000;

/// Milliseconds in one hour, the lookback every query reads back over.
const HOUR_MS: i64 = 60 * 60 * MILLIS_PER_SECOND;

/// This service beside the IAM emulator, both on ONE shared engine: the roles a run resolves
/// are the ones IAM stored, and the use a run records is read back through IAM's own API.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signing is not the subject here, so requests are unauthenticated; the credential
        // scope is still carried, because it is what names the Region.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
        );
        Self { router }
    }

    /// The authorization header naming `service`'s own credential scope.
    fn authorization(service: &str) -> String {
        format!(
            "AWS4-HMAC-SHA256 Credential={ACCESS_KEY}/20260101/{REGION}/{service}/aws4_request, \
             SignedHeaders=host;x-amz-target, Signature=0123456789abcdef"
        )
    }

    /// One CloudWatch Logs call: its status and parsed body.
    async fn logs(&self, operation: &str, body: &Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("Logs_20140328.{operation}"))
            .header("authorization", Self::authorization("logs"))
            .body(bytes::Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a valid test request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let payload = response.into_body();
        let parsed = if payload.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&payload).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// One CloudWatch Logs call that must succeed.
    async fn logs_ok(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, parsed) = self.logs(operation, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: {operation} {body} must succeed, got {status} {parsed}"
        );
        parsed
    }

    /// One `awsQuery` call to IAM: its status and the XML text it answered.
    async fn iam(&self, action: &str, params: &[(&str, String)]) -> (u16, String) {
        let mut body = format!("Action={action}&Version=2010-05-08");
        for (name, value) in params {
            body.push('&');
            body.push_str(name);
            body.push('=');
            body.push_str(&form_encode(value));
        }
        let request = http::Request::builder()
            .method("POST")
            .uri("https://iam.amazonaws.com/")
            .header("content-type", "application/x-www-form-urlencoded")
            .header("authorization", Self::authorization("iam"))
            .body(bytes::Bytes::from(body))
            .expect("a well-formed awsQuery request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let text = String::from_utf8_lossy(response.body()).to_string();
        (status, text)
    }

    /// One `awsQuery` call to IAM that must succeed.
    async fn iam_ok(&self, case: &str, action: &str, params: &[(&str, String)]) -> String {
        let (status, text) = self.iam(action, params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the IAM {action} call must succeed, got {status} with {text}"
        );
        text
    }
}

/// The ARN of the role IAM holds under `name` at `path` (`/` for the account root).
fn role_arn(path: &str, name: &str) -> String {
    format!(
        "arn:aws:iam::{}:role{path}{name}",
        engine::emulator_account_id()
    )
}

/// The trust policy every role here carries: CloudWatch Logs may assume it.
fn trust_policy() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": "logs.amazonaws.com"},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// Create the role `name` at `path` through IAM's OWN API, with `max_session_duration` when the
/// row states one.
async fn create_role(
    emulator: &Emulator,
    case: &str,
    path: &str,
    name: &str,
    max_session_duration: Option<i32>,
) {
    let mut params = vec![
        ("RoleName", name.to_string()),
        ("Path", path.to_string()),
        ("AssumeRolePolicyDocument", trust_policy()),
    ];
    if let Some(duration) = max_session_duration {
        params.push(("MaxSessionDuration", duration.to_string()));
    }
    emulator.iam_ok(case, "CreateRole", &params).await;
}

/// Seed [`GROUP`] with one event an hour back, so every run's lookback window holds it.
async fn seed_events(emulator: &Emulator, case: &str) {
    emulator
        .logs_ok(case, "CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;
    emulator
        .logs_ok(
            case,
            "CreateLogStream",
            &json!({"logGroupName": GROUP, "logStreamName": STREAM}),
        )
        .await;
    emulator
        .logs_ok(
            case,
            "PutLogEvents",
            &json!({
                "logGroupName": GROUP,
                "logStreamName": STREAM,
                "logEvents": [{"timestamp": now_ms() - HOUR_MS, "message": "order 1 accepted"}],
            }),
        )
        .await;
}

/// The configuration body a create or an update states: the whole configuration, so a PUT of it
/// changes only what the caller varies.
fn configuration(execution_role_arn: &str, state: Option<&str>, schedule: &str) -> Value {
    let mut body = json!({
        "queryLanguage": "CWLI",
        "queryString": QUERY_STRING,
        "scheduleExpression": schedule,
        "executionRoleArn": execution_role_arn,
        "logGroupIdentifiers": [GROUP],
        "startTimeOffset": 7_200,
    });
    if let Some(state) = state {
        body["state"] = json!(state);
    }
    body
}

/// The whole history of the scheduled query `name`, newest record first.
async fn history(emulator: &Emulator, case: &str, name: &str) -> Vec<Value> {
    let page = emulator
        .logs_ok(
            case,
            HISTORY,
            &json!({"identifier": name, "startTime": 0, "endTime": now_ms() + HOUR_MS}),
        )
        .await;
    page["triggerHistory"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The instant `record` reports having been triggered at, in the epoch SECONDS a history record
/// states its own instant in.
fn triggered_secs(case: &str, record: &Value) -> i64 {
    record["triggeredTimestamp"]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case:?}: a record is triggered at an instant, got {record}"))
}

/// The `queryId` `record` names — "The unique identifier for this query execution", which is
/// what tells one recorded run from another.
fn recorded_query_id(case: &str, record: &Value) -> String {
    record["queryId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a record names its query, got {record}"))
        .to_string()
}

/// The records of `name` once one of them satisfies `wanted`, polled for: a run is owed by the
/// CLOCK, so the condition is waited for and never a fixed span.
async fn recorded_until(
    emulator: &Emulator,
    case: &str,
    name: &str,
    wanted: impl Fn(&Value) -> bool,
) -> Vec<Value> {
    let deadline = Instant::now() + RUN_DEADLINE;
    loop {
        let records = history(emulator, case, name).await;
        if records.iter().any(&wanted) {
            return records;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected a recorded run of {name} satisfying the case, got {records:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `RoleLastUsed` detail `GetRole` reports for the role `name`: its date in the epoch
/// seconds the instant names, and the Region beside it.
async fn reported_role_use(
    emulator: &Emulator,
    case: &str,
    name: &str,
) -> (Option<i64>, Option<String>) {
    let body = emulator
        .iam_ok(case, "GetRole", &[("RoleName", name.to_string())])
        .await;
    let detail = xml_element(&body, "RoleLastUsed").unwrap_or_default();
    let used_at = xml_element(&detail, "LastUsedDate").map(|date| {
        aws_smithy_types::DateTime::from_str(&date, aws_smithy_types::date_time::Format::DateTime)
            .unwrap_or_else(|error| {
                panic!("case {case:?}: expected an ISO-8601 LastUsedDate, got {date:?}: {error}")
            })
            .secs()
    });
    (used_at, xml_element(&detail, "Region"))
}

/// The `userIdentity` `DescribeQueries` reports for the query `query_id` — "The ARN of the user
/// who ran the query".
async fn reported_identity(emulator: &Emulator, case: &str, query_id: &str) -> String {
    let page = emulator.logs_ok(case, DESCRIBE_QUERIES, &json!({})).await;
    page["queries"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: {DESCRIBE_QUERIES} reports a list, got {page}"))
        .iter()
        .find(|query| query["queryId"].as_str() == Some(query_id))
        .and_then(|query| query["userIdentity"].as_str().map(str::to_string))
        .unwrap_or_else(|| {
            panic!("case {case:?}: the run's own query reports who ran it, got {page}")
        })
}

/// One row of the execution-role table.
struct Row {
    /// What this row varies, named in every assertion.
    case: &'static str,
    /// The row's own suffix: its role and its scheduled query are both named from it, so every
    /// row is isolated from every other.
    name: &'static str,
    /// The path IAM holds the role under, which the ARN the query names carries.
    path: &'static str,
    /// Whether the role is created BEFORE the query that names it, or only afterwards.
    role_first: bool,
    /// `Role$MaxSessionDuration`, when the row states one: it caps the session a run is
    /// performed under and changes nothing about the use being recorded.
    max_session_duration: Option<i32>,
}

/// The rows: a role that was already there, the recorded case of a role created only after the
/// query that names it, a role held under a path, and a role whose own maximum session duration
/// caps the session a run is performed under.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a role the account already held when the query was created",
            name: "ahead",
            path: "/",
            role_first: true,
            max_session_duration: None,
        },
        Row {
            case: "a role created only after the query that names it",
            name: "after",
            path: "/",
            role_first: false,
            max_session_duration: None,
        },
        Row {
            case: "a role held under a path",
            name: "pathed",
            path: "/service-role/",
            role_first: false,
            max_session_duration: None,
        },
        Row {
            case: "a role carrying a maximum session duration of its own",
            name: "capped",
            path: "/",
            role_first: true,
            // Minimum value of 3600, maximum value of 43200 (`Role$MaxSessionDuration`).
            max_session_duration: Some(3_600),
        },
    ]
}

/// RULE 1: every run of a scheduled query is performed as a SESSION of the query's execution
/// role, resolved at execution time, and the role's own record carries that use — the instant of
/// the run and the Region it was performed in.
#[tokio::test]
async fn every_run_is_performed_as_a_session_of_the_execution_role() {
    let emulator = Emulator::new();
    seed_events(&emulator, "the account the rows share").await;

    for row in rows() {
        let Row {
            case,
            name,
            path,
            role_first,
            max_session_duration,
        } = row;
        let arn = role_arn(path, name);
        if role_first {
            create_role(&emulator, case, path, name, max_session_duration).await;
        }

        let mut create = configuration(&arn, None, SCHEDULE);
        create["name"] = json!(name);
        emulator.logs_ok(case, CREATE, &create).await;
        let read = emulator
            .logs_ok(case, GET, &json!({"identifier": name}))
            .await;
        let created_at = read["creationTime"]
            .as_i64()
            .unwrap_or_else(|| panic!("case {case:?}: a stored query carries its creation, got {read}"));

        // The ARN the query names resolves to nothing at the moment it is written: the role is
        // created only now, and the run that follows is what picks it up.
        if !role_first {
            create_role(&emulator, case, path, name, max_session_duration).await;
        }

        // The run the clock owes, polled for.
        let records = recorded_until(&emulator, case, name, |record| {
            record["executionStatus"].as_str() == Some(COMPLETE)
        })
        .await;
        let run = records
            .iter()
            .rev()
            .find(|record| record["executionStatus"].as_str() == Some(COMPLETE))
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: a completed run was just found"));
        let query_id = recorded_query_id(case, &run);

        // The identity the run was performed as: a session of the role the query names, under
        // the name this service opens its execution sessions with.
        let expected_identity = format!(
            "arn:aws:sts::{}:assumed-role/{name}/{SESSION_NAME}",
            engine::emulator_account_id()
        );
        let identity = reported_identity(&emulator, case, &query_id).await;
        assert_eq!(
            identity, expected_identity,
            "case {case:?}: expected the run to be reported as {expected_identity:?}, got \
             {identity:?}"
        );

        // The use the run recorded, as IAM itself reports it.
        let (used_at, region) = reported_role_use(&emulator, case, name).await;
        let used_at = used_at.unwrap_or_else(|| {
            panic!("case {case:?}: expected IAM to report a use of {name}, got none")
        });
        assert_eq!(
            region.as_deref(),
            Some(REGION),
            "case {case:?}: expected the use to name the Region it was performed in, got {region:?}"
        );
        assert!(
            used_at >= created_at / MILLIS_PER_SECOND,
            "case {case:?}: expected the use at or after the query's creation \
             ({}), got {used_at}",
            created_at / MILLIS_PER_SECOND
        );
        // The use is the RUN's: the instant the role was used is the instant the run the history
        // reports was triggered at.
        let triggered = triggered_secs(case, &run);
        assert!(
            used_at >= triggered,
            "case {case:?}: expected the use at or after the run it belongs to ({triggered}), got \
             {used_at}"
        );
    }
}

/// RULE 1, the other half: a role this emulator's IAM holds nothing about withholds nothing —
/// the run still happens, reported under the ARN the query names, and no use is recorded for a
/// role that is not there.
#[tokio::test]
async fn a_run_whose_role_the_account_does_not_hold_still_happens() {
    const CASE: &str = "an execution role the account holds no record of";
    const NAME: &str = "unheld-role";
    let emulator = Emulator::new();
    seed_events(&emulator, CASE).await;

    let arn = role_arn("/", NAME);
    let mut create = configuration(&arn, None, SCHEDULE);
    create["name"] = json!(NAME);
    emulator.logs_ok(CASE, CREATE, &create).await;

    let records = recorded_until(&emulator, CASE, NAME, |record| {
        record["executionStatus"].as_str() == Some(COMPLETE)
    })
    .await;
    let run = records
        .iter()
        .rev()
        .find(|record| record["executionStatus"].as_str() == Some(COMPLETE))
        .cloned()
        .unwrap_or_else(|| panic!("case {CASE:?}: a completed run was just found"));
    let query_id = recorded_query_id(CASE, &run);
    let identity = reported_identity(&emulator, CASE, &query_id).await;
    assert_eq!(
        identity, arn,
        "case {CASE:?}: expected the run to name the role it was configured with, got {identity:?}"
    );

    // IAM holds no role under that name at all, so there is nothing to report a use against.
    let (status, body) = emulator
        .iam("GetRole", &[("RoleName", NAME.to_string())])
        .await;
    assert_eq!(
        status, 404,
        "case {CASE:?}: IAM holds no such role, got {status} with {body}"
    );
}

/// One row of the enabling-write table: the states the query passes through before the write
/// that enables it, and what that write states.
struct Write {
    /// What this row varies, named in every assertion.
    case: &'static str,
    /// The row's own suffix, which names its roles and its scheduled query.
    name: &'static str,
    /// The state the create puts the query in, or `None` to leave it to the documented default
    /// (`ENABLED`).
    created_state: Option<&'static str>,
    /// Whether a write DISABLES the query — after its first run — before the one that enables it
    /// again.
    disabled_first: bool,
    /// The state the enabling write states, or `None` to leave it to the documented default,
    /// which is `ENABLED` under the same PUT semantics as every other member.
    written_state: Option<&'static str>,
    /// Whether the enabling write points the query at a SECOND execution role.
    swaps_role: bool,
    /// The schedule expression the enabling write states.
    written_schedule: &'static str,
}

/// The rows: the recorded case of a query enabled by a write that swaps its execution role, a
/// query that ran, was disabled and is enabled again (so its history already holds runs), an
/// enable that re-schedules the query at the same time, and an enable that states no state at
/// all and so takes the documented default.
fn writes() -> Vec<Write> {
    vec![
        Write {
            case: "an enable that swaps the execution role",
            name: "swapped",
            created_state: Some("DISABLED"),
            disabled_first: false,
            written_state: Some("ENABLED"),
            swaps_role: true,
            written_schedule: SCHEDULE,
        },
        Write {
            case: "an enable of a query that already ran before it was disabled",
            name: "resumed",
            created_state: None,
            disabled_first: true,
            written_state: Some("ENABLED"),
            swaps_role: true,
            written_schedule: SCHEDULE,
        },
        Write {
            case: "an enable that re-schedules the query at the same time",
            name: "rescheduled",
            created_state: Some("DISABLED"),
            disabled_first: false,
            written_state: Some("ENABLED"),
            swaps_role: false,
            written_schedule: "rate(5 minutes)",
        },
        Write {
            case: "an enable that states no state and takes the documented default",
            name: "defaulted",
            created_state: Some("DISABLED"),
            disabled_first: false,
            written_state: None,
            swaps_role: false,
            written_schedule: SCHEDULE,
        },
    ]
}

/// RULE 2: no run is dated before the write that enabled the query, and the runs recorded
/// before that write keep the instants they happened at — so a client can tell which
/// configuration produced a run. The run after the write is performed as the role that write
/// named.
#[tokio::test]
async fn no_run_is_dated_before_the_write_that_enabled_the_query() {
    let emulator = Emulator::new();
    seed_events(&emulator, "the account the rows share").await;

    for row in writes() {
        let Write {
            case,
            name,
            created_state,
            disabled_first,
            written_state,
            swaps_role,
            written_schedule,
        } = row;
        let first_role = format!("{name}-first");
        let second_role = format!("{name}-second");
        create_role(&emulator, case, "/", &first_role, None).await;
        create_role(&emulator, case, "/", &second_role, None).await;

        let mut create = configuration(&role_arn("/", &first_role), created_state, SCHEDULE);
        create["name"] = json!(name);
        emulator.logs_ok(case, CREATE, &create).await;

        // A query that ran before it was disabled leaves its own runs in the history, so the
        // case really spans a history that already holds runs from before the enable. Each run
        // is identified by the query it minted, so a run recorded before the write is told from
        // one recorded after it by identity rather than by the second it fell in.
        let before: Vec<(String, i64)> = if disabled_first {
            let ran = recorded_until(&emulator, case, name, |record| {
                record["executionStatus"].as_str() == Some(COMPLETE)
            })
            .await
            .iter()
            .map(|record| (recorded_query_id(case, record), triggered_secs(case, record)))
            .collect();
            let mut disable =
                configuration(&role_arn("/", &first_role), Some("DISABLED"), SCHEDULE);
            disable["identifier"] = json!(name);
            emulator.logs_ok(case, UPDATE, &disable).await;
            ran
        } else {
            // A query that was never enabled has run nothing at all.
            let records = history(&emulator, case, name).await;
            assert!(
                records.is_empty(),
                "case {case:?}: a query that was never enabled runs nothing, got {records:?}"
            );
            Vec::new()
        };

        let written_role = if swaps_role {
            role_arn("/", &second_role)
        } else {
            role_arn("/", &first_role)
        };
        let mut update = configuration(&written_role, written_state, written_schedule);
        update["identifier"] = json!(name);
        let written = emulator.logs_ok(case, UPDATE, &update).await;
        let written_at = written["lastUpdatedTime"]
            .as_i64()
            .unwrap_or_else(|| panic!("case {case:?}: a write stamps the query, got {written}"));
        let written_secs = written_at / MILLIS_PER_SECOND;

        // The first run since the enable, polled for: a run the history did not hold before it.
        let held_before: Vec<String> = before.iter().map(|(id, _)| id.clone()).collect();
        let records = recorded_until(&emulator, case, name, |record| {
            record["executionStatus"].as_str() == Some(COMPLETE)
                && !held_before.contains(&recorded_query_id(case, record))
        })
        .await;

        // Every run the enable did not precede is dated at or after it, and the runs recorded
        // before the enable are still reported at the instants they happened at.
        for record in &records {
            let (query_id, triggered) = (
                recorded_query_id(case, record),
                triggered_secs(case, record),
            );
            match before.iter().find(|(held, _)| *held == query_id) {
                Some((_, happened_at)) => assert_eq!(
                    triggered, *happened_at,
                    "case {case:?}: expected the run {query_id} recorded before the enable to keep \
                     its instant {happened_at}, got {triggered}"
                ),
                None => assert!(
                    triggered >= written_secs,
                    "case {case:?}: expected no run dated before the enable at {written_secs}, got \
                     {triggered} in {records:?}"
                ),
            }
        }
        for (query_id, _) in &before {
            assert!(
                records
                    .iter()
                    .any(|record| recorded_query_id(case, record) == *query_id),
                "case {case:?}: expected the run {query_id} recorded before the enable to still be \
                 reported, got {records:?}"
            );
        }

        // The run under the written configuration was performed as the role that write named.
        let (used_at, region) =
            reported_role_use(&emulator, case, &written_role_name(&written_role)).await;
        let used_at = used_at.unwrap_or_else(|| {
            panic!("case {case:?}: expected IAM to report a use of {written_role}, got none")
        });
        assert_eq!(
            region.as_deref(),
            Some(REGION),
            "case {case:?}: expected the use to name the Region of the run, got {region:?}"
        );
        assert!(
            used_at >= written_secs,
            "case {case:?}: expected the use of the written role at or after the enable \
             ({written_secs}), got {used_at}"
        );
    }
}

/// The role name an ARN this test built carries: everything after the last `/`.
fn written_role_name(arn: &str) -> String {
    arn.rsplit('/').next().unwrap_or(arn).to_string()
}
