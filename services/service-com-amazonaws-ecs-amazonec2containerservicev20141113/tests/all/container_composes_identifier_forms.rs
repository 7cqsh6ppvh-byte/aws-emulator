// SPDX-License-Identifier: CC0-1.0

//! What a container's program composes an IDENTIFIER and a STAMP out of, driven end to end
//! through `RunTask`/`DescribeTasks`.
//!
//! RULE: a container runs the argument vector its definition states
//! (`ContainerDefinition$entryPoint` / `$command`) and `Container$exitCode` is "the exit code
//! returned from the container", so it is the status the program that vector ended with. A
//! program that has to publish a value in a FORM — an identifier of a fixed number of
//! hexadecimal digits, a stamp with its sub-second part — composes it out of the three
//! facilities its environment states that form in: `printf`, whose conversion specification
//! names the base, the field width and the padding the value takes; `od`, which writes the
//! BYTES it is handed as the numbers its type names, and so renders bytes that are no text as
//! text; and `date`, which writes the instant it ran at in the form the invocation asked for,
//! the nanoseconds among its specifiers. So a program built out of them runs to its end and
//! reports the status it chose.
//!
//! Why it matters beyond the three utilities: ONE form the container session performs none of
//! abandons the WHOLE run, and a value a form composed nothing of is EMPTY — so a program that
//! stamps what it publishes with an identifier it cannot compose publishes a document carrying
//! an identifier nothing can index, while the container reports no outcome at all.
//! `container_program_not_performed` pins that rule, and
//! `core/router/tests/all/ecs_container_composes_its_trace_identifier.rs` pins what the
//! document such a program publishes comes to across the services it spans.
//!
//! The rows differ along what the rule generalises over: WHICH facility composes the value (a
//! conversion, a dump of bytes, the clock), the spelling the invocation writes its options in,
//! the base and the width the form states, where the bytes come from (the container's own
//! random device, a word of the program, a digest) and whether the value is asserted by its
//! exact text or by its SHAPE. Each row's program chooses a different status, so a row cannot
//! pass on another row's answer.
//!
//! Nothing here reaches into a state struct: every value asserted is read back through
//! `DescribeTasks`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{cluster_with_capacity, list, ok, present_count, string};

/// The image every container below names. Nothing is fetched from it: what runs is the
/// `command` the revision states.
const IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";

/// How often a poll re-reads the task it is waiting on.
const POLL_INTERVAL: Duration = Duration::from_millis(60);

/// How long a poll keeps trying before it gives up. Generous: a standalone task comes up, runs
/// the work it was placed for and then stops, and this suite runs beside every other test of
/// the workspace, which can slow each of those spans down. The deadline is only here so a
/// failure is a failure rather than a hang.
const POLL_BUDGET: Duration = Duration::from_secs(240);

/// `Task$stopCode` of a task whose essential container exited, spelled out here rather than
/// imported so a wrong constant in the implementation cannot make a test pass.
const ESSENTIAL_CONTAINER_EXITED: &str = "EssentialContainerExited";

/// One row: a shell program written round one of the forms, and the status it ends with.
struct Row {
    case: &'static str,
    /// The program the container's `command` hands the shell.
    program: &'static str,
    /// The status that program chooses, which is the container's `exitCode`.
    exit_code: i64,
}

const ROWS: &[Row] = &[
    Row {
        // The snippet the X-Ray documentation itself gives for composing a trace id in a
        // shell: the instant in hexadecimal, and the bytes of the machine's random source
        // written as hexadecimal by `od`.
        case: "an identifier composed of the instant in hexadecimal and a dump of random bytes",
        program: "hex_time=$(printf '%x\\n' $(date +%s)); \
                  guid=$(dd if=/dev/random bs=12 count=1 2>/dev/null | od -An -tx1 \
                  | tr -d ' \\t\\n'); \
                  trace_id=\"1-$hex_time-$guid\"; \
                  case \"$trace_id\" in \
                  1-????????-????????????????????????) exit 41;; *) exit 91;; esac",
        exit_code: 41,
    },
    Row {
        case: "a conversion writing a value in another base, zero-padded to a fixed width",
        program: "V=$(printf '%08x' 1700000000); [ \"$V\" = 6553f100 ] && exit 42; exit 92",
        exit_code: 42,
    },
    Row {
        case: "a conversion whose field is wider than the value it writes",
        program: "V=$(printf '%024x' 1); \
                  [ \"$V\" = 000000000000000000000001 ] && exit 43; exit 93",
        exit_code: 43,
    },
    Row {
        case: "a dump of the bytes of a word of the program",
        program: "V=$(printf 'AB' | od -An -tx1 | tr -d ' \\n'); [ \"$V\" = 4142 ] && exit 44; \
                  exit 94",
        exit_code: 44,
    },
    Row {
        case: "a dump whose options are written as separate words, and only the bytes asked for",
        program: "V=$(printf 'ABC' | od -A n -t x1 -N 2 | tr -d ' \\n'); \
                  [ \"$V\" = 4142 ] && exit 45; exit 95",
        exit_code: 45,
    },
    Row {
        case: "a dump in octal, which is the base its own type names",
        program: "V=$(printf 'A' | od -An -to1 | tr -d ' \\n'); [ \"$V\" = 101 ] && exit 46; \
                  exit 96",
        exit_code: 46,
    },
    Row {
        // Every byte of the dump carries all of its digits, so a fixed number of bytes is a
        // fixed number of characters however small each byte's value is.
        case: "a dump of a given number of random bytes, which is twice as many characters",
        program: "V=$(dd if=/dev/urandom bs=16 count=1 2>/dev/null | od -An -tx1 \
                  | tr -d ' \\t\\n'); [ ${#V} = 32 ] && exit 47; exit 97",
        exit_code: 47,
    },
    Row {
        case: "a stamp carrying the sub-second part of the instant",
        program: "V=$(date +%s.%N); case \"$V\" in ??????????.?????????) exit 48;; \
                  *) exit 98;; esac",
        exit_code: 48,
    },
    Row {
        case: "a stamp carrying the milliseconds of the instant",
        program: "V=$(date +%s%3N); [ ${#V} = 13 ] && exit 49; exit 99",
        exit_code: 49,
    },
    Row {
        // The container's random device answers the utility doing the reading, whichever it is:
        // a dump of a count of its bytes is twice that many characters.
        case: "an identifier dumped straight off the container's random device",
        program: "V=$(od -An -tx1 -N8 /dev/urandom | tr -d ' \\t\\n'); \
                  [ ${#V} = 16 ] && exit 52; exit 102",
        exit_code: 52,
    },
    Row {
        case: "the bytes a count asks for off that device",
        program: "V=$(head -c 12 /dev/urandom); [ ${#V} = 12 ] && exit 53; exit 103",
        exit_code: 53,
    },
    Row {
        case: "the characters of one class kept off that device",
        program: "V=$(tr -dc 'a-f0-9' < /dev/urandom | head -c 24); \
                  [ ${#V} = 24 ] && exit 54; exit 104",
        exit_code: 54,
    },
    Row {
        // The whole shape a publisher composes: the identifier, the stamp and the document it
        // puts them in.
        case: "a document stamped with an identifier and an instant",
        program: "N=$(date +%s); \
                  T=1-$(printf '%08x' $N)-$(dd if=/dev/urandom bs=12 count=1 2>/dev/null \
                  | od -An -tx1 | tr -d ' \\t\\n'); \
                  D=$(cat <<EOF\n{\"trace_id\":\"$T\",\"start_time\":$N}\nEOF\n); \
                  case \"$D\" in \
                  *1-????????-????????????????????????*) exit 51;; *) exit 101;; esac",
        exit_code: 51,
    },
];

/// Register one revision of `family` whose single essential container runs `program` through a
/// shell.
async fn register(router: &MultiServiceRouter, family: &str, program: &str, case: &str) {
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": family,
            "containerDefinitions": [{
                "name": "app",
                "image": IMAGE,
                "memory": 128,
                "essential": true,
                "entryPoint": ["bash", "-c"],
                "command": [program],
            }],
        }),
        case,
    )
    .await;
}

/// `RunTask` one task of `family` in `cluster`, and answer its ARN.
async fn run_task(router: &MultiServiceRouter, cluster: &str, family: &str, case: &str) -> String {
    let body = ok(
        router,
        "RunTask",
        json!({ "cluster": cluster, "taskDefinition": family }),
        case,
    )
    .await;
    let tasks = list(&body, "tasks", case);
    let task = tasks
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: expected a task back, got {body}"));
    string(task, "taskArn", case)
}

/// One task, as `DescribeTasks` reports it.
async fn describe(router: &MultiServiceRouter, cluster: &str, arn: &str, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": cluster, "tasks": [arn] }),
        case,
    )
    .await;
    list(&body, "tasks", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the task back, got {body}"))
}

/// Read one task again until its `lastStatus` is `STOPPED`, and answer it.
///
/// Waiting for the CONDITION rather than for a span: a standalone task is stopped once the
/// essential container it was placed to run has exited, which is what makes that container's
/// run certainly finished.
async fn stopped_task(router: &MultiServiceRouter, cluster: &str, arn: &str, case: &str) -> Value {
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let task = describe(router, cluster, arn, case).await;
        if string(&task, "lastStatus", case) == "STOPPED" {
            return task;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the task to stop within the poll budget, got {task}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The one container of a task's record.
fn container_of(task: &Value, case: &str) -> Value {
    list(task, "containers", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected a container, got {task}"))
}

/// RULE: a program composes the identifier and the stamp it publishes out of the conversions,
/// the dump and the clock its environment states those forms in, so it runs to its end and
/// reports the status it chose.
#[tokio::test]
async fn a_program_composing_an_identifier_reports_the_status_it_chose() {
    let router = crate::ecs_wire::service();
    let cluster = "composedidentifiers";
    cluster_with_capacity(&router, cluster, "identifier-composing programs").await;

    // Every row's task is launched FIRST and polled afterwards: the runs happen in parallel in
    // the one emulator, so the suite waits for the longest of them rather than for their sum.
    let mut launched: Vec<(&Row, String)> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let family = format!("composed{index}");
        register(&router, &family, row.program, row.case).await;
        let arn = run_task(&router, cluster, &family, row.case).await;
        launched.push((row, arn));
    }

    for (row, arn) in &launched {
        let case = row.case;
        let task = stopped_task(&router, cluster, arn, case).await;
        let reported = present_count(&container_of(&task, case), "exitCode", case);
        assert_eq!(
            reported,
            Some(row.exit_code),
            "case {case:?}: expected exitCode {:?}, got {reported:?} in {task}",
            row.exit_code
        );
        assert_eq!(
            string(&task, "stopCode", case),
            ESSENTIAL_CONTAINER_EXITED,
            "case {case:?}: expected the stop of a task whose container ran and exited, got \
             {task}"
        );
    }
}
