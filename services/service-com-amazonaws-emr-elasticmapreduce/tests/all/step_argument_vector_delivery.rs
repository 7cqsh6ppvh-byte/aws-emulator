// SPDX-License-Identifier: CC0-1.0

//! The ARGUMENTS a step configured, as the program its command line starts observes them — end
//! to end over the wire, with Amazon S3 mounted beside Amazon EMR on one engine (the harness
//! `tests/all/spark_step_application.rs` owns).
//!
//! THE RULE: `HadoopJarStep$Args` is "a list of command line arguments passed to the JAR file's
//! main function when executed", and the command runner hands the process it starts those
//! arguments in order and byte for byte, dropping only the one of zero length. A command line
//! that passes them on through the shell's own expansion of the program's operands (`"$@"` —
//! "the positional parameters, starting from one, initially producing one field for each",
//! POSIX) therefore delivers exactly those arguments, whatever blanks, quotes or shell
//! metacharacters they carry.
//!
//! The rows span the forms a command line reads its operands in: the quoted expansion that
//! delivers one field each, how many operands the program was given, the UNQUOTED expansion
//! (whose fields are then split on blanks, as a shell splits an unquoted expansion), the joining
//! form, and a loop over the operands — and the arguments themselves span a bare word, blanks,
//! both quotes, shell operators, a glob, something that LOOKS like a parameter, multi-byte text,
//! a trailing blank and the word of zero length.

use serde_json::{json, Value};

use crate::spark_step_application::{drained, emulator, object, put_object, s3, BUCKET};
use crate::step_hadoop_mapreduce_tools::launch_command_step;

/// The helper each row's command line fetches out of Amazon S3 and runs: it writes its own
/// argument vector as JSON, which is how the delivery is observed.
const HELPER: &str = "import json, sys\nprint(json.dumps(sys.argv[1:]))\n";

/// The key the helper is written under.
const HELPER_KEY: &str = "argv/dump_argv.py";

/// The name the step's command line is invoked under, which is the program's own `$0` and no
/// operand of it.
const PROGRAM_NAME: &str = "argv-report";

/// The arguments every row configures, the zero-length one among them.
fn configured() -> Vec<&'static str> {
    vec![
        "plain",
        "two words",
        "has\"double\"quote",
        "has'single'quote",
        "",
        "semi;colon&amp",
        "star*glob?",
        "$NOT_EXPANDED",
        "ünïcodé-λ-é",
        "trailing space ",
    ]
}

/// What the command runner hands the program: the configured arguments, in order and byte for
/// byte, with the zero-length one dropped.
fn delivered() -> Vec<String> {
    configured()
        .into_iter()
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect()
}

/// One row: the fragment of shell the command line passes the operands on with, and what the
/// program must then report.
struct Row {
    case: &'static str,
    /// The command the row's script runs, writing its report to the standard output.
    reports: String,
    /// The JSON the report must be.
    expected: Value,
}

fn rows() -> Vec<Row> {
    let delivered = delivered();
    vec![
        Row {
            case: "the quoted expansion delivers one field per operand",
            reports: "python3 /tmp/dump_argv.py \"$@\"".to_string(),
            expected: Value::Array(delivered.iter().cloned().map(Value::String).collect()),
        },
        Row {
            case: "the count of the operands is the operands and not the name",
            reports: "python3 /tmp/dump_argv.py \"$#\"".to_string(),
            expected: json!([delivered.len().to_string()]),
        },
        Row {
            case: "the unquoted expansion is split on blanks, as a shell splits one",
            reports: "python3 /tmp/dump_argv.py $@".to_string(),
            expected: Value::Array(
                delivered
                    .iter()
                    .flat_map(|word| {
                        word.split_whitespace().map(str::to_string).collect::<Vec<String>>()
                    })
                    .map(Value::String)
                    .collect(),
            ),
        },
        Row {
            case: "the joining form is the operands as one word",
            reports: "python3 /tmp/dump_argv.py \"$*\"".to_string(),
            expected: json!([delivered.join(" ")]),
        },
        Row {
            case: "a loop over the operands runs once per operand",
            reports: "for word in \"$@\"; do printf '%s\\n' \"$word\"; done \
                      | python3 -c 'import json,sys; \
                      print(json.dumps(sys.stdin.read().splitlines()))'"
                .to_string(),
            expected: Value::Array(delivered.iter().cloned().map(Value::String).collect()),
        },
    ]
}

/// The `HadoopJarStep.Args` one row submits: a shell program that fetches the helper, runs the
/// row's own reporting command and carries the report back into Amazon S3, then the name the
/// program is invoked under and every configured argument.
fn args(row: &Row, ordinal: usize) -> Vec<String> {
    let script = format!(
        "set -eu; aws s3 cp s3://{BUCKET}/{HELPER_KEY} /tmp/dump_argv.py; \
         {} > /tmp/out; aws s3 cp /tmp/out s3://{BUCKET}/{}",
        row.reports,
        report_key(ordinal)
    );
    let mut args = vec![
        "bash".to_string(),
        "-c".to_string(),
        script,
        PROGRAM_NAME.to_string(),
    ];
    args.extend(configured().into_iter().map(str::to_string));
    args
}

/// The key one row's report is carried back under.
fn report_key(ordinal: usize) -> String {
    format!("argv/report-{ordinal}.json")
}

/// Every row: the step completes, and the program observed exactly the arguments the command
/// runner hands it — while `DescribeStep` still echoes every configured argument.
#[tokio::test]
async fn a_step_hands_its_program_the_arguments_it_was_configured_with() {
    let router = emulator();
    let (status, answered) = s3(&router, "PUT", &format!("/{BUCKET}"), &[]).await;
    assert!(
        (200..300).contains(&status),
        "CreateBucket must succeed, got {status} {}",
        String::from_utf8_lossy(&answered)
    );
    put_object(&router, "the helper", HELPER_KEY, HELPER.as_bytes()).await;

    let rows = rows();
    let submitted: Vec<Vec<String>> = rows
        .iter()
        .enumerate()
        .map(|(ordinal, row)| args(row, ordinal))
        .collect();
    // Every cluster is launched before any is waited on, so the rows run beside each other.
    let mut launched: Vec<String> = Vec::new();
    for (row, args) in rows.iter().zip(&submitted) {
        launched.push(launch_command_step(&router, row.case, args, None).await);
    }

    for ((row, args), cluster_id) in rows.iter().zip(&submitted).zip(&launched) {
        let case = row.case;
        let steps = drained(case, &router, cluster_id).await;
        let step = steps
            .first()
            .unwrap_or_else(|| panic!("case {case:?}: expected the submitted step back"));
        assert_eq!(
            step["Status"]["State"].as_str(),
            Some("COMPLETED"),
            "case {case:?}: expected the step its command completed, got {step}"
        );
        // The configured arguments are the step's own, whatever the command made of them: the
        // zero-length one is still among them.
        assert_eq!(
            step["Config"]["Args"],
            Value::Array(args.iter().cloned().map(Value::String).collect()),
            "case {case:?}: DescribeStep echoes every configured argument, got {step}"
        );
        let ordinal = rows
            .iter()
            .position(|held| held.case == case)
            .expect("the row is one of this suite's own");
        let report = object(&router, &report_key(ordinal)).await;
        let reported: Value = report
            .as_deref()
            .map(|text| serde_json::from_str(text).expect("the helper writes JSON"))
            .unwrap_or_else(|| panic!("case {case:?}: expected the program's own report back"));
        assert_eq!(
            reported, row.expected,
            "case {case:?}: expected the program to observe {:?}, got {reported:?}",
            row.expected
        );
    }
}
