// SPDX-License-Identifier: CC0-1.0

//! A step whose command line DIGESTS the dataset it read out of Amazon S3 and writes that
//! digest back, end to end over the wire.
//!
//! THE RULE: "command-runner.jar … lets you run commands on your cluster" (Amazon EMR
//! documentation) and "Amazon EMR executes each step in the order listed. For a step to be
//! considered complete, the main function must exit with a zero exit code"
//! (`AddJobFlowSteps` doc) — so every stage of a step's command line is really performed on the
//! cluster and the step's own side effects follow from the bytes that went through it: the
//! object the last stage writes holds what the stages before it computed, and the terminal
//! `StepState` is the status the line exited with. A `COMPLETED` step whose declared output is
//! absent, or present and empty, would be a success for work nothing performed.
//!
//! The stage under test here is the one a client uses to prove the step really read its input:
//! the message-digest utilities a cluster node provides (`md5sum`, `sha1sum`, `sha224sum`,
//! `sha256sum`, `sha384sum`, `sha512sum` — the family coreutils ships, each writing "the
//! lowercase hexadecimal digest, two spaces and the name of what was read"). The digest a row
//! asserts is computed in this suite from the bytes it uploaded, by the maintained
//! implementation of the same algorithm, so the expectation is a function of the input and
//! never a value read back out of the emulator.
//!
//! The rows span what the rule generalises over: WHICH utility of the family digests the
//! stream, and the input it is handed — one line, several lines, a line with spaces and
//! punctuation, an input holding a blank line, a long single line and a fifty-line dataset.
//!
//! Amazon S3 is mounted BESIDE Amazon EMR on one engine (through the wire harness
//! [`crate::node_hadoop_filesystem`] rather than a second one): every input is written through
//! S3's own `CreateBucket`/`PutObject`, the step reads it through the cluster's EMRFS path and
//! the digest is read back through `GetObject`, so what is asserted is a real object of the
//! store. The cluster is launched with a `LogUri`, and the log files its step's run leaves
//! under that prefix ("the location in Amazon S3 to write the log files of the job flow",
//! `RunJobFlow$LogUri` doc) are read back through `ListObjectsV2` as well. Nothing here waits a
//! fixed time: every phase and every step span is a stored due instant, so each wait LOOKS
//! AGAIN until the condition holds or the generous deadline passes.

use std::time::Instant;

use serde_json::{json, Value};
use sha2::Digest;
use smithy_server_runtime::MultiServiceRouter;

use crate::node_hadoop_filesystem::{
    create_bucket, drained, emr_ok, emulator, object, put_object, s3, shell, step_config, BUCKET,
    DEADLINE, INSTANCE_PROFILE, POLL_INTERVAL, RELEASE_LABEL, SERVICE_ROLE,
};

/// The key prefix the launch's `LogUri` names inside the suite's bucket.
const LOG_PREFIX: &str = "logs";

/// One row: the digest utility the command line pipes its input through, and the input itself.
struct Case {
    label: &'static str,
    /// The utility, as the command line invokes it.
    utility: &'static str,
    /// How many hexadecimal characters that utility's digest is written in, which is a fact
    /// about the algorithm rather than about this input: a digest of N bits is written in N/4
    /// characters.
    width: usize,
    /// The bytes the input object holds. Every one of them ends in a newline, which is what a
    /// text dataset holds and what the filesystem shell writes back for one.
    contents: String,
}

/// The fifty-line dataset one row digests: the shape a client's own input file has.
fn dataset() -> String {
    (0..50)
        .map(|line| format!("row-{line},value-{}\n", line * 7))
        .collect()
}

/// A long single line, built rather than written out: one row's input is a stream with no line
/// structure at all.
fn long_line() -> String {
    let mut line: String = "0123456789abcdef".repeat(64);
    line.push('\n');
    line
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            label: "md5sum over a fifty-line dataset",
            utility: "md5sum",
            width: 32,
            contents: dataset(),
        },
        Case {
            label: "sha1sum over one line",
            utility: "sha1sum",
            width: 40,
            contents: "one line of input\n".to_string(),
        },
        Case {
            label: "sha224sum over a line with spaces and punctuation",
            utility: "sha224sum",
            width: 56,
            contents: "a, b; c: \"d\" — spaces & punctuation\n".to_string(),
        },
        Case {
            label: "sha256sum over an input holding a blank line",
            utility: "sha256sum",
            width: 64,
            contents: "first\n\nthird\n".to_string(),
        },
        Case {
            label: "sha384sum over one long line",
            utility: "sha384sum",
            width: 96,
            contents: long_line(),
        },
        Case {
            label: "sha512sum over a fifty-line dataset",
            utility: "sha512sum",
            width: 128,
            contents: dataset(),
        },
    ]
}

/// The key one row's input object is written at.
fn input_key(case: &Case) -> String {
    format!("input/{}.txt", case.utility)
}

/// The key one row's step writes its digest to.
fn output_key(case: &Case) -> String {
    format!("verified/{}.txt", case.utility)
}

/// The digest this suite expects, computed over the bytes it uploaded by the maintained
/// implementation of the algorithm the row's utility is named for — never read back out of the
/// emulator.
fn expected_digest(case: &Case) -> String {
    let bytes = case.contents.as_bytes();
    match case.utility {
        "md5sum" => ::hex::encode(::md5::Md5::digest(bytes)),
        "sha1sum" => ::hex::encode(::sha1::Sha1::digest(bytes)),
        "sha224sum" => ::hex::encode(::sha2::Sha224::digest(bytes)),
        "sha256sum" => ::hex::encode(::sha2::Sha256::digest(bytes)),
        "sha384sum" => ::hex::encode(::sha2::Sha384::digest(bytes)),
        "sha512sum" => ::hex::encode(::sha2::Sha512::digest(bytes)),
        other => panic!("case {:?}: no digest is known for {other:?}", case.label),
    }
}

/// The command line one row's step submits: read the input object through the cluster's EMRFS
/// path, digest the stream, keep the digest alone and put it back in the store — the pipeline a
/// client writes to prove the step really read its input.
fn program(case: &Case) -> String {
    format!(
        "hadoop fs -cat s3://{BUCKET}/{input} | {utility} | cut -d' ' -f1 | \
         aws s3 cp - s3://{BUCKET}/{output}",
        input = input_key(case),
        utility = case.utility,
        output = output_key(case),
    )
}

/// The `StepConfig` one row submits, in the `command-runner.jar` form a client uses to "run
/// commands on your cluster".
fn configured_step(case: &Case) -> Value {
    step_config(case.label, shell(&program(case)))
}

/// The keys of every object under `prefix`, from `ListObjectsV2`.
async fn keys_under(router: &MultiServiceRouter, prefix: &str) -> Vec<String> {
    let (status, listing) = s3(
        router,
        "GET",
        &format!("/{BUCKET}?list-type=2&prefix={prefix}"),
        &[],
    )
    .await;
    let listing = String::from_utf8_lossy(&listing).to_string();
    assert_eq!(
        status, 200,
        "listing s3://{BUCKET}/{prefix} must succeed, got {status} with {listing}"
    );
    listing
        .split("<Key>")
        .skip(1)
        .filter_map(|rest| rest.split_once("</Key>").map(|(key, _)| key.to_string()))
        .collect()
}

/// Poll `ListObjectsV2` until the cluster's log destination holds at least one file, answering
/// the keys it holds then — and what it holds at the deadline, so the caller's own assertion
/// reports the empty prefix.
async fn delivered_log_keys(
    router: &MultiServiceRouter,
    cluster_id: &str,
    prefix: &str,
) -> Vec<String> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let keys = keys_under(router, prefix).await;
        if !keys.is_empty() || Instant::now() >= deadline {
            return keys;
        }
        // The delivery is owed from the instant a step ended, and whichever call reports the
        // cluster next is what drains it — which is what a client's own poll does.
        emr_ok(router, "ListSteps", json!({ "ClusterId": cluster_id })).await;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Every row: the step completes, and the object its command line wrote holds the digest of the
/// bytes the step read out of Amazon S3 — not an empty body, and not the digest of anything
/// else. And the cluster's own log files land under the `LogUri` the launch named.
#[tokio::test]
async fn a_steps_command_line_digests_the_dataset_it_read_from_amazon_s3() {
    let router = emulator();
    let cases = cases();
    create_bucket(&router).await;
    for case in &cases {
        put_object(&router, &input_key(case), case.contents.as_bytes()).await;
    }

    // One cluster carrying every row's step, with a slot per step so the queue runs them
    // together, and the `LogUri` whose delivery is asserted at the end.
    let steps: Vec<Value> = cases.iter().map(configured_step).collect();
    let launched = emr_ok(
        &router,
        "RunJobFlow",
        json!({
            "Name": "step-command-digest-pipeline",
            "ReleaseLabel": RELEASE_LABEL,
            "JobFlowRole": INSTANCE_PROFILE,
            "ServiceRole": SERVICE_ROLE,
            "Applications": [{ "Name": "Hadoop" }],
            "LogUri": format!("s3://{BUCKET}/{LOG_PREFIX}/"),
            "Steps": steps,
            "StepConcurrencyLevel": i32::try_from(cases.len()).expect("a small step count"),
            "Instances": {
                "InstanceCount": 1,
                "MasterInstanceType": "m5.xlarge",
                "KeepJobFlowAliveWhenNoSteps": true,
            },
        }),
    )
    .await;
    let cluster_id = launched["JobFlowId"]
        .as_str()
        .expect("RunJobFlow answers a JobFlowId")
        .to_string();

    let ended = drained("the digest pipeline", &router, &cluster_id).await;
    assert_eq!(
        ended.len(),
        cases.len(),
        "expected one step back per submitted step, got {ended:?}"
    );

    for (case, step) in cases.iter().zip(&ended) {
        let label = case.label;
        assert_eq!(
            step["Status"]["State"].as_str(),
            Some("COMPLETED"),
            "case {label:?}: a command line that exited zero completes its step, got {step}"
        );
        let expected = expected_digest(case);
        let key = output_key(case);
        let held = object(&router, &key).await;
        let written = held
            .as_deref()
            .unwrap_or_else(|| panic!("case {label:?}: expected the store to hold {key}, got none"))
            .trim()
            .to_string();
        assert_eq!(
            written, expected,
            "case {label:?}: expected {key} to hold the digest of the input \
             ({expected}), got {written:?}"
        );
        assert_eq!(
            written.len(),
            case.width,
            "case {label:?}: {} writes a digest of {} hexadecimal characters, got {written:?}",
            case.utility,
            case.width
        );
        assert!(
            written
                .chars()
                .all(|character| character.is_ascii_hexdigit() && !character.is_uppercase()),
            "case {label:?}: expected the lowercase hexadecimal digest, got {written:?}"
        );
    }

    // No two rows wrote the same digest where their inputs or their algorithms differ: the
    // digest follows from the bytes that went through the pipeline and from the algorithm the
    // row named, so it is not one value the emulator writes for every step.
    for (index, case) in cases.iter().enumerate() {
        for other in cases.iter().skip(index + 1) {
            if case.contents == other.contents && case.utility == other.utility {
                continue;
            }
            let (held, held_other) = (
                object(&router, &output_key(case)).await,
                object(&router, &output_key(other)).await,
            );
            assert_ne!(
                held, held_other,
                "case {:?} vs {:?}: expected different digests, both wrote {held:?}",
                case.label, other.label
            );
        }
    }

    // The cluster's own log files land under the prefix the launch named, which is where a
    // client reads a cluster's logs from.
    let prefix = format!("{LOG_PREFIX}/{cluster_id}/");
    let delivered = delivered_log_keys(&router, &cluster_id, &prefix).await;
    assert!(
        !delivered.is_empty(),
        "expected log files under s3://{BUCKET}/{prefix}, got none"
    );
}
