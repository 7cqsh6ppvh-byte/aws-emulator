// SPDX-License-Identifier: CC0-1.0

//! The TEXT UTILITIES and the two STREAMS of a step's command line, end to end over the wire.
//!
//! THE RULE: "command-runner.jar … lets you run commands on your cluster" (Amazon EMR
//! documentation) and "for a step to be considered complete, the main function must exit with a
//! zero exit code" (`AddJobFlowSteps` doc), so the commands a cluster node's image provides are
//! commands of that line. Two halves of what such an image provides are asserted here:
//!
//! * `awk` is one of those commands — "the awk utility shall execute programs written in the awk
//!   programming language, which is specialized for textual data manipulation" (POSIX) — so a
//!   line that pipes a command's output through an awk program really runs that program, and the
//!   step ends in the status the line exited with rather than in the status a shell gives a
//!   command it could not find;
//! * each of those commands writes what it COMPUTED on standard output and what it REPORTED
//!   about an operation it could not perform on standard error ("diagnostic messages … shall be
//!   written to standard error", POSIX), so a redirection of a read that the filesystem refused
//!   leaves the file holding the bytes the filesystem answered — none of them — and not the
//!   diagnostic.
//!
//! The rows span what the rule generalises over: the program the awk invocation carries (fields,
//! a sum, a count, a separator the option names, a variable set from outside), where its input
//! comes from (a pipeline, a file of the node, the Hadoop filesystem shell), and which command of
//! the distribution was refused (`-cat`, `-stat`, `getconf`). The harness is
//! `node_hadoop_filesystem`'s — Amazon EMR and Amazon S3 on one engine — and every byte asserted
//! is read back through `GetObject`, so what is asserted is what the step really wrote.

use serde_json::json;

use crate::node_hadoop_filesystem::{
    create_bucket, drained, emulator, launch, launch_request, object, put_object, s3, shell,
    step_config, BUCKET,
};

/// One row of the awk table: the command line the step submits and the text the object it
/// uploads must hold.
struct Row {
    label: &'static str,
    program: String,
    key: String,
    holds: String,
}

/// The objects this suite seeds: `(key, contents)`.
const SEEDED: [(&str, &str); 1] = [("awk/in/records.txt", "a 2 x\nb 3 y\nc 4 z\n")];

fn rows() -> Vec<Row> {
    vec![
        Row {
            label: "a field of each record of an object read through the filesystem shell",
            program: format!(
                "set -eu; hadoop fs -cat s3://{BUCKET}/awk/in/records.txt \
                 | awk '{{print $1}}' > /tmp/fields; \
                 aws s3 cp /tmp/fields s3://{BUCKET}/awk/out/fields.txt"
            ),
            key: "awk/out/fields.txt".to_string(),
            holds: "a\nb\nc\n".to_string(),
        },
        Row {
            label: "a sum over a field of a file of the node",
            program: format!(
                "set -eu; hadoop fs -get s3://{BUCKET}/awk/in/records.txt /tmp/records; \
                 awk '{{total += $2}} END {{print total}}' /tmp/records > /tmp/total; \
                 aws s3 cp /tmp/total s3://{BUCKET}/awk/out/total.txt"
            ),
            key: "awk/out/total.txt".to_string(),
            holds: "9\n".to_string(),
        },
        Row {
            label: "the bytes of an object, as the disk-usage summary reports them",
            program: format!(
                "set -eu; hadoop fs -du -s s3://{BUCKET}/awk/in/records.txt \
                 | awk '{{print $1}}' > /tmp/bytes; \
                 aws s3 cp /tmp/bytes s3://{BUCKET}/awk/out/bytes.txt"
            ),
            key: "awk/out/bytes.txt".to_string(),
            holds: format!("{}\n", SEEDED[0].1.len()),
        },
        Row {
            label: "a program over records split on the separator the option named",
            program: format!(
                "set -eu; printf 'one,two\\nthree,four\\n' > /tmp/commas; \
                 awk -F, '{{print $2}}' /tmp/commas > /tmp/second; \
                 aws s3 cp /tmp/second s3://{BUCKET}/awk/out/second.txt"
            ),
            key: "awk/out/second.txt".to_string(),
            holds: "two\nfour\n".to_string(),
        },
        Row {
            label: "a program given a variable from outside it, over the records a pattern \
                    selects",
            program: format!(
                "set -eu; hadoop fs -cat s3://{BUCKET}/awk/in/records.txt \
                 | awk -v least=3 '$2 >= least {{print $1 \"=\" $3}}' > /tmp/selected; \
                 aws s3 cp /tmp/selected s3://{BUCKET}/awk/out/selected.txt"
            ),
            key: "awk/out/selected.txt".to_string(),
            holds: "b=y\nc=z\n".to_string(),
        },
        Row {
            label: "the version of Hadoop, read off the line the distribution prints it on",
            program: format!(
                "set -eu; hadoop version | awk 'NR == 1 {{print $2}}' > /tmp/version; \
                 awk 'BEGIN {{print \"read\"}}' >> /tmp/version; \
                 aws s3 cp /tmp/version s3://{BUCKET}/awk/out/version.txt"
            ),
            key: "awk/out/version.txt".to_string(),
            holds: "3.3.6\nread\n".to_string(),
        },
    ]
}

/// THE RULE's first half: a step's command line really runs the awk programs it carries, so its
/// step completes and the objects it uploaded hold what those programs computed.
#[tokio::test]
async fn a_steps_command_line_runs_the_awk_programs_it_carries() {
    let router = emulator();
    create_bucket(&router).await;
    for (key, contents) in SEEDED {
        put_object(&router, key, contents.as_bytes()).await;
    }

    let rows = rows();
    // One cluster per row, all launched before any is polled, so the rows' clusters come up
    // together.
    let mut launched: Vec<String> = Vec::new();
    for row in &rows {
        let request = launch_request(
            row.label,
            json!([step_config(row.label, shell(&row.program))]),
        );
        launched.push(launch(&router, row.label, request).await);
    }

    for (row, cluster_id) in rows.iter().zip(&launched) {
        let label = row.label;
        let steps = drained(label, &router, cluster_id).await;
        let step = steps
            .first()
            .unwrap_or_else(|| panic!("case {label:?}: expected the submitted step back"));
        assert_eq!(
            step["Status"]["State"].as_str(),
            Some("COMPLETED"),
            "case {label:?}: a command line whose awk programs ran exits zero, got {step}"
        );
        let held = object(&router, &row.key).await;
        assert_eq!(
            held.as_deref(),
            Some(row.holds.as_str()),
            "case {label:?}: expected {} to hold {:?}, got {held:?}",
            row.key,
            row.holds
        );
    }
}

/// THE RULE's second half: what a command of the distribution REPORTED about an operation the
/// filesystem refused is a diagnostic, so a redirection of that command's output holds none of
/// it — while the command still exits non-zero and so fails its step.
///
/// The rows are three commands that report a refusal: a read of a path the store holds nothing
/// at, the statistics of one, and a property the configuration does not carry. Each line keeps
/// going past the refusal (`|| true`) and uploads the file the redirection wrote, so what is
/// asserted is the bytes that redirection really took.
#[tokio::test]
async fn a_refused_command_writes_its_diagnostic_to_the_error_stream() {
    let router = emulator();
    create_bucket(&router).await;

    // (case, the command that is refused)
    let refused: [(&str, String); 3] = [
        (
            "a read of a path the store holds nothing at",
            format!("hadoop fs -cat s3://{BUCKET}/awk/absent/one.txt"),
        ),
        (
            "the statistics of a path the store holds nothing at",
            format!("hadoop fs -stat '%b' s3://{BUCKET}/awk/absent/two.txt"),
        ),
        (
            "a property the cluster's configuration does not carry",
            "hdfs getconf -confKey emulator.property.nothing.sets".to_string(),
        ),
    ];

    let mut launched: Vec<(&str, String, String)> = Vec::new();
    for (case, command) in &refused {
        let key = format!("awk/out/diagnostic-{}.txt", launched.len());
        let program = format!(
            "set -eu; {command} > /tmp/read || true; \
             wc -c < /tmp/read > /tmp/report; \
             aws s3 cp /tmp/report s3://{BUCKET}/{key}"
        );
        let request = launch_request(case, json!([step_config(case, shell(&program))]));
        let cluster_id = launch(&router, case, request).await;
        launched.push((case, cluster_id, key));
    }

    for (case, cluster_id, key) in &launched {
        let steps = drained(case, &router, cluster_id).await;
        let step = steps
            .first()
            .unwrap_or_else(|| panic!("case {case:?}: expected the submitted step back"));
        assert_eq!(
            step["Status"]["State"].as_str(),
            Some("COMPLETED"),
            "case {case:?}: the line itself went on past the refusal, got {step}"
        );
        let held = object(&router, key).await;
        assert_eq!(
            held.as_deref(),
            Some("0\n"),
            "case {case:?}: the redirection of a refused command takes no diagnostic, got \
             {held:?}"
        );
    }
}

/// THE RULE over one command line that is BOTH halves: the step whose script the issue reported
/// — a configuration read, an EMRFS write, a read back of it and a disk-usage summary parsed by
/// an awk program — completes, and every object it names holds what the line put there.
#[tokio::test]
async fn an_emrfs_write_read_back_and_measured_in_one_step_completes() {
    let router = emulator();
    create_bucket(&router).await;

    let payload = "emrfs-payload-written-through-hadoop-fs";
    let program = format!(
        "set -eu; hdfs getconf -confKey fs.s3.impl > /tmp/impl; \
         printf %s '{payload}' > /tmp/payload; \
         hadoop fs -mkdir -p s3://{BUCKET}/emrfs/one; \
         hadoop fs -put /tmp/payload s3://{BUCKET}/emrfs/one/payload.txt; \
         hadoop fs -cat s3://{BUCKET}/emrfs/one/payload.txt > /tmp/read; \
         hadoop fs -du -s s3://{BUCKET}/emrfs/one/payload.txt | awk '{{print $1}}' > /tmp/size; \
         aws s3 cp /tmp/impl s3://{BUCKET}/emrfs/out/impl.txt; \
         aws s3 cp /tmp/read s3://{BUCKET}/emrfs/out/read.txt; \
         aws s3 cp /tmp/size s3://{BUCKET}/emrfs/out/size.txt"
    );
    let case = "an EMRFS write read back and measured in one step";
    let cluster_id = launch(
        &router,
        case,
        launch_request(case, json!([step_config(case, shell(&program))])),
    )
    .await;

    let steps = drained(case, &router, &cluster_id).await;
    let step = steps
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: expected the submitted step back"));
    assert_eq!(
        step["Status"]["State"].as_str(),
        Some("COMPLETED"),
        "case {case:?}: every command of the line ran and exited zero, got {step}"
    );

    // (the key, what the object holds)
    let expected: [(String, String); 4] = [
        (
            "emrfs/out/impl.txt".to_string(),
            "com.amazon.ws.emr.hadoop.fs.EmrFileSystem\n".to_string(),
        ),
        ("emrfs/one/payload.txt".to_string(), payload.to_string()),
        ("emrfs/out/read.txt".to_string(), format!("{payload}\n")),
        (
            "emrfs/out/size.txt".to_string(),
            format!("{}\n", payload.len()),
        ),
    ];
    for (key, holds) in expected {
        let held = object(&router, &key).await;
        assert_eq!(
            held.as_deref(),
            Some(holds.as_str()),
            "case {case:?}: expected {key} to hold {holds:?}, got {held:?}"
        );
    }

    // An object store holds no directories: the place the line made exists because the object
    // lies under it, so the marker that stood for that place is gone and a listing of the place
    // names the one object the line was asked to write.
    let (status, listed) = s3(
        &router,
        "GET",
        &format!("/{BUCKET}?list-type=2&prefix=emrfs/one/"),
        &[],
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "case {case:?}: ListObjectsV2 must answer, got {status}"
    );
    let listed = String::from_utf8_lossy(&listed).to_string();
    let keys: Vec<&str> = listed
        .split("<Key>")
        .skip(1)
        .filter_map(|part| part.split("</Key>").next())
        .collect();
    assert_eq!(
        keys,
        vec!["emrfs/one/payload.txt"],
        "case {case:?}: the write leaves exactly the one object it was asked for, got {keys:?} \
         from {listed}"
    );
}
