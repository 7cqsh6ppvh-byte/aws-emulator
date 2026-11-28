// SPDX-License-Identifier: CC0-1.0

//! Two more refusals whose message is AWS's own fixed wording, end to end over the
//! service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: SimpleWorkflowService.<Op>`) through the same `MultiServiceRouter` the
//! emulator mounts in production. The harness is the one `workflow_execution_lifecycle`
//! builds; this suite is a child of [`super`] because it asserts the same kind of rule
//! about two more faults.
//!
//! The rules every case here asserts:
//!
//! * A `nextPageToken` an operation cannot resolve to a position in the result it is
//!   paging is refused with HTTP 400 `ValidationException` whose whole message is the
//!   fixed text `Invalid token` — the same text from every paginated operation, with no
//!   part of the token, the operation, the addressed resource or the ordering in it. A
//!   token the operation DID issue still pages, so the refusal is not a constant.
//! * `DefaultUndefinedFault`'s whole message is the NAME of the parameter that has no
//!   value, with no prose around it — the same form `DomainAlreadyExistsFault` uses for
//!   the domain it names.
//!
//! Rows vary what the rules generalise over: which operation is paginated and which kind
//! of cursor it issues (an account-wide listing, a type listing, both visibility
//! listings, a history read, a decision poll), how the token is unusable (never issued,
//! an unknown ordering tag, a payload that is not a cursor at all, a genuine token
//! replayed under the other ordering, a genuine form naming a position the result does
//! not hold, and a token at the modelled `PageToken` maximum length), which of the four
//! defaultable parameters has no value, and whether the request or the registered
//! workflow type supplies the other three.

use serde_json::{json, Value};

use crate::workflow_execution_lifecycle::{
    error_code, merge, register_domain_body, string_at, Emulator,
};

/// The `ValidationException` message Amazon SWF refuses an unusable `nextPageToken`
/// with. Entirely fixed text: no token, no operation, no resource, nothing of the
/// request.
const INVALID_TOKEN: &str = "Invalid token";

/// The domain every row below is driven against.
const DOMAIN: &str = "page-token-domain";

/// A second domain, so an account-wide listing can issue a genuine token by paging.
const SECOND_DOMAIN: &str = "page-token-domain-2";

/// The workflow type the paged run is started with.
const WORKFLOW_TYPE: (&str, &str) = ("paged-wf", "1.0");

/// The task list that type's decision tasks wait in.
const DECIDER_LIST: &str = "paged-deciders";

/// The modelled maximum length of a `PageToken`
/// (`smithy_query(query="shape",shape="PageToken")`: `length 0..2048`), so a token this
/// long is the longest one a request may carry at all.
const MAX_PAGE_TOKEN: usize = 2048;

/// `oldestDate` is required on a visibility listing, and this is the oldest instant the
/// documented Unix-time form can name, so it excludes nothing.
const EPOCH_SECONDS: f64 = 0.0;

/// Call `operation` and require HTTP 400 `expected_code` with exactly `expected_message`.
async fn refused_with(
    emulator: &Emulator,
    case: &str,
    operation: &str,
    body: &Value,
    expected_code: &str,
    expected_message: &str,
) {
    let (status, parsed) = emulator.call(operation, body).await;
    assert_eq!(
        (
            status,
            error_code(&parsed).as_str(),
            parsed.get("message").and_then(Value::as_str),
        ),
        (400, expected_code, Some(expected_message)),
        "case {case:?}: expected {operation} to answer 400 {expected_code} naming \
         {expected_message:?}, got {status} with {parsed:?}"
    );
}

/// One paginated operation, and the request that pages it with `token`.
struct Paginated {
    operation: &'static str,
    body: Box<dyn Fn(&str) -> Value>,
}

/// Every paginated operation of this service that resolves a `nextPageToken` of its own,
/// each with the request that carries one. `run` is the execution the history read and
/// the decision poll address, so each row names a resource that EXISTS and the token is
/// the only thing wrong with it.
fn paginated(run: (String, String)) -> Vec<Paginated> {
    let (workflow_id, run_id) = run;
    vec![
        Paginated {
            operation: "ListDomains",
            body: Box::new(|token| {
                json!({ "registrationStatus": "REGISTERED", "nextPageToken": token })
            }),
        },
        Paginated {
            operation: "ListActivityTypes",
            body: Box::new(|token| {
                json!({
                    "domain": DOMAIN,
                    "registrationStatus": "REGISTERED",
                    "nextPageToken": token,
                })
            }),
        },
        Paginated {
            operation: "ListWorkflowTypes",
            body: Box::new(|token| {
                json!({
                    "domain": DOMAIN,
                    "registrationStatus": "REGISTERED",
                    "nextPageToken": token,
                })
            }),
        },
        Paginated {
            operation: "ListOpenWorkflowExecutions",
            body: Box::new(|token| {
                json!({
                    "domain": DOMAIN,
                    "startTimeFilter": { "oldestDate": EPOCH_SECONDS },
                    "nextPageToken": token,
                })
            }),
        },
        Paginated {
            operation: "ListClosedWorkflowExecutions",
            body: Box::new(|token| {
                json!({
                    "domain": DOMAIN,
                    "startTimeFilter": { "oldestDate": EPOCH_SECONDS },
                    "nextPageToken": token,
                })
            }),
        },
        Paginated {
            operation: "GetWorkflowExecutionHistory",
            body: Box::new(move |token| {
                json!({
                    "domain": DOMAIN,
                    "execution": { "workflowId": workflow_id, "runId": run_id },
                    "nextPageToken": token,
                })
            }),
        },
        Paginated {
            operation: "PollForDecisionTask",
            body: Box::new(|token| {
                json!({
                    "domain": DOMAIN,
                    "taskList": { "name": DECIDER_LIST },
                    "nextPageToken": token,
                })
            }),
        },
    ]
}

/// Register the two domains, a workflow type and one run, and return that run's
/// `(workflowId, runId)`.
async fn seed(emulator: &Emulator) -> (String, String) {
    for domain in [DOMAIN, SECOND_DOMAIN] {
        emulator
            .ok("seed", "RegisterDomain", &register_domain_body(domain, "7"))
            .await;
    }
    emulator
        .ok(
            "seed",
            "RegisterWorkflowType",
            &json!({
                "domain": DOMAIN,
                "name": WORKFLOW_TYPE.0,
                "version": WORKFLOW_TYPE.1,
                "defaultTaskList": { "name": DECIDER_LIST },
                "defaultTaskStartToCloseTimeout": "60",
                "defaultExecutionStartToCloseTimeout": "300",
                "defaultChildPolicy": "TERMINATE",
            }),
        )
        .await;
    let started = emulator
        .ok(
            "seed",
            "StartWorkflowExecution",
            &json!({
                "domain": DOMAIN,
                "workflowId": "wf-paged",
                "workflowType": { "name": WORKFLOW_TYPE.0, "version": WORKFLOW_TYPE.1 },
            }),
        )
        .await;
    ("wf-paged".to_string(), string_at(&started, "/runId"))
}

#[tokio::test]
async fn an_unusable_page_token_is_refused_with_the_same_fixed_message_everywhere() {
    let emulator = Emulator::new();
    let run = seed(&emulator).await;

    // A genuine token, issued by paging the account's domains one at a time. Replayed
    // under the OTHER ordering it addresses no position in that ordering, so it is as
    // unusable as a forged one — and it proves the rows below are refused for the
    // token and not for the request around it.
    let first_page = emulator
        .ok(
            "genuine token",
            "ListDomains",
            &json!({ "registrationStatus": "REGISTERED", "maximumPageSize": 1 }),
        )
        .await;
    let issued = string_at(&first_page, "/nextPageToken");
    let second_page = emulator
        .ok(
            "genuine token",
            "ListDomains",
            &json!({
                "registrationStatus": "REGISTERED",
                "maximumPageSize": 1,
                "nextPageToken": issued,
            }),
        )
        .await;
    assert_eq!(
        second_page
            .pointer("/domainInfos")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(1),
        "case \"genuine token\": the token the listing issued pages it, got {second_page:?}"
    );
    refused_with(
        &emulator,
        "a genuine token replayed under the other ordering",
        "ListDomains",
        &json!({
            "registrationStatus": "REGISTERED",
            "maximumPageSize": 1,
            "reverseOrder": true,
            "nextPageToken": issued,
        }),
        "ValidationException",
        INVALID_TOKEN,
    )
    .await;

    // Tokens no operation of this service ever issues. Each is unusable for a different
    // reason: plain text with no cursor in it, text that begins with a byte one ordering
    // tag starts with, a base64 payload with padding, an unknown ordering tag over a
    // hex-looking body, a bare digit, and one at the modelled `PageToken` maximum.
    let longest = "d".repeat(MAX_PAGE_TOKEN);
    let tokens: Vec<(&str, &str)> = vec![
        ("a token that is not a cursor", "not-a-real-token"),
        ("a token beginning with an ordering tag", "forged-continuation-marker"),
        ("a base64 payload", "c2ltMnJlYWwtbm90LWlzc3VlZA=="),
        ("an unknown ordering tag", "x6162"),
        ("a bare digit", "0"),
        ("a token at the modelled maximum length", longest.as_str()),
    ];

    for row in paginated(run) {
        for (case, token) in &tokens {
            let label = format!("{} / {case}", row.operation);
            refused_with(
                &emulator,
                &label,
                row.operation,
                &(row.body)(token),
                "ValidationException",
                INVALID_TOKEN,
            )
            .await;
        }
    }
}

#[tokio::test]
async fn a_history_token_naming_an_event_the_log_does_not_hold_is_refused_the_same_way() {
    // The other way one of these cursors goes stale: its FORM is the one the operation
    // issues, and the position it names is not in the result. The answer is the same
    // refusal, because what the caller holds is still a token this read cannot resume.
    let emulator = Emulator::new();
    let (workflow_id, run_id) = seed(&emulator).await;

    let paged = emulator
        .ok(
            "history paging",
            "GetWorkflowExecutionHistory",
            &json!({
                "domain": DOMAIN,
                "execution": { "workflowId": workflow_id, "runId": run_id },
                "maximumPageSize": 1,
            }),
        )
        .await;
    let issued = string_at(&paged, "/nextPageToken");
    // The ordering tag the read issued, over an event id this run's log cannot hold:
    // event ids are assigned from 1 upwards as the log grows.
    let unheld = format!(
        "{}999999",
        issued
            .chars()
            .take_while(|c| !c.is_ascii_digit())
            .collect::<String>()
    );
    for (case, token) in [
        ("a position the history does not hold", unheld.as_str()),
        ("the same token under the other ordering", issued.as_str()),
    ] {
        refused_with(
            &emulator,
            case,
            "GetWorkflowExecutionHistory",
            &json!({
                "domain": DOMAIN,
                "execution": { "workflowId": workflow_id, "runId": run_id },
                "maximumPageSize": 1,
                "reverseOrder": case == "the same token under the other ordering",
                "nextPageToken": token,
            }),
            "ValidationException",
            INVALID_TOKEN,
        )
        .await;
    }

    // And the token the read did issue still resumes it, under the ordering it was
    // issued for.
    let resumed = emulator
        .ok(
            "history paging",
            "GetWorkflowExecutionHistory",
            &json!({
                "domain": DOMAIN,
                "execution": { "workflowId": workflow_id, "runId": run_id },
                "maximumPageSize": 1,
                "nextPageToken": issued,
            }),
        )
        .await;
    assert_eq!(
        resumed.pointer("/events").and_then(Value::as_array).map(Vec::len),
        Some(1),
        "case \"history paging\": the issued token reads the next event, got {resumed:?}"
    );
}

/// One start that cannot resolve a parameter: the defaults its workflow type carries, the
/// members the request itself carries, and the member that is therefore undefined.
struct UndefinedCase {
    case: &'static str,
    workflow_type: (&'static str, &'static str),
    registered_defaults: Value,
    requested: Value,
    undefined: &'static str,
}

#[tokio::test]
async fn a_default_undefined_fault_names_the_parameter_and_nothing_else() {
    // The four parameters a start must resolve, each from the request or from the
    // workflow type's registered default — `taskList`, `taskStartToCloseTimeout`,
    // `executionStartToCloseTimeout` and `childPolicy`, the four the operation's own doc
    // lists ("The StartWorkflowExecution API action was called without the required
    // parameters set"). Each row leaves exactly one of them with no value anywhere, from
    // either side: the first three rows let the type default the others, the last two let
    // the REQUEST carry them instead, so the fault is about the parameter rather than
    // about where the others came from.
    let rows = [
        UndefinedCase {
            case: "no taskList anywhere",
            workflow_type: ("no-task-list", "1.0"),
            registered_defaults: json!({
                "defaultTaskStartToCloseTimeout": "60",
                "defaultExecutionStartToCloseTimeout": "300",
                "defaultChildPolicy": "TERMINATE",
            }),
            requested: json!({}),
            undefined: "taskList",
        },
        UndefinedCase {
            case: "no taskStartToCloseTimeout anywhere",
            workflow_type: ("no-task-timeout", "1.0"),
            registered_defaults: json!({
                "defaultTaskList": { "name": "undefined-list" },
                "defaultExecutionStartToCloseTimeout": "300",
                "defaultChildPolicy": "TERMINATE",
            }),
            requested: json!({}),
            undefined: "taskStartToCloseTimeout",
        },
        UndefinedCase {
            case: "no executionStartToCloseTimeout anywhere",
            workflow_type: ("no-execution-timeout", "2.5"),
            registered_defaults: json!({
                "defaultTaskList": { "name": "undefined-list" },
                "defaultTaskStartToCloseTimeout": "60",
                "defaultChildPolicy": "TERMINATE",
            }),
            requested: json!({}),
            undefined: "executionStartToCloseTimeout",
        },
        UndefinedCase {
            case: "no childPolicy anywhere",
            workflow_type: ("no-child-policy", "1.0"),
            registered_defaults: json!({
                "defaultTaskList": { "name": "undefined-list" },
                "defaultTaskStartToCloseTimeout": "60",
                "defaultExecutionStartToCloseTimeout": "300",
            }),
            requested: json!({}),
            undefined: "childPolicy",
        },
        UndefinedCase {
            case: "a type with no defaults at all, and a request carrying all but one",
            workflow_type: ("no-defaults", "1.0"),
            registered_defaults: json!({}),
            requested: json!({
                "taskList": { "name": "requested-list" },
                "taskStartToCloseTimeout": "60",
                "executionStartToCloseTimeout": "300",
            }),
            undefined: "childPolicy",
        },
        UndefinedCase {
            case: "a type with no defaults at all, and a request carrying nothing",
            workflow_type: ("no-defaults-either", "1.0"),
            registered_defaults: json!({}),
            requested: json!({}),
            undefined: "taskList",
        },
    ];

    let emulator = Emulator::new();
    emulator
        .ok(
            "undefined",
            "RegisterDomain",
            &register_domain_body("undefined-defaults", "7"),
        )
        .await;

    for row in &rows {
        let mut registration = json!({
            "domain": "undefined-defaults",
            "name": row.workflow_type.0,
            "version": row.workflow_type.1,
        });
        merge(&mut registration, row.registered_defaults.clone());
        emulator
            .ok(row.case, "RegisterWorkflowType", &registration)
            .await;

        let mut start = json!({
            "domain": "undefined-defaults",
            "workflowId": format!("wf-{}", row.workflow_type.0),
            "workflowType": { "name": row.workflow_type.0, "version": row.workflow_type.1 },
        });
        merge(&mut start, row.requested.clone());
        refused_with(
            &emulator,
            row.case,
            "StartWorkflowExecution",
            &start,
            "DefaultUndefinedFault",
            row.undefined,
        )
        .await;

        // The refused start stored nothing: the run it would have created does not exist,
        // so the visibility listing of the domain still reports none of these ids.
        let listed = emulator
            .ok(
                row.case,
                "ListOpenWorkflowExecutions",
                &json!({
                    "domain": "undefined-defaults",
                    "startTimeFilter": { "oldestDate": EPOCH_SECONDS },
                }),
            )
            .await;
        assert_eq!(
            listed.pointer("/executionInfos").and_then(Value::as_array),
            Some(&vec![]),
            "case {:?}: a refused start leaves the domain with no run, got {listed:?}",
            row.case
        );
    }

    // The control: with every parameter resolvable the same start succeeds, so the
    // refusals above are about the one undefined parameter and not about the request.
    emulator
        .ok(
            "every parameter defined",
            "StartWorkflowExecution",
            &json!({
                "domain": "undefined-defaults",
                "workflowId": "wf-defined",
                "workflowType": { "name": "no-defaults", "version": "1.0" },
                "taskList": { "name": "requested-list" },
                "taskStartToCloseTimeout": "60",
                "executionStartToCloseTimeout": "300",
                "childPolicy": "TERMINATE",
            }),
        )
        .await;
}
