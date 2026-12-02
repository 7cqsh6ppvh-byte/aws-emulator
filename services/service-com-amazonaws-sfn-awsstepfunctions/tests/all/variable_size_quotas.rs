// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the three quotas the variables a state ASSIGNS are held to,
//! driven over this service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`.
//!
//! RULE: a variable is data the EXECUTION holds on past the state that wrote it, so an
//! `Assign` is held to three quotas — one value's own size, the sizes of the values ONE
//! STATE assigns together, and the sizes of the values the execution holds IN SCOPE
//! together — each measured over the bytes a value's JSON serialization takes, quotes and
//! separators included, and each reported with `States.DataLimitExceeded` and a sentence
//! of its own naming the variable, the state, the bytes assigned and the overage the quota
//! was passed by. A figure exactly AT a quota is inside it. The execution-wide quota is
//! measured over what the scope HOLDS, so assigning a name a second value and leaving a
//! `Map` iteration both free the space those values held, however much a run assigns in
//! total.
//!
//! The rows differ along what the rule generalises over: which quota the assignment
//! passes, by how much, the FORM of the value (a string, an array around one), how many
//! members the block declares, which query language the block is written in, and — for the
//! execution-wide quota — whether the gross bytes a run assigns are held in scope or freed.
//!
//! The harness (`Emulator`, `create_machine`, `start_execution`, `string`) is
//! `tests/all/state_machine_lifecycle.rs`'s; `tests/all/main.rs` declares every suite of
//! this target, so it is reached through `crate::state_machine_lifecycle`. The `Assign`
//! block's own semantics are `tests/all/jsonpath_variables.rs`' and
//! `tests/all/jsonata_variable_scope.rs`' rules.

use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use service_com_amazonaws_sfn_awsstepfunctions::state::asl::{
    DATA_LIMIT_ERROR, MAX_EXECUTION_VARIABLE_BYTES, MAX_STATE_VARIABLE_BYTES, MAX_VARIABLE_BYTES,
};

use crate::state_machine_lifecycle::{
    create_machine, describe_execution, start_execution, string, Emulator, ROLE_ARN,
};

/// How long a row waits for an asynchronous execution to reach a terminal status:
/// generous, because what it waits for is this emulator's own settle delay and not the
/// host's speed. A ceiling on patience, never a span a row counts on.
const TERMINAL_DEADLINE: Duration = Duration::from_secs(120);

/// How long a row waits between two looks at an execution's status.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The bytes a JSON string of `characters` ASCII characters serialises to: the characters
/// themselves and the two quotes around them.
fn quoted(characters: usize) -> usize {
    characters + 2
}

/// A JSONata expression building a string of `characters` `x`s — the language's own
/// padding function — so the bytes a row is about are built by the definition rather than
/// sent with the request.
fn padded(characters: usize) -> String {
    format!("{{% $pad('', {characters}, 'x') %}}")
}

/// The same string wrapped in a one-element array, for a row whose value is not a string:
/// its serialization is the string's plus the two brackets.
fn padded_array(characters: usize) -> String {
    format!("{{% [$pad('', {characters}, 'x')] %}}")
}

/// AWS's sentence for a value past the per-variable quota.
fn variable_size_exceeded(variable: &str, state: &str, bytes: usize) -> String {
    format!(
        "Variable size limit exceeded. Variable '{variable}' in state '{state}' was assigned \
         {bytes} bytes."
    )
}

/// AWS's sentence for a block past the per-state quota.
fn state_total_exceeded(variable: &str, state: &str, bytes: usize, over: usize) -> String {
    format!(
        "State total variable size limit exceeded. Variable '{variable}' in state '{state}' was \
         assigned {bytes} bytes, which caused the size of variables assigned in the state to \
         exceed its limit by {over} bytes."
    )
}

/// AWS's sentence for an assignment that would leave more than the execution quota in
/// scope.
fn execution_total_exceeded(state: &str, over: usize) -> String {
    format!(
        "Execution total variable size limit exceeded. State '{state}' assigned variables that \
         exceed the total execution limit by {over} bytes."
    )
}

/// Run `states` as an EXPRESS state machine written in JSONata and answer what its
/// synchronous start reported: the whole outcome comes back in the call, so a row about a
/// failure reads the status, the error and the cause off one response.
async fn ran_sync(emulator: &Emulator, case: &str, name: &str, start_at: &str, states: Value) -> Value {
    let definition = json!({
        "QueryLanguage": "JSONata",
        "StartAt": start_at,
        "States": states,
    });
    let created = emulator
        .ok(
            "CreateStateMachine",
            &json!({
                "name": name,
                "definition": definition.to_string(),
                "roleArn": ROLE_ARN,
                "type": "EXPRESS",
            }),
        )
        .await;
    let answered = emulator
        .ok(
            "StartSyncExecution",
            &json!({
                "stateMachineArn": string(&created, "stateMachineArn"),
                "name": "only",
                "input": "{}",
            }),
        )
        .await;
    assert!(
        answered.get("status").is_some(),
        "case {case:?}: expected a terminal status in {answered}"
    );
    answered
}

/// Run a JSONPath `definition` over `input` as a STANDARD state machine and answer its
/// terminal record: the other query language's `Assign` is held to the same quotas.
async fn ran(emulator: &Emulator, case: &str, name: &str, definition: &Value, input: &str) -> Value {
    let machine = create_machine(emulator, name, &definition.to_string()).await;
    let execution = start_execution(emulator, &machine, "only", input).await;
    let deadline = Instant::now() + TERMINAL_DEADLINE;
    loop {
        let described = describe_execution(emulator, &execution).await;
        if string(&described, "status") != "RUNNING" {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected a terminal status within {TERMINAL_DEADLINE:?}, last saw \
             {described}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// What a row expects of the run it drove: `None` for one that must SUCCEED, and the
/// cause for one the quota must stop.
fn assert_outcome(case: &str, reported: &Value, expected: Option<&str>) {
    let outcome = (
        reported.get("status").and_then(Value::as_str),
        reported.get("error").and_then(Value::as_str),
        reported.get("cause").and_then(Value::as_str),
    );
    match expected {
        None => assert_eq!(
            (outcome.0, outcome.1),
            (Some("SUCCEEDED"), None),
            "case {case:?}: expected the run to succeed, got {reported}"
        ),
        Some(cause) => assert_eq!(
            outcome,
            (Some("FAILED"), Some(DATA_LIMIT_ERROR), Some(cause)),
            "case {case:?}: expected FAILED/{DATA_LIMIT_ERROR} with {cause:?}, got {reported}"
        ),
    }
}

/// One row of the per-variable table: the case, the `Assign` block one `Pass` state
/// carries, and the cause the quota stops it with (`None` for a value inside it).
struct OneVariable {
    case: &'static str,
    assign: Value,
    expected: Option<String>,
}

/// The name the single-state rows assign in, and the state that assigns it.
const VARIABLE: &str = "one";
/// See [`VARIABLE`].
const STATE: &str = "PassState";

/// ONE variable's value is held to the per-variable quota, and the cause states the size
/// of the value that was assigned.
#[tokio::test]
async fn one_variables_value_is_held_to_the_per_variable_quota() {
    // The quota is a boundary a caller may sit exactly on, so the table runs the figure
    // AT it, one byte past it, and well past it.
    let rows = vec![
        OneVariable {
            case: "a string of exactly the per-variable quota",
            assign: json!({ VARIABLE: padded(MAX_VARIABLE_BYTES - 2) }),
            expected: None,
        },
        OneVariable {
            case: "a string one byte past the quota",
            assign: json!({ VARIABLE: padded(MAX_VARIABLE_BYTES - 1) }),
            expected: Some(variable_size_exceeded(
                VARIABLE,
                STATE,
                quoted(MAX_VARIABLE_BYTES - 1),
            )),
        },
        OneVariable {
            case: "a string of twice the quota",
            assign: json!({ VARIABLE: padded(MAX_VARIABLE_BYTES * 2) }),
            expected: Some(variable_size_exceeded(
                VARIABLE,
                STATE,
                quoted(MAX_VARIABLE_BYTES * 2),
            )),
        },
        OneVariable {
            // Not a string: the two brackets of the array around it are part of what the
            // value serialises to, so a string that fits takes the array past the quota.
            case: "an array around a string of exactly the quota",
            assign: json!({ VARIABLE: padded_array(MAX_VARIABLE_BYTES - 2) }),
            expected: Some(variable_size_exceeded(
                VARIABLE,
                STATE,
                MAX_VARIABLE_BYTES + 2,
            )),
        },
        OneVariable {
            case: "an array around a string that leaves room for its brackets",
            assign: json!({ VARIABLE: padded_array(MAX_VARIABLE_BYTES - 4) }),
            expected: None,
        },
    ];

    let emulator = Emulator::new();
    for (index, row) in rows.into_iter().enumerate() {
        let OneVariable {
            case,
            assign,
            expected,
        } = row;
        let reported = ran_sync(
            &emulator,
            case,
            &format!("one-variable-{index}"),
            STATE,
            json!({ STATE: { "Type": "Pass", "Assign": assign, "End": true } }),
        )
        .await;
        assert_outcome(case, &reported, expected.as_deref());
    }
}

/// One row of the per-state table: the case, the characters each member of the block
/// pads to, and the member the quota stops the block at (`None` for a block inside it).
struct OneState {
    case: &'static str,
    widths: Vec<usize>,
    stopped_at: Option<&'static str>,
}

/// The members the per-state rows assign, in the order a block evaluates them.
const MEMBERS: [&str; 3] = ["a", "b", "c"];

/// The variables ONE STATE assigns are held to the per-state quota together, and the
/// cause names the member that took the block past it, that member's own size and the
/// overage.
#[tokio::test]
async fn the_variables_one_state_assigns_are_held_to_the_state_quota() {
    let rows = vec![
        OneState {
            // Two halves that fill the quota exactly: nothing is over.
            case: "two members filling the state quota exactly",
            widths: vec![
                MAX_STATE_VARIABLE_BYTES / 2 - 2,
                MAX_STATE_VARIABLE_BYTES / 2 - 2,
            ],
            stopped_at: None,
        },
        OneState {
            case: "two members whose second takes the block one byte past the quota",
            widths: vec![
                MAX_STATE_VARIABLE_BYTES / 2 - 2,
                MAX_STATE_VARIABLE_BYTES / 2 - 1,
            ],
            stopped_at: Some("b"),
        },
        OneState {
            case: "two members each inside the per-variable quota but far past the state's",
            widths: vec![150_000, 150_000],
            stopped_at: Some("b"),
        },
        OneState {
            // A third member cannot rescue a block already over, and the FIRST member
            // past the quota is the one the cause names.
            case: "three members whose third would be needed to pass the quota",
            widths: vec![100_000, 100_000, 100_000],
            stopped_at: Some("c"),
        },
    ];

    let emulator = Emulator::new();
    for (index, row) in rows.into_iter().enumerate() {
        let OneState {
            case,
            widths,
            stopped_at,
        } = row;
        let mut assign = Map::new();
        for (member, width) in MEMBERS.iter().zip(widths.iter()) {
            assign.insert((*member).to_string(), json!(padded(*width)));
        }
        let expected = stopped_at.map(|member| {
            let at = MEMBERS
                .iter()
                .position(|name| name == &member)
                .expect("the member is one of the three");
            let assigned: usize = widths[..=at].iter().map(|width| quoted(*width)).sum();
            state_total_exceeded(
                member,
                STATE,
                quoted(widths[at]),
                assigned - MAX_STATE_VARIABLE_BYTES,
            )
        });
        let reported = ran_sync(
            &emulator,
            case,
            &format!("state-total-{index}"),
            STATE,
            json!({ STATE: { "Type": "Pass", "Assign": Value::Object(assign), "End": true } }),
        )
        .await;
        assert_outcome(case, &reported, expected.as_deref());
    }
}

/// The other query language's `Assign` is held to the same per-state quota, with the same
/// sentence: the block is a payload template there, so the values come from the execution
/// input rather than from an expression.
#[tokio::test]
async fn a_jsonpath_block_is_held_to_the_same_state_quota() {
    // Two copies of one input member, which together pass the quota by two bytes.
    let half = MAX_STATE_VARIABLE_BYTES / 2 - 1;
    let input = json!({ "big": "x".repeat(half) }).to_string();
    let case = "a JSONPath block assigning two copies of one input member";
    let definition = json!({
        "StartAt": STATE,
        "States": {
            STATE: {
                "Type": "Pass",
                "Assign": { "a.$": "$.big", "b.$": "$.big" },
                "End": true,
            },
        },
    });
    let emulator = Emulator::new();
    let reported = ran(&emulator, case, "jsonpath-state-total", &definition, &input).await;
    let expected = state_total_exceeded(
        "b",
        STATE,
        quoted(half),
        quoted(half) * 2 - MAX_STATE_VARIABLE_BYTES,
    );
    assert_outcome(case, &reported, Some(&expected));
}

/// How many states of cap-sized variables fill the execution-wide quota exactly.
const STATES_THAT_FILL_THE_SPACE: usize = MAX_EXECUTION_VARIABLE_BYTES / MAX_VARIABLE_BYTES;

/// The state that assigns the `index`th variable, named so the cause can be read against
/// the definition.
fn state_name(index: usize) -> String {
    format!("S{index}")
}

/// A chain of `count` `Pass` states, each assigning `assign(index)`, the last ending the
/// run: the shape every execution-wide row drives.
fn chain(count: usize, assign: impl Fn(usize) -> Value) -> Value {
    let mut states = Map::new();
    for index in 1..=count {
        let mut state = Map::new();
        state.insert("Type".to_string(), json!("Pass"));
        state.insert("Assign".to_string(), assign(index));
        if index == count {
            state.insert("End".to_string(), json!(true));
        } else {
            state.insert("Next".to_string(), json!(state_name(index + 1)));
        }
        states.insert(state_name(index), Value::Object(state));
    }
    Value::Object(states)
}

/// The variables an execution holds IN SCOPE are held to the execution-wide quota, which
/// the states before the first one past it fill exactly.
#[tokio::test]
async fn the_variables_an_execution_holds_in_scope_are_held_to_the_execution_quota() {
    let over_by_one_value = STATES_THAT_FILL_THE_SPACE + 1;
    // (case, how many states the run has, what the last one assigns, the overage)
    let rows: Vec<(&str, usize, Value, usize)> = vec![
        (
            "one state past the states that fill the space, assigning an empty string",
            over_by_one_value,
            json!({ "last": "{% '' %}" }),
            quoted(0),
        ),
        (
            "one state past them, assigning another cap-sized value",
            over_by_one_value,
            json!({ "last": padded(MAX_VARIABLE_BYTES - 2) }),
            MAX_VARIABLE_BYTES,
        ),
    ];

    for (index, (case, count, last, over)) in rows.into_iter().enumerate() {
        let emulator = Emulator::new();
        let last_state = state_name(count);
        let states = chain(count, |at| {
            if at == count {
                last.clone()
            } else {
                json!({ format!("v{at}"): padded(MAX_VARIABLE_BYTES - 2) })
            }
        });
        let reported = ran_sync(
            &emulator,
            case,
            &format!("execution-total-{index}"),
            &state_name(1),
            states,
        )
        .await;
        assert_outcome(
            case,
            &reported,
            Some(&execution_total_exceeded(&last_state, over)),
        );
    }
}

/// The same quota is measured over what the scope HOLDS, so a run that assigns far more
/// than it in total stays inside it whenever the values are freed: by assigning ONE name
/// again, and by leaving the `Map` iteration that assigned it.
#[tokio::test]
async fn reassigning_a_name_and_leaving_a_map_iteration_free_the_space() {
    // Gross bytes well past the quota in both rows: the same cap-sized value assigned
    // once per state, and once per iteration.
    let count = STATES_THAT_FILL_THE_SPACE + 2;
    let case = "one name assigned a cap-sized value in every state of a long chain";
    let emulator = Emulator::new();
    let reported = ran_sync(
        &emulator,
        case,
        "reassigned-one-name",
        &state_name(1),
        chain(count, |_| json!({ "held": padded(MAX_VARIABLE_BYTES - 2) })),
    )
    .await;
    assert_outcome(case, &reported, None);

    let case = "a cap-sized value assigned inside every iteration of a Map";
    let emulator = Emulator::new();
    let items: Vec<usize> = (1..=count).collect();
    let reported = ran_sync(
        &emulator,
        case,
        "map-local-variables",
        "Fan",
        json!({
            "Fan": {
                "Type": "Map",
                "Items": json!(items),
                "ItemProcessor": {
                    "ProcessorConfig": { "Mode": "INLINE" },
                    "StartAt": "Inner",
                    "States": {
                        "Inner": {
                            "Type": "Pass",
                            "Assign": { "local": padded(MAX_VARIABLE_BYTES - 2) },
                            "Output": "{% $states.input %}",
                            "End": true,
                        },
                    },
                },
                "End": true,
            },
        }),
    )
    .await;
    assert_outcome(case, &reported, None);
}
