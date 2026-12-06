// SPDX-License-Identifier: CC0-1.0

//! WHAT A PROGRAM DELIVERED TO AN INSTANCE'S GUEST CAN BE WRITTEN AS: a shell program that
//! defines a FUNCTION and then names it, driven through the one seam a program of a guest runs
//! through (`run_in_instance_guest`, which is what the agent inside a guest delivers a script
//! to) after a launch over the service's own `ec2Query` wire.
//!
//! THE RULE: a function the program defines is a command of that program — "the function shall
//! be defined within the current shell execution environment" and is then "executed in the
//! current shell execution environment", with "the operands to the function … the positional
//! parameters for the duration of the function's execution" (POSIX, Function Definition
//! Command). So the body runs where it was defined: the words the invocation carried are its
//! `$1` onwards, what it writes is what the invocation wrote (which is what a command
//! substitution around it carries), a variable it sets is the program's own afterwards, and
//! `return` ends it with the status it names rather than ending the program. A program whose
//! commands all run reports no diagnostic at all, which is the other half of the rule: nothing
//! of it was left unperformed.
//!
//! Why it matters here: a client that reads one fact of a machine several times writes that
//! read ONCE, as a function, and calls it per fact. A session that performed nothing of the
//! definition answered such a program with empty values and no reason, so every measurement the
//! program was written to make came back about nothing.
//!
//! The rows differ along what the rule generalises over: how many words the invocation carries,
//! what the body is made of (a utility, the grammar's own control flow, another function), what
//! the invocation is read for (its output, the variable it left, the status it answered), how it
//! ends (falling off the end, or `return` with a status) and how many definitions the program
//! made of the same name. Two suites beside it own the other halves of the same rule: what an
//! invocation carrying a REDIRECTION does, and what `return` does where no function is running.
//!
//! Nothing here waits a fixed time: a launch owes its guest's boot at a stored instant, so the
//! suite LOOKS AGAIN until the guest can run a program or [`POLL_DEADLINE`] passes, and no
//! assertion is made about elapsed time.

use std::time::{Duration, Instant};

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, emulator};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The image the launch names: an id of the form EC2 issues that the account holds no image for,
/// so the launch runs under the facts of the image this crate publishes. Which image the machine
/// came from has no bearing on the program its guest runs.
const AMI: &str = "ami-0123456789abcdef0";

/// The instance type the launch names.
const INSTANCE_TYPE: &str = "t3.micro";

/// How long the suite keeps asking for the guest to come up, and how often it looks. Generous on
/// purpose — many times the span a launch owes its boot — so no case depends on how fast the host
/// runs.
const POLL_DEADLINE: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The status a shell answers for a program whose last command succeeded.
const SUCCEEDED: i32 = 0;

/// The status a shell answers for a command it could not run — "if a command is not found, the
/// exit status shall be 127" — which is what a form this session performs nothing of answers.
const COULD_NOT_RUN: i32 = 127;

/// A `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// Launch one instance and answer its id.
async fn launch(case: &str, router: &MultiServiceRouter) -> String {
    let (status, body) = call(
        router,
        REGION,
        "RunInstances",
        &[
            p("ImageId", AMI),
            p("InstanceType", INSTANCE_TYPE),
            p("MinCount", "1"),
            p("MaxCount", "1"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: RunInstances must be served, got {status} with {body}"
    );
    element(&body, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: RunInstances reported no instance: {body}"))
}

/// Look again until the guest of `instance_id` can run a program at all.
async fn until_the_guest_is_up(engine: &engine::InMemoryEngine, case: &str, instance_id: &str) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let up = {
            let state = ec2::state::service_state(engine).expect("the EC2 store");
            let mut store = state.lock();
            store.materialize_due_transitions();
            store.instance_guest_is_up(instance_id)
        };
        if up {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the guest of {instance_id} never came up"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Run `script` in the guest of `instance_id`, as `(the status it ended on, what it wrote, what
/// it reported it could not do)`.
fn in_guest(
    engine: &engine::InMemoryEngine,
    case: &str,
    instance_id: &str,
    script: &str,
) -> (i32, Vec<String>, Vec<String>) {
    let state = ec2::state::service_state(engine).expect("the EC2 store");
    let mut store = state.lock();
    let run = store
        .run_in_instance_guest(instance_id, &[script.to_string()])
        .unwrap_or_else(|| panic!("case {case:?}: the guest of {instance_id} must run a program"));
    (run.status, run.output, run.errors)
}

/// THE RULE, over the table of programs a function can be written and read in.
#[tokio::test]
async fn a_guest_performs_the_functions_the_program_delivered_to_it_defines() {
    let case = "a booted guest running a program that defines functions";
    let (router, engine) = emulator();
    let instance_id = launch(case, &router).await;
    until_the_guest_is_up(&engine, case, &instance_id).await;

    // (the case, the program, what it must write, the status it must end on)
    let rows: [(&str, &str, &[&str], i32); 9] = [
        (
            "a function the program names with no words",
            "greet() { echo hello; }\ngreet",
            &["hello"],
            SUCCEEDED,
        ),
        (
            "a function reading the words the invocation carried",
            "show() { echo \"$1-$2 of $#\"; }\nshow alpha beta",
            &["alpha-beta of 2"],
            SUCCEEDED,
        ),
        (
            "a function whose body is the grammar's own control flow",
            "count() { for n in 1 2 3; do echo \"n=$n\"; done; }\ncount",
            &["n=1", "n=2", "n=3"],
            SUCCEEDED,
        ),
        (
            "a function whose body branches on the word it was given",
            "kind() { if [ \"$1\" = up ]; then echo RISING; else echo FALLING; fi; }\n\
             kind up\nkind down",
            &["RISING", "FALLING"],
            SUCCEEDED,
        ),
        (
            "a variable the function set, read by the program after it",
            "pick() { picked=$1; }\npick gamma\necho \"picked=$picked\"",
            &["picked=gamma"],
            SUCCEEDED,
        ),
        (
            "a function whose output is substituted into a word",
            "answer() { echo 42; }\necho \"value=$(answer)\"",
            &["value=42"],
            SUCCEEDED,
        ),
        (
            "a function ended by return with the status it names",
            "stop() { echo before; return 7; echo after; }\nstop\necho \"status=$?\"",
            &["before", "status=7"],
            SUCCEEDED,
        ),
        (
            "a function defined twice, the later definition being the one that runs",
            "version() { echo first; }\nversion() { echo second; }\nversion",
            &["second"],
            SUCCEEDED,
        ),
        (
            "a function calling another function",
            "inner() { echo \"inner $1\"; }\nouter() { inner \"$1-x\"; }\nouter y",
            &["inner y-x"],
            SUCCEEDED,
        ),
    ];

    for (row, script, expected, status) in rows {
        let (answered, written, reported) = in_guest(&engine, row, &instance_id, script);
        assert_eq!(
            written,
            expected
                .iter()
                .map(|line| (*line).to_string())
                .collect::<Vec<String>>(),
            "case {row:?}: expected the program to write {expected:?}, got {written:?} with \
             {reported:?}"
        );
        assert!(
            reported.is_empty(),
            "case {row:?}: a program whose commands all run reports nothing it could not do, \
             got {reported:?}"
        );
        assert_eq!(
            answered, status,
            "case {row:?}: expected the program to end on {status}, got {answered} with \
             {written:?}"
        );
    }
}

/// THE RULE for an invocation carrying a REDIRECTION: its standard output is redirected the way
/// any command's is — what the body wrote lands in the file of the machine the invocation named —
/// and an invocation redirecting any OTHER descriptor is a form the session performs nothing of,
/// which says so rather than answering success for a file nothing wrote.
///
/// Both halves matter to the same client: a program that collects what a function wrote into a
/// file and carries that file somewhere must find the file written, and one whose form this
/// emulator does not perform must be able to tell that from a function that wrote nothing.
#[tokio::test]
async fn a_redirected_function_invocation_writes_its_file_or_says_it_was_not_performed() {
    let case = "a guest running a redirected function invocation";
    let (router, engine) = emulator();
    let instance_id = launch(case, &router).await;
    until_the_guest_is_up(&engine, case, &instance_id).await;

    // The standard output of the invocation reaches the file, and the program reads it back out
    // of the machine's own tree.
    let case = "an invocation whose standard output is redirected into a file";
    let (answered, written, reported) = in_guest(
        &engine,
        case,
        &instance_id,
        "keep() { echo kept; }\nkeep > /tmp/kept\ncat /tmp/kept",
    );
    assert_eq!(
        written,
        vec!["kept".to_string()],
        "case {case:?}: expected the file to hold what the body wrote, got {written:?} with \
         {reported:?}"
    );
    assert_eq!(
        (answered, reported.is_empty()),
        (SUCCEEDED, true),
        "case {case:?}: expected the program to succeed with nothing reported, got {answered} \
         and {reported:?}"
    );

    // ... and the descriptor the session does not thread into the body: nothing of the
    // invocation is performed, it says why, and the status is the one a shell answers for a
    // command it could not run.
    let case = "an invocation redirecting its standard input, which is not performed";
    let (answered, written, reported) = in_guest(
        &engine,
        case,
        &instance_id,
        "keep() { echo kept; }\nprintf 'x' > /tmp/in\nkeep < /tmp/in\necho \"status=$?\"",
    );
    assert_eq!(
        written,
        vec![format!("status={COULD_NOT_RUN}")],
        "case {case:?}: expected nothing of the invocation to be performed and the status a \
         shell answers for a command it could not run, got {written:?} with {reported:?}"
    );
    assert!(
        !reported.is_empty(),
        "case {case:?}: expected the session to say why it performed nothing of the invocation, \
         got {reported:?}"
    );
    assert_eq!(
        answered, SUCCEEDED,
        "case {case:?}: expected the program itself to end on its last command's status, got \
         {answered} with {written:?}"
    );
}

/// THE RULE the other way round: `return` returns from a FUNCTION, so one performed where no
/// function is running returns from nothing — the shell says so and the program goes on, which
/// is what tells a client that the line did nothing from one that returned a status.
#[tokio::test]
async fn return_where_no_function_is_running_is_the_shells_own_usage_failure() {
    let case = "return where no function is running";
    let (router, engine) = emulator();
    let instance_id = launch(case, &router).await;
    until_the_guest_is_up(&engine, case, &instance_id).await;

    let (answered, written, reported) = in_guest(
        &engine,
        case,
        &instance_id,
        "return 4\necho \"after=$?\"",
    );
    assert_eq!(
        written,
        vec!["after=1".to_string()],
        "case {case:?}: expected the usage failure's own status rather than the one it named, \
         got {written:?} with {reported:?}"
    );
    assert!(
        reported.iter().any(|line| line.contains("return")),
        "case {case:?}: expected the shell to say which built-in could not do that, got \
         {reported:?}"
    );
    assert_eq!(
        answered, SUCCEEDED,
        "case {case:?}: expected the program itself to end on its last command's status, got \
         {answered} with {written:?}"
    );
}
