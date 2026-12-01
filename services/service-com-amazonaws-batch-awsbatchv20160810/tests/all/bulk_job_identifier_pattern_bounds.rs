// SPDX-License-Identifier: CC0-1.0

//! The BOUNDS of the identifier shape a bulk job call holds each entry of its `jobs` list
//! to, over the wire.
//!
//! The rule under test: **a bulk job operation admits an entry only when the name it reads
//! out of it is between 1 and 128 characters of `[a-zA-Z_0-9-]`, and reports every other
//! entry on its per-job `errors` list as `{job, code: "ValidationException", message: the
//! pattern sentence}` instead of in `successful` — the call itself still answering 200.**
//!
//! Where the suite beside this one (`bulk_job_entry_identifiers`) asserts the rule over
//! whole `jobs` lists, this one walks the EDGES of the character class and of the length
//! bound the pattern publishes: each class member on its own, each published length bound
//! and one past it, and a spread of characters outside the class. The catalogue of
//! in-class characters and of lengths is written out here from the pattern AWS states in
//! its own refusal sentence — `[a-zA-Z_0-9-]{1,128}` — so what the cases compare against
//! is the published rule and not the handler's statement of it.
//!
//! "Jobs that can't be found are treated as successfully processed" (`CancelJobs`,
//! `TerminateJobs`), so a well-formed identifier no job answers to is `successful`: every
//! accepted case below names nothing, which is what lets these cases isolate the SHAPE
//! rule from any lookup.

use serde_json::{json, Value};

use crate::job_lifecycle::Batch;

/// The routes under test (`smithy_query(query="digest")`: each operation's `http.uri`).
const BULK_ROUTES: &[&str] = &["/v1/canceljobs", "/v1/terminatejobs"];

/// The `code` a malformed job identifier is reported under, as the model documents it
/// (`smithy_query(query="doc", shape="CancelJobsErrorDetail", member="code")`:
/// "ValidationException - A job identifier in the request is malformed or isn't valid").
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The longest identifier the published pattern `[a-zA-Z_0-9-]{1,128}` admits.
const MAX_NAME_LEN: usize = 128;

/// AWS's sentence for an identifier outside that pattern: fixed text with the identifier
/// echoed from the request as its only variable part (note: no space before `pattern`).
fn unsupported_name_sentence(identifier: &str) -> String {
    format!("Provided name {identifier} is not supported pattern[a-zA-Z_0-9-]{{1,128}}")
}

/// One case: an identifier to send as the sole entry of a `jobs` list, and whether the
/// pattern admits it.
#[derive(Debug, Clone)]
struct Case {
    label: String,
    identifier: String,
    admitted: bool,
}

fn admitted(label: &str, identifier: impl Into<String>) -> Case {
    Case {
        label: label.to_string(),
        identifier: identifier.into(),
        admitted: true,
    }
}

fn refused(label: &str, identifier: impl Into<String>) -> Case {
    Case {
        label: label.to_string(),
        identifier: identifier.into(),
        admitted: false,
    }
}

/// An identifier of exactly `len` in-class characters.
fn name_of_length(len: usize) -> String {
    "a".repeat(len)
}

/// The catalogue: one case per edge of the published pattern.
fn cases() -> Vec<Case> {
    let mut cases = vec![
        // Each member class of `[a-zA-Z_0-9-]`, on its own, at the smallest admitted
        // length — including the two the class spells out literally.
        admitted("a lower-case letter", "q"),
        admitted("an upper-case letter", "Q"),
        admitted("a digit", "7"),
        admitted("an underscore", "_"),
        admitted("a hyphen", "-"),
        admitted(
            "every class member at once",
            "aZ9_-dEADbeef-0123456789_ABC",
        ),
        // A character outside the class is refused wherever it sits in the identifier.
        refused("a space between in-class runs", "probe job id"),
        refused("a leading space", " probe-job-id"),
        refused("a trailing space", "probe-job-id "),
        refused("a hash", "probe#job#id"),
        refused("a dot", "probe.job.id"),
        refused("a slash", "probe/job/id"),
        refused("a plus", "probe+job+id"),
        refused("an asterisk", "probe*job*id"),
        refused("an at sign", "probe@job@id"),
        refused("a percent sign", "probe%20job"),
        refused("a tab", "probe\tjob"),
        refused("a newline", "probe\njob"),
        refused("a non-ASCII letter", "identifiant-incorrecté"),
        refused("a non-ASCII digit", "probe-٧-id"),
        // The length bound: both published bounds, and one past each of them.
        admitted("the shortest admitted length", name_of_length(1)),
        admitted("one below the longest", name_of_length(MAX_NAME_LEN - 1)),
        admitted("the longest admitted length", name_of_length(MAX_NAME_LEN)),
        refused("one past the longest", name_of_length(MAX_NAME_LEN + 1)),
        refused("far past the longest", name_of_length(MAX_NAME_LEN * 3)),
        refused("one below the shortest", String::new()),
    ];
    // The array-child form `<parent>:<index>` is governed on the PARENT's name, so a
    // child of a well-formed parent is admitted and a child of a malformed one is not.
    cases.push(admitted(
        "an array child of a well-formed parent",
        "7ac7a43e-0000-4000-8000-000000000001:3",
    ));
    cases.push(refused(
        "an array child of a malformed parent",
        "not a parent id:3",
    ));
    cases.push(refused(
        "a colon whose suffix is not an index",
        "probe-job-id:not-an-index",
    ));
    cases
}

/// What one case expects of `successful` and `errors` when it is the sole entry sent.
fn expected(case: &Case) -> (Value, Value) {
    if case.admitted {
        (json!([&case.identifier]), json!([] as [Value; 0]))
    } else {
        (
            json!([] as [String; 0]),
            json!([{
                "job": &case.identifier,
                "code": VALIDATION_EXCEPTION,
                "message": unsupported_name_sentence(&case.identifier),
            }]),
        )
    }
}

/// RULE: each bulk job route admits an entry exactly when the published pattern admits
/// the name it reads out of it, and reports every other entry as one `ValidationException`
/// item under AWS's sentence — the call answering 200 either way.
#[tokio::test]
async fn a_bulk_job_route_holds_each_entry_to_the_published_identifier_pattern() {
    let batch = Batch::new();
    for route in BULK_ROUTES {
        for case in cases() {
            let label = format!("{route}: {}", case.label);
            let (status, answered) = batch
                .call(
                    route,
                    json!({"jobs": [&case.identifier], "reason": "probe the pattern"}),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {label}: the result is reported per job, so the call answers 200, \
                 got {status} {answered}"
            );
            let (successful, errors) = expected(&case);
            assert_eq!(
                answered["successful"], successful,
                "case {label}: expected successful {successful}, got {answered}"
            );
            assert_eq!(
                answered["errors"], errors,
                "case {label}: expected errors {errors}, got {answered}"
            );
        }
    }
}

/// RULE (the same rule read across ONE list): a request mixing entries on either side of
/// each published bound keeps the admitted ones in `successful`, in request order, and
/// reports the rest on `errors`, in request order.
#[tokio::test]
async fn a_bulk_job_route_partitions_a_list_that_straddles_every_bound() {
    let batch = Batch::new();
    // The list straddles the length bound in both directions and the character class, and
    // alternates admitted and refused entries so neither list can be request order by
    // accident.
    let requested = vec![
        name_of_length(MAX_NAME_LEN),
        name_of_length(MAX_NAME_LEN + 1),
        "probe-job-id".to_string(),
        String::new(),
        name_of_length(1),
        "probe job id".to_string(),
    ];
    let admitted_entries = [
        requested[0].clone(),
        requested[2].clone(),
        requested[4].clone(),
    ];
    let refused_entries = [
        requested[1].clone(),
        requested[3].clone(),
        requested[5].clone(),
    ];

    for route in BULK_ROUTES {
        let (status, answered) = batch
            .call(
                route,
                json!({"jobs": &requested, "reason": "probe the bounds together"}),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {route}: expected 200, got {status} {answered}"
        );
        assert_eq!(
            answered["successful"],
            json!(admitted_entries),
            "case {route}: only the entries inside the pattern are accepted, got {answered}"
        );
        let reported: Vec<Value> = refused_entries
            .iter()
            .map(|job| {
                json!({
                    "job": job,
                    "code": VALIDATION_EXCEPTION,
                    "message": unsupported_name_sentence(job),
                })
            })
            .collect();
        assert_eq!(
            answered["errors"],
            json!(reported),
            "case {route}: one ValidationException entry per refused entry, in request \
             order, got {answered}"
        );
    }
}
