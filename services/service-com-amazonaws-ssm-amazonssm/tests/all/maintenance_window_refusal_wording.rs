// SPDX-License-Identifier: CC0-1.0

//! The WORDS of the maintenance-window plane's refusals: the expression a clause quotes, the
//! order a member's clauses are stated in, whether a clause quotes what the caller sent,
//! where a constraint broken by a filter's values is stated, and the sentence a task id the
//! window does not hold is refused with.
//!
//! Five rules, each over a TABLE whose rows differ along what the rule generalises over —
//! the operation, the member, the shape's constraint classes, and how the submitted value
//! sits relative to each bound — rather than over the one request a recorded unit sent:
//!
//! 1. **A `@pattern` clause quotes the expression the service PUBLISHES for the member's
//!    shape**, which for every identifier and name of this plane is the model's text with
//!    the whole-value `^`…`$` pair it is written in.
//! 2. **A member outside SEVERAL constraints of its shape is stated against each of them,
//!    the EXPRESSION clause first** and the length bound it broke second.
//! 3. **No clause of these operations quotes the value the caller sent**, whatever
//!    constraint class it broke — an expression, a length bound, a numeric floor, an absent
//!    required member, or a constraint a collection's elements broke — while a sibling
//!    operation outside that set quotes it, so the decision belongs to the operation and the
//!    published expression and clause order belong to the shape.
//! 4. **A constraint broken by the ELEMENTS of a maintenance-window filter's values is ONE
//!    validation error, stated at the values member** with the element shape's whole band
//!    nested inside `Member must satisfy constraint: [ … ]` — never at a per-element path.
//! 5. **A `WindowTaskId` the addressed window holds no task for is refused by the KIND of
//!    resource and the id the request asked for**: `Maintenance window task <id> does not
//!    exist`, which is the window's own and the target's sentence in the same form, and
//!    which never carries the window's id.
//!
//! Every call goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router — and every task read back here was registered through
//! `RegisterTaskWithMaintenanceWindow` of this suite, so nothing passes on a response that
//! is not computed from persisted state.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::constraint_set_refusal_wording::{detected, pattern};
use crate::parameter_store::{call_in_region, error_code, error_message, router, REGION};

/// The expression the service publishes for a `MaintenanceWindowId`
/// (`smithy_query(query="shape",shape="MaintenanceWindowId")`), the pair included.
const WINDOW_ID_EXPRESSION: &str = "^mw-[0-9a-f]{17}$";

/// The expression the service publishes for the id of one of a window's parts — its
/// executions, their tasks and invocations, its registered targets and its registered tasks
/// all declare this one text
/// (`smithy_query(query="shape",shape="MaintenanceWindowTaskId")`), the pair included.
const WINDOW_UUID_EXPRESSION: &str =
    r"^[0-9a-fA-F]{8}\-[0-9a-fA-F]{4}\-[0-9a-fA-F]{4}\-[0-9a-fA-F]{4}\-[0-9a-fA-F]{12}$";

/// The expression the service publishes for a `MaintenanceWindowName`
/// (`smithy_query(query="shape",shape="MaintenanceWindowName")`), the pair included.
const WINDOW_NAME_EXPRESSION: &str = r"^[a-zA-Z0-9_\-.]{3,128}$";

/// The expression the service publishes for the version of the Automation runbook a window
/// TASK runs: the alternation every document version is held to, widened by the two document
/// review labels, and quoted without the pair the model writes around it.
const TASK_DOCUMENT_VERSION_EXPRESSION: &str =
    r"([$]LATEST|[$]DEFAULT|[$]APPROVED|[$]PENDING_REVIEW|^[1-9][0-9]*$)";

/// A `WindowId` of the published form that no create has minted, so a boundary refusal is
/// reached with nothing else about the request in question.
const A_WINDOW_ID: &str = "mw-0123456789abcdef0";

/// An id of the published 8-4-4-4-12 form that nothing has minted.
const A_WINDOW_UUID: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";

/// The greatest length `MaintenanceWindowFilterValue` admits
/// (`smithy_query(query="shape",shape="MaintenanceWindowFilterValues")`: the member targets
/// `MaintenanceWindowFilterValue`, `length 1..256`).
const MAX_FILTER_VALUE: usize = 256;

/// The band a maintenance-window filter's values are held to, as a clause nests it at the
/// values member.
fn filter_value_band() -> String {
    format!(
        "Member must satisfy constraint: [Member must have length less than or equal to \
         {MAX_FILTER_VALUE}, Member must have length greater than or equal to 1]"
    )
}

/// One clause about `path` with no value at all, which every refusal of this plane states.
fn valueless(path: &str, requirement: &str) -> String {
    format!("Value at '{path}' failed to satisfy constraint: {requirement}")
}

/// One clause about `path` quoting the value the request carried, which the operations
/// outside that set state.
fn quoting(value: &str, path: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{path}' failed to satisfy constraint: {requirement}")
}

/// The requirement clause for a value shorter than its member's floor.
fn at_least(length: usize) -> String {
    format!("Member must have length greater than or equal to {length}")
}

/// The requirement clause for a value longer than its member's ceiling.
fn at_most(length: usize) -> String {
    format!("Member must have length less than or equal to {length}")
}

/// Refuse `body` under `operation` and answer the message, asserting the status and the code
/// every boundary refusal of this service carries.
async fn refusal(case: &str, operation: &str, body: &Value) -> String {
    let router = router();
    let (status, response) = call_in_region(&router, REGION, operation, body).await;
    assert_eq!(
        status, 400,
        "case {case:?}: a broken constraint is refused with 400, got {status} {response}"
    );
    assert_eq!(
        error_code(&response),
        "ValidationException",
        "case {case:?}: the refusal is a ValidationException, got {response}"
    );
    error_message(&response)
}

/// A create of a window named `name` with `schedule`, every other required member minimal.
fn create_body(name: &str, schedule: &str) -> Value {
    json!({
        "Name": name,
        "Schedule": schedule,
        "Duration": 2,
        "Cutoff": 1,
        "AllowUnassociatedTargets": true,
    })
}

/// Create a window at this Region's endpoint and answer the id it minted.
async fn window(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, response) = call_in_region(
        router,
        REGION,
        "CreateMaintenanceWindow",
        &create_body(name, "cron(0 3 ? * SUN *)"),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the window this case needs must be created, got {status} {response}"
    );
    response["WindowId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a create reports a WindowId, got {response}"))
        .to_string()
}

/// RULES 1 and 2: the expression a clause quotes for each shape of this plane, and the order
/// the clauses of one member are stated in.
///
/// The rows span the five operations whose recorded refusals cover these members, every
/// identifier shape of the plane, the name a window carries, and a value INSIDE the shape's
/// length band (the expression alone), one SHORTER than it and one LONGER than it (the
/// expression, then the bound the value fell outside).
#[tokio::test]
async fn an_identifier_of_this_plane_states_the_published_expression_first() {
    let long_name = "a".repeat(129);
    let short_uuid = "0f1e2d3c-4b5a-6978-8796";
    let long_uuid = format!("{A_WINDOW_UUID}f");

    // (case, operation, body, the clauses the refusal states, in order)
    let rows: Vec<(&str, &str, Value, Vec<String>)> = vec![
        (
            "a window id of the declared length that is not the published form",
            "DeleteMaintenanceWindow",
            json!({ "WindowId": "mw-zzzzzzzzzzzzzzzzz" }),
            vec![valueless("windowId", &pattern(WINDOW_ID_EXPRESSION))],
        ),
        (
            "a window id shorter than the declared length",
            "DeleteMaintenanceWindow",
            json!({ "WindowId": "mw-abc" }),
            vec![
                valueless("windowId", &pattern(WINDOW_ID_EXPRESSION)),
                valueless("windowId", &at_least(20)),
            ],
        ),
        (
            "a window id longer than the declared length",
            "DeleteMaintenanceWindow",
            json!({ "WindowId": "mw-0123456789abcdef0123456789" }),
            vec![
                valueless("windowId", &pattern(WINDOW_ID_EXPRESSION)),
                valueless("windowId", &at_most(20)),
            ],
        ),
        (
            "a task id whose 36 characters are not all hexadecimal",
            "DeregisterTaskFromMaintenanceWindow",
            json!({ "WindowId": A_WINDOW_ID, "WindowTaskId": "g1b2c3d4-0000-4000-8000-000000000000" }),
            vec![valueless("windowTaskId", &pattern(WINDOW_UUID_EXPRESSION))],
        ),
        (
            "a task id shorter than the declared length",
            "DeregisterTaskFromMaintenanceWindow",
            json!({ "WindowId": A_WINDOW_ID, "WindowTaskId": short_uuid }),
            vec![
                valueless("windowTaskId", &pattern(WINDOW_UUID_EXPRESSION)),
                valueless("windowTaskId", &at_least(36)),
            ],
        ),
        (
            "a target id longer than the declared length",
            "DeregisterTargetFromMaintenanceWindow",
            json!({ "WindowId": A_WINDOW_ID, "WindowTargetId": long_uuid }),
            vec![
                valueless("windowTargetId", &pattern(WINDOW_UUID_EXPRESSION)),
                valueless("windowTargetId", &at_most(36)),
            ],
        ),
        (
            "an execution id that is neither the published form nor long enough",
            "CancelMaintenanceWindowExecution",
            json!({ "WindowExecutionId": "not-a-window-execution" }),
            vec![
                valueless("windowExecutionId", &pattern(WINDOW_UUID_EXPRESSION)),
                valueless("windowExecutionId", &at_least(36)),
            ],
        ),
        (
            "an invocation id of the declared length that is not the published form",
            "GetMaintenanceWindowExecutionTaskInvocation",
            json!({
                "WindowExecutionId": A_WINDOW_UUID,
                "TaskId": A_WINDOW_UUID,
                "InvocationId": "zzzzzzzz-0000-4000-8000-000000000000",
            }),
            vec![valueless("invocationId", &pattern(WINDOW_UUID_EXPRESSION))],
        ),
        (
            "the task id of an invocation listing, which is the same shape again",
            "DescribeMaintenanceWindowExecutionTaskInvocations",
            json!({ "WindowExecutionId": A_WINDOW_UUID, "TaskId": "not-a-task-id" }),
            vec![
                valueless("taskId", &pattern(WINDOW_UUID_EXPRESSION)),
                valueless("taskId", &at_least(36)),
            ],
        ),
        (
            "a window name inside the band whose characters the expression does not admit",
            "CreateMaintenanceWindow",
            create_body("my window", "cron(0 3 ? * SUN *)"),
            vec![valueless("name", &pattern(WINDOW_NAME_EXPRESSION))],
        ),
        (
            "a window name shorter than the band",
            "CreateMaintenanceWindow",
            create_body("ab", "cron(0 3 ? * SUN *)"),
            vec![
                valueless("name", &pattern(WINDOW_NAME_EXPRESSION)),
                valueless("name", &at_least(3)),
            ],
        ),
        (
            "a window name longer than the band",
            "CreateMaintenanceWindow",
            create_body(&long_name, "cron(0 3 ? * SUN *)"),
            vec![
                valueless("name", &pattern(WINDOW_NAME_EXPRESSION)),
                valueless("name", &at_most(128)),
            ],
        ),
    ];

    for (case, operation, body, clauses) in rows {
        let stated = refusal(case, operation, &body).await;
        let expected = detected(&clauses);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

/// RULE 3: no clause of these operations states the value the caller sent, whatever
/// constraint class the request broke — and the sibling operations outside that set quote it,
/// over the SAME shapes and the same published expressions.
#[tokio::test]
async fn the_refusals_of_this_plane_state_no_value() {
    let long_schedule = "x".repeat(257);

    // (case, operation, body, the clauses the refusal states, in order)
    let rows: Vec<(&str, &str, Value, Vec<String>)> = vec![
        (
            "an expression, on the window delete",
            "DeleteMaintenanceWindow",
            json!({ "WindowId": "mw-zzzzzzzzzzzzzzzzz" }),
            vec![valueless("windowId", &pattern(WINDOW_ID_EXPRESSION))],
        ),
        (
            // `MaintenanceWindowSchedule` is bounded by its length alone, so the schedule is
            // the member of this plane whose refusal is a length clause and nothing else.
            "a length bound, on the schedule a create states",
            "CreateMaintenanceWindow",
            create_body("valueless-schedule", &long_schedule),
            vec![valueless("schedule", &at_most(MAX_FILTER_VALUE))],
        ),
        (
            "a numeric floor, on the page size the schedule read asks for",
            "DescribeMaintenanceWindowSchedule",
            json!({ "MaxResults": 0 }),
            vec![valueless(
                "maxResults",
                "Member must have value greater than or equal to 1",
            )],
        ),
        (
            "a required member the request left out",
            "DeregisterTaskFromMaintenanceWindow",
            json!({ "WindowId": A_WINDOW_ID }),
            vec![valueless("windowTaskId", "Member must not be null")],
        ),
        (
            "a constraint the elements of a filter broke",
            "DescribeMaintenanceWindowExecutionTaskInvocations",
            json!({
                "WindowExecutionId": A_WINDOW_UUID,
                "TaskId": A_WINDOW_UUID,
                "Filters": [{ "Key": "STATUS", "Values": ["x".repeat(MAX_FILTER_VALUE + 1)] }],
            }),
            vec![valueless("filters.1.member.values", &filter_value_band())],
        ),
        (
            // The REGISTER of a window's target is outside that set and quotes the value it
            // refused, over the window id shape every row above is about: the published
            // expression and the clause order belong to the shape, and the value half to the
            // operation.
            "the same window id shape on an operation that quotes its values",
            "RegisterTargetWithMaintenanceWindow",
            json!({
                "WindowId": "mw-abc",
                "ResourceType": "INSTANCE",
                "Targets": [{ "Key": "InstanceIds", "Values": ["i-0123456789abcdef0"] }],
            }),
            vec![
                quoting("mw-abc", "windowId", &pattern(WINDOW_ID_EXPRESSION)),
                quoting("mw-abc", "windowId", &at_least(20)),
            ],
        ),
    ];

    for (case, operation, body, clauses) in rows {
        let stated = refusal(case, operation, &body).await;
        let expected = detected(&clauses);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

/// RULE 4: the band a maintenance-window filter's values are held to is stated ONCE at the
/// values member, over the two bounds of that band, one and two offending values, a later
/// filter position, and the two operations whose clause quotes the collection and withholds
/// it.
#[tokio::test]
async fn a_filter_values_band_is_stated_at_the_values_member() {
    let too_long = "x".repeat(MAX_FILTER_VALUE + 1);

    /// One well-formed filter, for the rows that refuse a LATER one.
    fn filter(key: &str, value: &str) -> Value {
        json!({ "Key": key, "Values": [value] })
    }

    // (case, operation, body, the one clause the refusal states)
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "one value past the band's ceiling",
            "DescribeMaintenanceWindowExecutionTaskInvocations",
            json!({
                "WindowExecutionId": A_WINDOW_UUID,
                "TaskId": A_WINDOW_UUID,
                "Filters": [filter("STATUS", &too_long)],
            }),
            valueless("filters.1.member.values", &filter_value_band()),
        ),
        (
            "an empty value, under the band's floor",
            "DescribeMaintenanceWindowExecutionTaskInvocations",
            json!({
                "WindowExecutionId": A_WINDOW_UUID,
                "TaskId": A_WINDOW_UUID,
                "Filters": [filter("STATUS", "")],
            }),
            valueless("filters.1.member.values", &filter_value_band()),
        ),
        (
            "TWO offending values, which are still one validation error",
            "DescribeMaintenanceWindowExecutionTaskInvocations",
            json!({
                "WindowExecutionId": A_WINDOW_UUID,
                "TaskId": A_WINDOW_UUID,
                "Filters": [{ "Key": "STATUS", "Values": [too_long.clone(), ""] }],
            }),
            valueless("filters.1.member.values", &filter_value_band()),
        ),
        (
            "an offending value in the SECOND filter, which keeps its position",
            "DescribeMaintenanceWindowExecutionTaskInvocations",
            json!({
                "WindowExecutionId": A_WINDOW_UUID,
                "TaskId": A_WINDOW_UUID,
                "Filters": [filter("STATUS", "SUCCESS"), filter("STATUS", &too_long)],
            }),
            valueless("filters.1.member.values", &filter_value_band())
                .replace("filters.1", "filters.2"),
        ),
        (
            // The describe of a WINDOW's tasks carries the same filter shape and quotes the
            // collection, so the grouping holds for every operation carrying it.
            "the same filter on an operation that quotes the collection",
            "DescribeMaintenanceWindowTasks",
            json!({
                "WindowId": A_WINDOW_ID,
                "Filters": [filter("WindowTaskId", "")],
            }),
            quoting("[]", "filters.1.member.values", &filter_value_band()),
        ),
    ];

    for (case, operation, body, clause) in rows {
        let stated = refusal(case, operation, &body).await;
        let expected = detected(&[clause]);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
        assert!(
            !stated.contains("values.1.member"),
            "case {case:?}: the clause names the values member, not an element, got {stated:?}"
        );
    }

    // The ceiling itself is not refused: the clause above is about the band and not about the
    // member. What the handler then answers is that read's own business — a value at the
    // ceiling is no invocation status, so the handler refuses it in its own words
    // (`all/maintenance_window_read_criteria.rs`), which states no band clause.
    let router = router();
    let at_the_ceiling = "x".repeat(MAX_FILTER_VALUE);
    let (status, response) = call_in_region(
        &router,
        REGION,
        "DescribeMaintenanceWindowExecutionTaskInvocations",
        &json!({
            "WindowExecutionId": A_WINDOW_UUID,
            "TaskId": A_WINDOW_UUID,
            "Filters": [filter("STATUS", &at_the_ceiling)],
        }),
    )
    .await;
    assert!(
        !error_message(&response).contains(&filter_value_band()),
        "case \"a value at the band's ceiling\": the band admits it, got {status} {response}"
    );
}

/// RULE 1 at a parameter whose expression is the service's own: the version of the Automation
/// runbook a window task runs is held to the alternation the service publishes for it, which
/// a clause quotes — and the versions that alternation admits and this model declares are
/// registered and read back.
#[tokio::test]
async fn a_task_automation_document_version_states_the_published_expression() {
    let router = router();
    let case = "an automation task's document version";
    let window_id = window(&router, case, "task-document-version").await;

    /// A register of an AUTOMATION task whose runbook version is `version`.
    fn register_body(window_id: &str, version: &str) -> Value {
        json!({
            "WindowId": window_id,
            "TaskArn": "AWS-RestartEC2Instance",
            "TaskType": "AUTOMATION",
            "Priority": 1,
            "TaskInvocationParameters": {
                "Automation": { "DocumentVersion": version },
            },
        })
    }

    // (case, the version the register states)
    let refused: &[(&str, &str)] = &[
        ("a dotted version, which is no version at all", "2.x"),
        ("a label outside the alternation", "$PREVIOUS"),
        ("a version number opening with a zero", "0123"),
    ];
    for (case, version) in refused {
        let stated = refusal(
            case,
            "RegisterTaskWithMaintenanceWindow",
            &register_body(&window_id, version),
        )
        .await;
        let expected = detected(&[valueless(
            "taskInvocationParameters.automation.documentVersion",
            &pattern(TASK_DOCUMENT_VERSION_EXPRESSION),
        )]);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }

    // (case, the version the register states)
    let served: &[(&str, &str)] = &[
        ("the latest version", "$LATEST"),
        ("the default version", "$DEFAULT"),
        ("a version number", "7"),
    ];
    for (case, version) in served {
        let (status, response) = call_in_region(
            &router,
            REGION,
            "RegisterTaskWithMaintenanceWindow",
            &register_body(&window_id, version),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a version the published expression admits is registered, got \
             {status} {response}"
        );
        let task_id = response["WindowTaskId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a register reports an id, got {response}"))
            .to_string();
        let (status, read) = call_in_region(
            &router,
            REGION,
            "GetMaintenanceWindowTask",
            &json!({ "WindowId": window_id, "WindowTaskId": task_id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the registered task must be readable, got {status} {read}"
        );
        assert_eq!(
            read["TaskInvocationParameters"]["Automation"]["DocumentVersion"].as_str(),
            Some(*version),
            "case {case:?}: the read reports the version the register stored, got {read}"
        );
    }
}

/// RULE 5: the sentence a `WindowTaskId` the addressed window holds no task for is refused
/// with, over the read and the update of a task, over an id nothing minted, an id another
/// window holds and an id a deregistration took — and the window's own sentence beside it,
/// so the two refusals stay distinct.
#[tokio::test]
async fn a_task_the_window_does_not_hold_is_refused_by_its_own_id() {
    let router = router();
    let case = "the task refusal sentence";
    let here = window(&router, case, "task-not-found-here").await;
    let elsewhere = window(&router, case, "task-not-found-elsewhere").await;

    let (status, response) = call_in_region(
        &router,
        REGION,
        "RegisterTaskWithMaintenanceWindow",
        &json!({
            "WindowId": elsewhere,
            "TaskArn": "AWS-RunShellScript",
            "TaskType": "RUN_COMMAND",
            "Priority": 1,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the sibling window's task must be registered, got {status} {response}"
    );
    let sibling_task = response["WindowTaskId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a register reports an id, got {response}"))
        .to_string();

    // The task of THIS window, registered and then deregistered, so one row addresses an id
    // a removal took.
    let (status, response) = call_in_region(
        &router,
        REGION,
        "RegisterTaskWithMaintenanceWindow",
        &json!({
            "WindowId": here,
            "TaskArn": "AWS-RunShellScript",
            "TaskType": "RUN_COMMAND",
            "Priority": 1,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: this window's task must be registered, got {status} {response}"
    );
    let removed_task = response["WindowTaskId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a register reports an id, got {response}"))
        .to_string();
    let (status, response) = call_in_region(
        &router,
        REGION,
        "DeregisterTaskFromMaintenanceWindow",
        &json!({ "WindowId": here, "WindowTaskId": removed_task }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the deregistration must be served, got {status} {response}"
    );

    /// The sentence a task id that names no task of the addressed window is refused with.
    fn task_does_not_exist(window_task_id: &str) -> String {
        format!("Maintenance window task {window_task_id} does not exist")
    }

    // (case, operation, the window the request names, the task it names, the message)
    let rows: Vec<(&str, &str, &str, &str, String)> = vec![
        (
            "an id no register minted, on the read",
            "GetMaintenanceWindowTask",
            here.as_str(),
            A_WINDOW_UUID,
            task_does_not_exist(A_WINDOW_UUID),
        ),
        (
            "an id a deregistration took, on the read",
            "GetMaintenanceWindowTask",
            here.as_str(),
            removed_task.as_str(),
            task_does_not_exist(&removed_task),
        ),
        (
            "an id another window of this Region holds, on the read",
            "GetMaintenanceWindowTask",
            here.as_str(),
            sibling_task.as_str(),
            task_does_not_exist(&sibling_task),
        ),
        (
            "an id no register minted, on the update",
            "UpdateMaintenanceWindowTask",
            here.as_str(),
            A_WINDOW_UUID,
            task_does_not_exist(A_WINDOW_UUID),
        ),
        (
            "an id another window holds, on the update",
            "UpdateMaintenanceWindowTask",
            here.as_str(),
            sibling_task.as_str(),
            task_does_not_exist(&sibling_task),
        ),
        (
            // The WINDOW is the other resource the request addresses, and its own sentence
            // names it: a request this one refuses never reaches the task sentence.
            "a window id no create minted, on the read",
            "GetMaintenanceWindowTask",
            A_WINDOW_ID,
            sibling_task.as_str(),
            format!("Maintenance window {A_WINDOW_ID} does not exist"),
        ),
    ];

    for (case, operation, window_id, window_task_id, message) in rows {
        let (status, response) = call_in_region(
            &router,
            REGION,
            operation,
            &json!({ "WindowId": window_id, "WindowTaskId": window_task_id }),
        )
        .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "DoesNotExistException"),
            "case {case:?}: expected the modelled refusal, got {status} {response}"
        );
        let stated = error_message(&response);
        assert_eq!(
            stated, message,
            "case {case:?}: expected {message:?}, got {stated:?}"
        );
        assert!(
            !stated.contains(window_id) || message.contains(window_id),
            "case {case:?}: the task sentence carries no window id, got {stated:?}"
        );
    }
}
