// SPDX-License-Identifier: CC0-1.0

//! WHO is handed WHICH address for a synthesis task's output object.
//!
//! RULE: `SynthesisTask$OutputUri` is the "Pathway for the output speech file" — an address
//! the CALLER follows — so every response that reports a task roots the object's own
//! identity (the bucket the start call named and the key it derived) at the address THAT
//! response's own caller reached this emulator at: the emulator's own endpoint the request
//! arrived on, else the address this process is served at, over the scheme that address is
//! dialled over, with the object addressed path-style beneath it. The pathway is therefore
//! composed per response and never frozen at creation time, so a task started through one
//! address and read through another is announced to each caller at the address IT is
//! talking to — while the object the pathway names is one and the same object in every
//! report, and following the pathway reaches it.
//!
//! The rows differ along what the rule generalises over: the pair of addresses the start
//! call and the later reads arrive on — a loopback literal, another spelling of the same
//! socket, a bracketed IPv6 literal, a caller that resolves AWS's own hostnames and states
//! no address of this emulator, a request a front end re-addressed to this process, and one
//! whose front end states the client dialled it over plain HTTP.

use std::time::Duration;

use bytes::Bytes;

use crate::lexicons_and_speech::{json, Polly};
use crate::speech_synthesis_task_creation::output_key;

/// The Region every row is signed for.
const REGION: &str = "us-east-1";

/// The base this process is SERVED at for every row: the data port's own published URL,
/// which is what a caller stating no address of this emulator is announced.
const SERVED: &str = "https://127.0.0.1:46365";

/// The bucket the rows write their output into. Its spelling satisfies
/// `OutputS3BucketName`'s modelled pattern.
const OUTPUT_BUCKET: &str = "polly-announced-to-its-reader";

/// How long a row waits for a started task to reach its terminal status, and how often it
/// looks. The wait is on the CONDITION, with a deadline generous enough for a loaded
/// machine.
const TERMINAL_WAIT: Duration = Duration::from_secs(30);
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

/// The terminal status the clock moves a started task to.
const TERMINAL_STATUS: &str = "completed";

/// One address a caller reaches this emulator at, and the base an announcement made to that
/// caller must be rooted at.
struct Reached {
    /// What the row is about, named in every assertion.
    case: &'static str,
    /// The `Host` the request carries, or none at all — which leaves the request's own
    /// absolute URI, one of this service's published hosts, as the address it named.
    host: Option<&'static str>,
    /// What a forwarding front end states about the address the client dialled IT at.
    forwarded: &'static [(&'static str, &'static str)],
    /// The base every location announced to this caller is rooted at, written out rather
    /// than composed so the row states the whole expected value.
    base: &'static str,
}

/// The addresses the rows reach this emulator at.
fn reached() -> [Reached; 6] {
    [
        Reached {
            case: "the emulator's own endpoint, as the client dialled it",
            host: Some("127.0.0.1:46365"),
            forwarded: &[],
            base: "https://127.0.0.1:46365",
        },
        Reached {
            case: "another spelling of the same socket",
            host: Some("localhost:9297"),
            forwarded: &[],
            base: "https://localhost:9297",
        },
        Reached {
            case: "a bracketed IPv6 literal",
            host: Some("[::1]:9297"),
            forwarded: &[],
            base: "https://[::1]:9297",
        },
        Reached {
            case: "a caller that resolves AWS's own hostnames",
            host: None,
            forwarded: &[],
            base: SERVED,
        },
        Reached {
            case: "a request a front end re-addressed to this process",
            host: Some("127.0.0.1:46365"),
            forwarded: &[("x-forwarded-host", "127.0.0.1:37623")],
            base: "https://127.0.0.1:37623",
        },
        Reached {
            case: "a front end the client dialled over plain HTTP",
            host: Some("127.0.0.1:46365"),
            forwarded: &[
                ("x-forwarded-host", "127.0.0.1:37623"),
                ("x-forwarded-proto", "http"),
            ],
            base: "http://127.0.0.1:37623",
        },
    ]
}

/// One call to this service as `arrived` has it: the `Host` the row names, where it names
/// one, and whatever its front end states about the address the client dialled.
async fn call_as(
    polly: &Polly,
    arrived: &Reached,
    method: &str,
    path: &str,
    body: &str,
) -> http::Response<Bytes> {
    let mut headers = vec![("content-type", "application/json")];
    if let Some(host) = arrived.host {
        headers.push(("host", host));
    }
    headers.extend_from_slice(arrived.forwarded);
    polly
        .call_bytes_in_region(REGION, method, path, &headers, body.as_bytes().to_vec())
        .await
}

/// The `OutputUri` of the task `reported` carries.
fn announced(case: &str, reported: &serde_json::Value) -> String {
    reported["OutputUri"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no OutputUri in {reported}"))
        .to_string()
}

/// The path an announced location addresses the object by: everything after `base`, which
/// is the object's own identity inside this emulator.
fn object_path(case: &str, announced: &str, base: &str) -> String {
    announced
        .strip_prefix(base)
        .unwrap_or_else(|| {
            panic!("case {case:?}: {announced:?} is not rooted at the base {base:?}")
        })
        .to_string()
}

/// RULE: every report of one task announces its output object at the address the reporting
/// request itself arrived on, and names the same object in every report — which following
/// the announced location reaches.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_announces_its_output_at_the_address_each_reader_reached() {
    let polly = Polly::with_s3_served_at(SERVED);
    crate::speech_synthesis_task_creation::create_bucket(&polly, REGION, OUTPUT_BUCKET).await;
    let addresses = reached();

    // The pairs: each row starts a task through one address and reads it back through
    // another, so what each response announces can only come from its OWN request. The
    // last pair starts and reads through the same address, which is the one location case.
    let pairs: &[(usize, usize)] = &[(0, 1), (3, 0), (0, 4), (4, 3), (0, 5), (2, 2)];
    for (starter, reader) in pairs.iter().copied() {
        let started_at = &addresses[starter];
        let read_at = &addresses[reader];
        let case = format!("started at {:?}, read at {:?}", started_at.case, read_at.case);

        let request = serde_json::json!({
            "Text": "Hello from the emulator.",
            "VoiceId": "Joanna",
            "OutputFormat": "mp3",
            "OutputS3BucketName": OUTPUT_BUCKET,
        });
        let created = call_as(
            &polly,
            started_at,
            "POST",
            "/v1/synthesisTasks",
            &request.to_string(),
        )
        .await;
        assert_eq!(
            created.status(),
            200,
            "case {case:?}: the task must be created, body {:?}",
            json(&created)
        );
        let reported = json(&created)["SynthesisTask"].clone();
        let task_id = reported["TaskId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no TaskId in {reported}"))
            .to_string();
        // The object's own identity: the bucket the request named and the key the prefix,
        // the minted id and the format's suffix spell.
        let object = format!(
            "/{OUTPUT_BUCKET}/{}",
            output_key("", &task_id, "mp3")
        );

        // The start call is announced the address IT arrived on.
        let at_start = announced(&case, &reported);
        assert_eq!(
            at_start,
            format!("{}{object}", started_at.base),
            "case {case:?}: the start call must be announced its own address, got {at_start:?}"
        );

        // ... and the read arriving at ANOTHER address is announced that one, on every look
        // up to the terminal status the completion settles.
        let looks = TERMINAL_WAIT.as_millis() / LOOK_INTERVAL.as_millis();
        let mut terminal = serde_json::Value::Null;
        for _ in 0..looks {
            let read = call_as(
                &polly,
                read_at,
                "GET",
                &format!("/v1/synthesisTasks/{task_id}"),
                "",
            )
            .await;
            assert_eq!(
                read.status(),
                200,
                "case {case:?}: the started task must read back, body {:?}",
                json(&read)
            );
            let polled = json(&read)["SynthesisTask"].clone();
            let at_read = announced(&case, &polled);
            assert_eq!(
                at_read,
                format!("{}{object}", read_at.base),
                "case {case:?}: the read must be announced the address it arrived on, got \
                 {at_read:?}"
            );
            if polled["TaskStatus"].as_str() == Some(TERMINAL_STATUS) {
                terminal = polled;
                break;
            }
            tokio::time::sleep(LOOK_INTERVAL).await;
        }
        assert_eq!(
            terminal["TaskStatus"].as_str(),
            Some(TERMINAL_STATUS),
            "case {case:?}: the task never completed, last report {terminal}"
        );

        // The listing that arrives at the reader's address reports the same location it
        // reads back, and a read that arrives at the STARTER's address is announced that
        // address again — the object is one, the addresses are the callers' own.
        let listed = call_as(&polly, read_at, "GET", "/v1/synthesisTasks", "").await;
        let page = json(&listed);
        let entry = page["SynthesisTasks"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: the listing carries no page: {page}"))
            .iter()
            .find(|task| task["TaskId"].as_str() == Some(task_id.as_str()))
            .unwrap_or_else(|| panic!("case {case:?}: the listing must report {task_id:?}: {page}"))
            .clone();
        let at_list = announced(&case, &entry);
        assert_eq!(
            at_list,
            format!("{}{object}", read_at.base),
            "case {case:?}: the listing must be announced the address it arrived on, got \
             {at_list:?}"
        );
        let back_at_start = call_as(
            &polly,
            started_at,
            "GET",
            &format!("/v1/synthesisTasks/{task_id}"),
            "",
        )
        .await;
        let at_start_again = announced(&case, &json(&back_at_start)["SynthesisTask"]);
        assert_eq!(
            at_start_again,
            format!("{}{object}", started_at.base),
            "case {case:?}: a read at the starting address must be announced that address, \
             got {at_start_again:?}"
        );

        // Whatever the address, every report names the SAME object: the path beneath the
        // announced base is one and the same in all four of them.
        for (reported_by, value, base) in [
            ("the start call", &at_start, started_at.base),
            ("the polled read", &announced(&case, &terminal), read_at.base),
            ("the listing", &at_list, read_at.base),
            ("a read at the starting address", &at_start_again, started_at.base),
        ] {
            let path = object_path(&case, value, base);
            assert_eq!(
                path, object,
                "case {case:?}: {reported_by} must name the object {object:?}, got {path:?}"
            );
        }

        // ... and following the location the READER was handed reaches that object: the URI
        // is split exactly as it was handed out — its base is the announced endpoint, the
        // bucket and the key are its path — and the object store of THIS emulator answers
        // for them with the written output. (The fetch rides this emulator's own in-process
        // transport, the seam the completion wrote the object through, so what it
        // establishes is that the bucket and key the location names hold the output.)
        let (bucket, key) = object
            .trim_start_matches('/')
            .split_once('/')
            .unwrap_or_else(|| panic!("case {case:?}: {object:?} addresses no object"));
        let fetched = crate::speech_synthesis_task_creation::store_at(&polly, read_at.base, REGION)
            .get_object()
            .bucket(bucket)
            .key(key)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("case {case:?}: following {at_list:?} must reach the object: {error}")
            });
        let body = fetched
            .body
            .collect()
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the object must read back: {error}"))
            .into_bytes();
        assert!(
            !body.is_empty(),
            "case {case:?}: the object the location names must carry the rendered output, got \
             {} bytes",
            body.len()
        );
    }
}
