// SPDX-License-Identifier: CC0-1.0

//! WHAT a command-execution request must SCOPE itself to, end to end over the wire — the
//! same router the emulator serves from, `POST /command-executions` and
//! `GET`/`DELETE /command-executions/{executionId}` signed for the `iot` signing name.
//!
//! The rules under test:
//!
//! * a listing that supplies BOTH of two members the operation accepts only one of — the two
//!   scopes (`targetArn`, `commandArn`) or the two time windows (`startedTimeFilter`,
//!   `completedTimeFilter`) — is refused 400 `ValidationException` with the sentence that
//!   names that pair, in the order the sentence states them;
//! * a listing that supplies NEITHER time window is refused 400 `ValidationException`
//!   naming the two members one of which is expected, whatever else it narrows by;
//! * a listing scoped to a `commandArn` naming a command the account does not hold is
//!   refused 404 `ResourceNotFoundException` with the commands plane's sentence for the
//!   command id the ARN carried — while a command the account DOES hold and that has no
//!   executions answers 200 with an empty list, which is the distinction the 404 carries;
//! * `status` filters the executions OF A DEVICE, so a listing scoped to a command instead
//!   is refused 400 `ValidationException` naming the status it was asked to filter by;
//! * a REPORT of one execution answers from the execution store: an `executionId` that
//!   satisfies its modelled pattern and names no execution of the device the `targetArn`
//!   names is 404 `ResourceNotFoundException` naming that `executionId`, whatever else the
//!   account holds of that device — including an ARN that can name no device of the account
//!   at all, this operation modelling no access-denied error — while a REMOVAL, authorized
//!   against the device it deletes from, answers that case 403.
//!
//! Every sentence is spelled out here rather than imported, so an assertion cannot agree
//! with a constant that is wrong, and each table spans what its rule generalises over: which
//! pair of members conflicts, what else the refused listing carries, the form of the command
//! id the ARN names (`CommandId`: len 1..64, `^[a-zA-Z0-9_-]+$`), and what the account holds
//! of the device a report addresses.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use service_common::iot_job_executions::{now_epoch_seconds, JobExecutionRecord, JobExecutionStore};
use smithy_server_runtime::MultiServiceRouter;

use crate::describe_endpoint::percent_encode;

/// The account id every emulated ARN carries (`emulator_server::EMULATOR_ACCOUNT_ID`).
const ACCOUNT_ID: &str = "000000000000";

/// The region every request below is signed for.
const REGION: &str = "us-east-1";

/// The whole sentence a listing carrying no time window at all is refused with: fixed text
/// naming the two members one of which is expected.
const NO_TIME_FILTER_MESSAGE: &str = "No 'startedTimeFilter' or 'completedTimeFilter' \
                                      parameter value was provided. At least one valid \
                                      parameter is expected.";

/// The whole sentence a listing naming both scopes is refused with.
const BOTH_SCOPES_MESSAGE: &str = "Both 'targetArn' and 'commandArn' parameter values were \
                                   provided. Only one valid parameter value is accepted.";

/// The whole sentence a listing naming both time windows is refused with: the same template
/// over the other pair of members.
const BOTH_WINDOWS_MESSAGE: &str = "Both 'startedTimeFilter' and 'completedTimeFilter' \
                                    parameter values were provided. Only one valid parameter \
                                    value is accepted.";

/// The error code the authorization refusal carries, as the service locates it.
const ACCESS_DENIED_ERROR_TYPE: &str =
    "AccessDeniedException:http://internal.amazon.com/coral/com.amazon.coral.service/";

/// One response, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_code: Option<String>,
    body: Value,
}

impl Reply {
    fn code(&self) -> &str {
        self.error_code.as_deref().unwrap_or_default()
    }

    /// The refusal's sentence, whichever case the member carrying it is spelled in: the
    /// modelled errors of this service use `message`, and the access-denied answer the
    /// capitalised `Message`.
    fn sentence(&self) -> String {
        for member in ["message", "Message"] {
            if let Some(text) = self.body.get(member).and_then(Value::as_str) {
                return text.to_string();
            }
        }
        String::new()
    }

    /// The `executionId`s of `commandExecutions`, in the order the service returned them.
    fn execution_ids(&self) -> Vec<String> {
        self.body
            .get("commandExecutions")
            .and_then(Value::as_array)
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|entry| {
                        entry
                            .get("executionId")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// The emulator under test: ONE shared engine with the IoT service mounted on it, the engine
/// kept so a case can seed the SHARED execution store the way the IoT Jobs data plane's
/// `StartCommandExecution` writes it.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    async fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let payload = body.map_or_else(Vec::new, |value| {
            serde_json::to_vec(value).expect("a request body serializes")
        });
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://iot.{REGION}.amazonaws.com{path}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDTESTIOT/20260101/{REGION}/iot/aws4_request, \
                     SignedHeaders=host;x-amz-date, Signature=0000"
                ),
            )
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_code = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply {
            status,
            error_code,
            body,
        }
    }

    /// `CreateCommand`, so the account's command store holds a command of that id.
    async fn create_command(&self, command_id: &str) {
        let reply = self
            .call(
                "PUT",
                &format!("/commands/{command_id}"),
                Some(&json!({ "namespace": "AWS-IoT" })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "creating the command {command_id} must answer 200, got {reply:?}"
        );
    }

    /// `CreateThing`, so the account's registry holds a device of that name.
    async fn create_thing(&self, thing_name: &str) {
        let reply = self
            .call("POST", &format!("/things/{thing_name}"), Some(&json!({})))
            .await;
        assert_eq!(
            reply.status, 200,
            "creating the device {thing_name} must answer 200, got {reply:?}"
        );
    }

    /// Enqueue one execution against `thing_name` in the SHARED store, the way the Jobs data
    /// plane's start writes it.
    fn start_execution_against(&self, thing_name: &str, execution_id: &str, command_id: &str) {
        let command_arn = command_arn(command_id);
        let mut record = JobExecutionRecord::queued(
            execution_id.to_string(),
            thing_name.to_string(),
            Some(json!({ "commandArn": command_arn, "parameters": {} }).to_string()),
            now_epoch_seconds(),
        );
        record.command_arn = Some(command_arn);
        let store = self.engine.state::<JobExecutionStore>();
        let mut store = store.lock();
        store
            .try_insert_execution(record)
            .unwrap_or_else(|why| panic!("seeding execution {execution_id}: {why}"));
    }

    async fn list(&self, request: &Value) -> Reply {
        self.call("POST", "/command-executions", Some(request)).await
    }

    async fn list_with_query(&self, request: &Value, query: &str) -> Reply {
        self.call(
            "POST",
            &format!("/command-executions{query}"),
            Some(request),
        )
        .await
    }

    async fn get_execution(&self, execution_id: &str, target_arn: &str) -> Reply {
        self.call(
            "GET",
            &format!(
                "/command-executions/{execution_id}?targetArn={}",
                percent_encode(target_arn)
            ),
            None,
        )
        .await
    }

    async fn delete_execution(&self, execution_id: &str, target_arn: &str) -> Reply {
        self.call(
            "DELETE",
            &format!(
                "/command-executions/{execution_id}?targetArn={}",
                percent_encode(target_arn)
            ),
            None,
        )
        .await
    }
}

/// The ARN of a command of this account in [`REGION`].
fn command_arn(command_id: &str) -> String {
    format!("arn:aws:iot:{REGION}:{ACCOUNT_ID}:command/{command_id}")
}

/// The ARN of a thing of this account in [`REGION`].
fn thing_arn(thing_name: &str) -> String {
    format!("arn:aws:iot:{REGION}:{ACCOUNT_ID}:thing/{thing_name}")
}

/// The command the cases that need an existing one use.
const HELD_COMMAND: &str = "scope-reboot";

/// RULE: a listing that supplies both of two members the operation accepts only one of is
/// refused 400 `ValidationException` with the sentence naming that pair.
#[tokio::test]
async fn both_of_two_members_only_one_of_which_is_accepted_is_refused() {
    let emulator = Emulator::new();
    emulator.create_command(HELD_COMMAND).await;
    emulator.create_thing("scope-laser").await;

    let window = json!({ "after": "2026-01-01T00:00" });
    // The rows differ along which pair conflicts and what else the request carries, so the
    // sentence is the pair's own rather than one request's shape.
    let cases: Vec<(&str, Value, &str)> = vec![
        (
            "the two scopes, with a started window",
            json!({
                "commandArn": command_arn(HELD_COMMAND),
                "targetArn": thing_arn("scope-laser"),
                "startedTimeFilter": window,
            }),
            BOTH_SCOPES_MESSAGE,
        ),
        (
            "the two scopes, with a completed window",
            json!({
                "commandArn": command_arn(HELD_COMMAND),
                "targetArn": thing_arn("scope-laser"),
                "completedTimeFilter": window,
            }),
            BOTH_SCOPES_MESSAGE,
        ),
        (
            "the two scopes, naming a command the account does not hold",
            json!({
                "commandArn": command_arn("scope-command-nobody-created"),
                "targetArn": thing_arn("scope-laser"),
                "startedTimeFilter": window,
            }),
            BOTH_SCOPES_MESSAGE,
        ),
        (
            "the two time windows, both bounded",
            json!({
                "startedTimeFilter": window,
                "completedTimeFilter": window,
            }),
            BOTH_WINDOWS_MESSAGE,
        ),
        (
            "the two time windows, neither bounded",
            json!({ "startedTimeFilter": {}, "completedTimeFilter": {} }),
            BOTH_WINDOWS_MESSAGE,
        ),
        (
            "the two time windows, with one scope",
            json!({
                "commandArn": command_arn(HELD_COMMAND),
                "startedTimeFilter": window,
                "completedTimeFilter": { "before": "2026-02-01T00:00" },
            }),
            BOTH_WINDOWS_MESSAGE,
        ),
    ];

    for (case, request, expected) in cases {
        let refused = emulator.list(&request).await;
        assert_eq!(
            (refused.status, refused.code()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {refused:?}"
        );
        assert_eq!(
            refused.sentence(),
            expected,
            "case {case:?}: expected the sentence {expected:?}, got {:?}",
            refused.sentence()
        );
        assert!(
            refused.body.get("commandExecutions").is_none(),
            "case {case:?}: a refused listing lists nothing, got {:?}",
            refused.body
        );
    }
}

/// RULE: a listing that carries NEITHER time window is refused 400 `ValidationException`
/// naming the two members one of which is expected — whatever else it narrows by.
#[tokio::test]
async fn a_listing_with_no_time_window_is_refused() {
    let emulator = Emulator::new();
    emulator.create_command(HELD_COMMAND).await;
    emulator.create_thing("scope-laser").await;
    emulator.start_execution_against("scope-laser", "scope-exec-1", HELD_COMMAND);

    // The rows differ along what the unscoped listing DOES carry: nothing, each other
    // filter, the order, and the page size (bound in the query string rather than the body).
    let cases: Vec<(&str, Value, &str)> = vec![
        ("nothing at all", json!({}), ""),
        (
            "one command",
            json!({ "commandArn": command_arn(HELD_COMMAND) }),
            "",
        ),
        (
            "one device",
            json!({ "targetArn": thing_arn("scope-laser") }),
            "",
        ),
        ("one status", json!({ "status": "CREATED" }), ""),
        ("one namespace", json!({ "namespace": "AWS-IoT" }), ""),
        ("an order", json!({ "sortOrder": "ASCENDING" }), ""),
        ("a page size", json!({}), "?maxResults=1"),
    ];

    for (case, request, query) in cases {
        let refused = emulator.list_with_query(&request, query).await;
        assert_eq!(
            (refused.status, refused.code()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {refused:?}"
        );
        assert_eq!(
            refused.sentence(),
            NO_TIME_FILTER_MESSAGE,
            "case {case:?}: expected the sentence {NO_TIME_FILTER_MESSAGE:?}, got {:?}",
            refused.sentence()
        );
        assert!(
            refused.body.get("commandExecutions").is_none(),
            "case {case:?}: a refused listing lists nothing, got {:?}",
            refused.body
        );
    }

    // The same listing with one window is served: the refusal is about the missing window
    // and nothing else.
    let served = emulator
        .list(&json!({ "startedTimeFilter": {} }))
        .await;
    assert_eq!(
        (served.status, served.execution_ids()),
        (200, vec!["scope-exec-1".to_string()]),
        "a listing carrying one window lists the account's executions, got {served:?}"
    );
}

/// RULE: a listing scoped to a `commandArn` the account holds no command under is refused
/// 404 `ResourceNotFoundException` with the commands plane's sentence for the command id the
/// ARN carried; a command the account DOES hold answers 200, with an empty list while it has
/// no executions.
#[tokio::test]
async fn a_listing_scoped_to_an_absent_command_is_not_found() {
    let emulator = Emulator::new();
    emulator.create_command(HELD_COMMAND).await;

    // The rows span the form of the command id the ARN names (`CommandId`: len 1..64,
    // `^[a-zA-Z0-9_-]+$`) — a plain name, every admitted character class, the shortest and
    // the longest id — none of them a command this account holds.
    let longest = "c".repeat(64);
    let absent: [(&str, &str); 4] = [
        ("a plain name", "scope-command-nobody-created"),
        ("every admitted character class", "Cmd_9-x"),
        ("the shortest id the model admits", "c"),
        ("the longest id the model admits", longest.as_str()),
    ];

    for (case, command_id) in absent {
        for window in ["startedTimeFilter", "completedTimeFilter"] {
            let mut request = json!({ "commandArn": command_arn(command_id) });
            request[window] = json!({});
            let refused = emulator.list(&request).await;
            let expected = format!("Command {command_id} cannot be found.");
            assert_eq!(
                (refused.status, refused.code()),
                (404, "ResourceNotFoundException"),
                "case {case:?} with {window}: expected 404 ResourceNotFoundException, got \
                 {refused:?}"
            );
            assert_eq!(
                refused.sentence(),
                expected,
                "case {case:?} with {window}: expected the sentence {expected:?}, got {:?}",
                refused.sentence()
            );
            assert!(
                refused.body.get("commandExecutions").is_none(),
                "case {case:?} with {window}: a refused listing lists nothing, got {:?}",
                refused.body
            );
        }
    }

    // The other side of the distinction the 404 carries: a command the account holds and
    // that has no executions is an EMPTY list, not a refusal.
    let held = emulator
        .list(&json!({
            "commandArn": command_arn(HELD_COMMAND),
            "startedTimeFilter": {},
        }))
        .await;
    assert_eq!(
        (held.status, held.execution_ids()),
        (200, Vec::new()),
        "a command with no executions answers 200 and an empty list, got {held:?}"
    );
    assert!(
        held.body.get("commandExecutions").is_some(),
        "a selection nothing matches is an EMPTY list, not an absent member, got {:?}",
        held.body
    );

    // And once that command has an execution, the same listing reports it: the lookup gates
    // the listing without narrowing it.
    emulator.create_thing("scope-laser").await;
    emulator.start_execution_against("scope-laser", "scope-exec-1", HELD_COMMAND);
    let listed = emulator
        .list(&json!({
            "commandArn": command_arn(HELD_COMMAND),
            "startedTimeFilter": {},
        }))
        .await;
    assert_eq!(
        (listed.status, listed.execution_ids()),
        (200, vec!["scope-exec-1".to_string()]),
        "the held command's own execution must be listed, got {listed:?}"
    );
}

/// RULE: `status` filters the executions of a DEVICE, so a listing scoped to a command
/// instead is refused 400 `ValidationException` naming the status it was asked to filter by
/// — while the same status filter on a listing of a device, or of the whole account, is
/// served.
#[tokio::test]
async fn a_status_filter_is_refused_for_a_listing_scoped_to_a_command() {
    let emulator = Emulator::new();
    emulator.create_command(HELD_COMMAND).await;
    emulator.create_thing("scope-laser").await;
    emulator.start_execution_against("scope-laser", "scope-exec-1", HELD_COMMAND);

    // The rows span the `CommandExecutionStatus` values
    // (`smithy_query(query="shape",shape="CommandExecutionStatus")`: CREATED, FAILED,
    // IN_PROGRESS, REJECTED, SUCCEEDED, TIMED_OUT) and which window the listing carries, so
    // the sentence is the member's own rather than one status's.
    let statuses = [
        "CREATED",
        "FAILED",
        "IN_PROGRESS",
        "REJECTED",
        "SUCCEEDED",
        "TIMED_OUT",
    ];
    for status in statuses {
        for window in ["startedTimeFilter", "completedTimeFilter"] {
            let mut request = json!({
                "commandArn": command_arn(HELD_COMMAND),
                "status": status,
            });
            request[window] = json!({});
            let refused = emulator.list(&request).await;
            let expected = format!(
                "The command execution status {status} value was provided. Listing command \
                 executions for a command ARN does not support filtering by status."
            );
            assert_eq!(
                (refused.status, refused.code()),
                (400, "ValidationException"),
                "case {status:?} with {window}: expected 400 ValidationException, got \
                 {refused:?}"
            );
            assert_eq!(
                refused.sentence(),
                expected,
                "case {status:?} with {window}: expected the sentence {expected:?}, got {:?}",
                refused.sentence()
            );
        }

        // The same filter on a listing of ONE DEVICE is what the member is for, and on a
        // listing of the whole account it narrows every device's executions: both are
        // served.
        for (case, scope) in [
            ("one device", json!({ "targetArn": thing_arn("scope-laser") })),
            ("the whole account", json!({})),
        ] {
            let mut request = scope;
            request["status"] = json!(status);
            request["startedTimeFilter"] = json!({});
            let listed = emulator.list(&request).await;
            let expected: Vec<String> = if status == "CREATED" {
                vec!["scope-exec-1".to_string()]
            } else {
                Vec::new()
            };
            assert_eq!(
                (listed.status, listed.execution_ids()),
                (200, expected.clone()),
                "case {case:?} with status {status:?}: expected {expected:?}, got {listed:?}"
            );
        }
    }
}

/// RULE: a REPORT of one command execution answers from the execution store — an
/// `executionId` that names no execution of the device the `targetArn` names is the modelled
/// 404, whatever else the account holds of that device — while an ARN that can name no device
/// of the account stays the authorization refusal, and a REMOVAL keeps that refusal for a
/// device the account holds nothing of.
#[tokio::test]
async fn a_report_of_an_execution_nothing_is_stored_under_is_not_found() {
    let emulator = Emulator::new();
    emulator.create_command(HELD_COMMAND).await;
    emulator.create_thing("scope-registered").await;
    emulator.start_execution_against("scope-addressed", "scope-exec-1", HELD_COMMAND);

    // The rows span what the account holds of the device the ARN names: a registered thing,
    // a device only an execution addresses, a device holding the execution the reader asks
    // about, and a device of this account's own form the account holds nothing of at all.
    let absent_id = "scope-exec-nobody-started";
    let rows: [(&str, &str, &str); 4] = [
        (
            "a registered device holding no such execution",
            "scope-registered",
            absent_id,
        ),
        (
            "a device only an execution addresses, asked for another id",
            "scope-addressed",
            absent_id,
        ),
        (
            "a device of this account the registry does not hold and no execution addresses",
            "scope-nobody-created",
            absent_id,
        ),
        (
            "that same device, asked with another well-formed id",
            "scope-nobody-created",
            "scope_exec_2",
        ),
    ];

    for (case, thing_name, execution_id) in rows {
        let target = thing_arn(thing_name);
        let reported = emulator.get_execution(execution_id, &target).await;
        let expected = format!("Command execution {execution_id} cannot be found.");
        assert_eq!(
            (reported.status, reported.code()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected 404 ResourceNotFoundException, got {reported:?}"
        );
        assert_eq!(
            reported.sentence(),
            expected,
            "case {case:?}: expected the sentence {expected:?}, got {:?}",
            reported.sentence()
        );
    }

    // The execution that IS stored is reported, so the 404s above are about the id and not
    // about the reader refusing every read.
    let held = emulator
        .get_execution("scope-exec-1", &thing_arn("scope-addressed"))
        .await;
    assert_eq!(
        (
            held.status,
            held.body.get("executionId").and_then(Value::as_str)
        ),
        (200, Some("scope-exec-1")),
        "the stored execution must be reported, got {held:?}"
    );

    // An ARN that can name no device of the account at all names no execution of it either:
    // the REPORT answers its modelled not-found, this operation modelling no access-denied
    // error, while the REMOVAL — authorized against the device it deletes from — answers the
    // authorization refusal.
    let outside = format!("arn:aws:iot:{REGION}:111122223333:thing/scope-registered");
    let reported = emulator.get_execution(absent_id, &outside).await;
    assert_eq!(
        (reported.status, reported.code(), reported.sentence()),
        (
            404,
            "ResourceNotFoundException",
            format!("Command execution {absent_id} cannot be found.")
        ),
        "another account's ARN names no execution of this account, got {reported:?}"
    );
    let deleted = emulator.delete_execution(absent_id, &outside).await;
    assert_eq!(
        (deleted.status, deleted.code(), deleted.sentence().as_str()),
        (
            403,
            ACCESS_DENIED_ERROR_TYPE,
            "targetArn not found in account"
        ),
        "deleting through another account's ARN stays the authorization refusal, got \
         {deleted:?}"
    );

    // A REMOVAL is authorized against the device it deletes from, so a device of this
    // account's own form the account holds nothing of keeps that refusal there.
    let deleted = emulator
        .delete_execution(absent_id, &thing_arn("scope-nobody-created"))
        .await;
    assert_eq!(
        (deleted.status, deleted.code()),
        (403, ACCESS_DENIED_ERROR_TYPE),
        "deleting from a device the account holds nothing of stays the authorization \
         refusal, got {deleted:?}"
    );
    // While the same removal against a device the account holds something of is served, and
    // removes nothing it holds nothing of.
    let deleted = emulator
        .delete_execution(absent_id, &thing_arn("scope-registered"))
        .await;
    assert_eq!(
        deleted.status, 200,
        "deleting an id a held device holds nothing under answers 200, got {deleted:?}"
    );
}
