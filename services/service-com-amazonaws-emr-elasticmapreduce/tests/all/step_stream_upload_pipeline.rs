// SPDX-License-Identifier: CC0-1.0

//! A step's command line piping what it computed STRAIGHT into Amazon S3 — no file on the node
//! in between — end to end over the wire.
//!
//! THE RULE: "command-runner.jar … lets you run commands on your cluster" (Amazon EMR
//! documentation) and "Amazon EMR executes each step in the order listed. For a step to be
//! considered complete, the main function must exit with a zero exit code"
//! (`AddJobFlowSteps` doc), so a step the control plane settles `COMPLETED`
//! (`com.amazonaws.emr#StepState`) is a statement that the whole command line really ran on the
//! cluster: the object its last stage uploads from the command's own standard input ("Uploading
//! a local file stream to Amazon S3 … `aws s3 cp - s3://bucket/stream.txt`", the `aws s3 cp`
//! command reference) holds exactly the bytes the stages before it wrote into that stream, and
//! a line no command of which ran leaves no object behind at all. A present, zero-byte object
//! under a `COMPLETED` step would be a success for work nothing performed.
//!
//! The stage under test is the LAST one — the upload whose source is the stream operand rather
//! than a path of the node — because that is the stage a client's pipeline ends in when it
//! proves the step really read its input: nothing of what the line computed is ever written to
//! the node's disk, so the only thing that can carry it into the store is the stream itself.
//!
//! The rows span what the rule generalises over: which digest utility produces the stream, which
//! stage edits it down to one field before the upload (`awk` with and without an address, `cut`,
//! the stream editor, and no stage at all, so the digest utility's own line reaches the object),
//! and the input the pipeline reads through EMRFS (one line, a blank line, a long single line, a
//! fifty-line dataset). Every expected digest is computed in this suite from the bytes it
//! uploaded, by the maintained implementation of the same algorithm, so no expectation is a value
//! read back out of the emulator.
//!
//! Amazon S3 is mounted BESIDE Amazon EMR on one engine (through the wire harness
//! [`crate::node_hadoop_filesystem`]): every input is written through S3's own
//! `CreateBucket`/`PutObject` and every result read back through `GetObject`, so what is asserted
//! is a real object of the store. Nothing here waits a fixed time: each wait LOOKS AGAIN until
//! the steps are terminal or the suite's generous deadline passes.

use serde_json::{json, Value};
use service_com_amazonaws_emr_elasticmapreduce::state::STEP_NOT_EXECUTED_REASON;

use crate::node_hadoop_filesystem::{
    create_bucket, dataset, digest_of, drained, emulator, launch, launch_request, long_line,
    object, put_object, shell, step_config, BUCKET,
};

/// One row: the digest utility whose output the pipeline carries, the stage that edits that
/// output down before the upload, and the bytes the input object holds.
struct Case {
    label: &'static str,
    /// The digest utility, as the command line invokes it.
    utility: &'static str,
    /// How many hexadecimal characters that utility's digest is written in — a fact about the
    /// algorithm and not about this input: a digest of N bits is written in N/4 characters.
    width: usize,
    /// The stage between the digest and the upload, as the command line writes it, and `None`
    /// for a line that pipes the digest utility's own line straight into the upload.
    extraction: Option<&'static str>,
    /// The bytes the input object holds.
    contents: String,
}

/// The fifty-line dataset and the long single line two rows read are the suite harness's, so
/// every suite that digests one of them digests the same bytes
/// ([`crate::node_hadoop_filesystem::dataset`]).
fn cases() -> Vec<Case> {
    vec![
        Case {
            label: "md5sum edited by an awk program, over a fifty-line dataset",
            utility: "md5sum",
            width: 32,
            extraction: Some("awk '{print $1}'"),
            contents: dataset(),
        },
        Case {
            label: "sha256sum edited by an awk program, over one line",
            utility: "sha256sum",
            width: 64,
            extraction: Some("awk '{print $1}'"),
            contents: "one line of input\n".to_string(),
        },
        Case {
            label: "md5sum edited by an awk program addressing the first record, over an input \
                    holding a blank line",
            utility: "md5sum",
            width: 32,
            extraction: Some("awk 'NR == 1 { print $1 }'"),
            contents: "first\n\nthird\n".to_string(),
        },
        Case {
            label: "sha512sum edited by cut, over one long line",
            utility: "sha512sum",
            width: 128,
            extraction: Some("cut -d' ' -f1"),
            contents: long_line(),
        },
        Case {
            label: "sha1sum edited by the stream editor, over a line with punctuation",
            utility: "sha1sum",
            width: 40,
            extraction: Some("sed 's/ .*//'"),
            contents: "a, b; c: \"d\" and punctuation\n".to_string(),
        },
        Case {
            label: "md5sum with no editing stage, so the digest line itself reaches the object",
            utility: "md5sum",
            width: 32,
            extraction: None,
            contents: "no editing stage at all\n".to_string(),
        },
    ]
}

/// The key one row's input object is written at, named for the row's position so two rows with
/// the same utility keep their own input.
fn input_key(at: usize) -> String {
    format!("stream/in/{at}.txt")
}

/// The key one row's step uploads its result to.
fn output_key(at: usize) -> String {
    format!("stream/out/{at}.txt")
}

/// The key one row of the negative table names as the destination of the upload its line never
/// reaches.
fn unreached_key(at: usize) -> String {
    format!("stream/never/{at}.txt")
}

/// The text the row's output object must hold.
///
/// A line that edits the digest utility's output down to its first field carries the digest
/// alone; a line that pipes that output straight into the upload carries the whole line the
/// utility writes — "the lowercase hexadecimal digest, two spaces and the name of what was
/// read", which for standard input is `-` (the coreutils digest family).
fn expected(case: &Case) -> String {
    let digest = digest_of(case.utility, case.contents.as_bytes());
    match case.extraction {
        Some(_) => format!("{digest}\n"),
        None => format!("{digest}  -\n"),
    }
}

/// The command line one row's step submits: read the input object through the cluster's EMRFS
/// path, digest the stream, edit it down where the row asks for that, and upload the stream
/// itself — nothing of it ever touches the node's disk.
fn program(case: &Case, at: usize) -> String {
    let edited = match case.extraction {
        Some(stage) => format!("| {stage} "),
        None => String::new(),
    };
    format!(
        "hadoop fs -cat s3://{BUCKET}/{input} | {utility} {edited}\
         | aws s3 cp - s3://{BUCKET}/{output}",
        input = input_key(at),
        utility = case.utility,
        output = output_key(at),
    )
}

/// THE RULE: every row's step completes, and the object its last stage uploaded from the
/// command's own standard input holds exactly the bytes the stages before it produced.
#[tokio::test]
async fn a_steps_pipeline_uploads_the_bytes_its_earlier_stages_wrote_to_the_stream() {
    let router = emulator();
    let cases = cases();

    create_bucket(&router).await;
    for (at, case) in cases.iter().enumerate() {
        put_object(&router, &input_key(at), case.contents.as_bytes()).await;
    }

    // One cluster carrying every row's step, with a slot per step so the queue runs them
    // together.
    let steps: Vec<Value> = cases
        .iter()
        .enumerate()
        .map(|(at, case)| step_config(case.label, shell(&program(case, at))))
        .collect();
    let name = "step-stream-upload-pipeline";
    let mut request = launch_request(name, json!(steps));
    request["StepConcurrencyLevel"] =
        json!(i32::try_from(cases.len()).expect("a small step count"));
    let cluster_id = launch(&router, name, request).await;

    let ended = drained(name, &router, &cluster_id).await;
    assert_eq!(
        ended.len(),
        cases.len(),
        "expected one step back per submitted step, got {ended:?}"
    );

    let mut written_values: Vec<String> = Vec::new();
    for ((at, case), step) in cases.iter().enumerate().zip(&ended) {
        let label = case.label;
        assert_eq!(
            step["Status"]["State"].as_str(),
            Some("COMPLETED"),
            "case {label:?}: a command line that exited zero completes its step, got {step}"
        );
        let key = output_key(at);
        let written = object(&router, &key)
            .await
            .unwrap_or_else(|| panic!("case {label:?}: expected the store to hold {key}, got none"));
        assert!(
            !written.is_empty(),
            "case {label:?}: a COMPLETED step's upload carries the stream its stages wrote, so \
             {key} is never a zero-byte object, got {written:?}"
        );
        let want = expected(case);
        assert_eq!(
            written, want,
            "case {label:?}: expected {key} to hold {want:?}, got {written:?}"
        );
        let digest = written
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            digest.len(),
            case.width,
            "case {label:?}: {} writes a digest of {} hexadecimal characters, got {digest:?}",
            case.utility,
            case.width
        );
        assert!(
            digest
                .chars()
                .all(|character| matches!(character, '0'..='9' | 'a'..='f')),
            "case {label:?}: expected the lowercase hexadecimal digest, got {digest:?}"
        );
        written_values.push(written);
    }

    // No two rows uploaded the same bytes: what the object holds follows from the input the
    // pipeline read and from the stages it went through, so it is not one value the emulator
    // writes for every step.
    for (at, written) in written_values.iter().enumerate() {
        for (other, written_other) in written_values.iter().enumerate().skip(at + 1) {
            assert_ne!(
                written, written_other,
                "case {:?} vs {:?}: expected different uploads, both wrote {written:?}",
                cases[at].label, cases[other].label
            );
        }
    }
}

/// THE RULE's other half: a command line this emulator performs NOTHING of leaves the object its
/// unreached upload stage names ABSENT, and its step carries the failure that says its work was
/// not run — never a `COMPLETED` step over a key materialised because a command line mentioned
/// it.
///
/// The rows are two forms of the cluster's filesystem shell the node performs nothing of, each
/// standing before an upload that would have run had the first command succeeded.
#[tokio::test]
async fn a_command_line_nothing_performed_leaves_the_object_it_named_absent() {
    let router = emulator();
    create_bucket(&router).await;
    put_object(&router, "stream/guard/in.txt", b"guarded bytes\n").await;

    // (case, the command the node performs nothing of)
    let rows: [(&str, &str); 2] = [
        (
            "a permission change the filesystem shell performs nothing of",
            "hadoop fs -chmod 777",
        ),
        (
            "an ownership change the filesystem shell performs nothing of",
            "hadoop fs -chown nobody",
        ),
    ];

    let steps: Vec<Value> = rows
        .iter()
        .enumerate()
        .map(|(at, (label, command))| {
            step_config(
                label,
                shell(&format!(
                    "{command} s3://{BUCKET}/stream/guard/in.txt \
                     && printf %s done | aws s3 cp - s3://{BUCKET}/{key}",
                    key = unreached_key(at),
                )),
            )
        })
        .collect();
    let name = "step-stream-upload-unreached";
    let mut request = launch_request(name, json!(steps));
    request["StepConcurrencyLevel"] = json!(i32::try_from(rows.len()).expect("a small count"));
    let cluster_id = launch(&router, name, request).await;

    let ended = drained(name, &router, &cluster_id).await;
    assert_eq!(
        ended.len(),
        rows.len(),
        "expected one step back per submitted step, got {ended:?}"
    );

    for ((at, (label, _)), step) in rows.iter().enumerate().zip(&ended) {
        assert_eq!(
            step["Status"]["State"].as_str(),
            Some("FAILED"),
            "case {label:?}: a command line nothing performed fails its step, got {step}"
        );
        assert_eq!(
            step["Status"]["FailureDetails"]["Reason"].as_str(),
            Some(STEP_NOT_EXECUTED_REASON),
            "case {label:?}: expected the failure that says the work was not run, got {step}"
        );
        let key = unreached_key(at);
        let held = object(&router, &key).await;
        assert_eq!(
            held, None,
            "case {label:?}: expected the store to hold nothing at {key}, got {held:?}"
        );
    }
}
