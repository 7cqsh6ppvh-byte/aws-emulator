// SPDX-License-Identifier: CC0-1.0

//! The NOTEBOOK a `StartNotebookExecution` names has to be there, end to end over the wire.
//!
//! THE RULE: `NotebookS3Location` is "the Amazon S3 location that stores the notebook
//! execution input" (`NotebookS3LocationFromInput` doc,
//! `smithy_query(query="shape", shape="NotebookS3LocationFromInput")`), so an execution of a
//! location the object store holds no object at has nothing to run: the call is refused
//! before any execution exists — HTTP 400 with the operation's modelled
//! `InvalidRequestException`, carrying the sentence that names the address the request sent
//! (`<bucket>/<key> does not exist in S3.`, inside the wrapper the backend behind EMR
//! Notebooks words its refusals in) — and the cluster's execution list is unchanged by it.
//! Put the object at that key and the IDENTICAL request is served, under a new execution id
//! `DescribeNotebookExecution` reports that location for.
//!
//! The rows span what the rule generalises over: WHY the store holds no object there (the
//! bucket holds nothing under the key, a sibling key of the same prefix holds one, the key
//! is a prefix of one it does hold, the bucket itself does not exist) and the key FORMS a
//! client sends (a flat key, a nested one, one that ends in a prefix separator). The
//! admitted rows are the other half of the rule: the object really being there, and a
//! request that names no location at all, which names no object for this check to resolve.
//!
//! The harness is `tests/all/notebook_execution_run.rs`'s — Amazon EMR and Amazon S3 on one
//! engine, every notebook written through S3's own `CreateBucket`/`PutObject` and every
//! execution read back through `DescribeNotebookExecution` and `ListNotebookExecutions`, so
//! nothing here reaches into the service's state struct.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::job_flow_lifecycle::assert_refused;
use crate::notebook_execution_run::{
    code_cell, described, emr, emr_ok, emulator, notebook, notebook_cluster, s3_ok, BUCKET,
    NOTEBOOK_ROLE,
};
use crate::notebook_executions::MODELED_CLIENT_ERROR;
use crate::refusal_messages::{message, wrapped_request_id};

/// The service the EMR Studio and EMR Notebooks backend names itself as in the refusals it
/// wraps, as the recorded service answers it.
const BACKEND: &str = "AWSEditors";

/// A bucket this suite never creates, so the store holds no object of it at any key.
const ABSENT_BUCKET: &str = "emr-notebooks-never-created";

/// The key the object this suite puts lives under, so a row asking for a neighbour of it is
/// asking inside a prefix the store really holds something in.
const PRESENT_KEY: &str = "in/answer.ipynb";

/// The wrapped form a backend refusal carries `sentence` in, with `request_id` as the
/// request id that response reported.
fn wrapped(sentence: &str, request_id: &str) -> String {
    format!(
        "{sentence} (Service: {BACKEND}; Status Code: 400; Error Code: \
         InvalidRequestException; Request ID: {request_id}; Proxy: null)"
    )
}

/// The sentence `StartNotebookExecution` refuses a location the store holds no object at
/// with: the two halves of the address the request named, then that no such object is there.
fn missing_sentence(bucket: &str, key: &str) -> String {
    format!("{bucket}/{key} does not exist in S3.")
}

/// A `StartNotebookExecution` body naming `location` as its notebook, on `engine_id`.
fn start_request(name: &str, engine_id: &str, location: Option<Value>) -> Value {
    let mut request = json!({
        "ExecutionEngine": { "Id": engine_id, "Type": "EMR" },
        "ServiceRole": NOTEBOOK_ROLE,
        "NotebookExecutionName": name,
    });
    match location {
        Some(location) => request["NotebookS3Location"] = location,
        None => {
            // A notebook under an editor is named by the editor and a path relative to it
            // rather than by an object address, so such a request names no object at all.
            request["EditorId"] = json!("e-NOTEBOOKEDITOR");
            request["RelativePath"] = json!("notebooks/demo.ipynb");
        }
    }
    request
}

/// The `NotebookExecutionName`s `ListNotebookExecutions` reports for `cluster_id`.
async fn listed_names(router: &MultiServiceRouter, cluster_id: &str) -> Vec<String> {
    let page = emr_ok(
        router,
        "ListNotebookExecutions",
        json!({ "ExecutionEngineId": cluster_id }),
    )
    .await;
    page["NotebookExecutions"]
        .as_array()
        .map(|executions| {
            executions
                .iter()
                .map(|execution| {
                    execution["NotebookExecutionName"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One row of the missing-object table: the location the request names, and the bucket and
/// key the refusal must state.
struct Row {
    case: &'static str,
    location: Value,
    bucket: &'static str,
    key: &'static str,
}

/// The rows differ along WHY the store holds no object at the location and along the key's
/// form; `PRESENT_KEY` is the only object this suite puts, so each row below asks for an
/// address the store really holds nothing at.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a key of the bucket that was never put",
            location: json!({ "Bucket": BUCKET, "Key": "in/later.ipynb" }),
            bucket: BUCKET,
            key: "in/later.ipynb",
        },
        Row {
            case: "a key of a prefix that holds another object",
            location: json!({ "Bucket": BUCKET, "Key": "in/answer-2.ipynb" }),
            bucket: BUCKET,
            key: "in/answer-2.ipynb",
        },
        Row {
            case: "a key that is a prefix of one the store holds",
            location: json!({ "Bucket": BUCKET, "Key": "in/answer" }),
            bucket: BUCKET,
            key: "in/answer",
        },
        Row {
            case: "a key with no prefix at all",
            location: json!({ "Bucket": BUCKET, "Key": "answer.ipynb" }),
            bucket: BUCKET,
            key: "answer.ipynb",
        },
        Row {
            case: "a key ending in the prefix separator",
            location: json!({ "Bucket": BUCKET, "Key": "in/" }),
            bucket: BUCKET,
            key: "in/",
        },
        Row {
            case: "a key of a bucket that does not exist",
            location: json!({ "Bucket": ABSENT_BUCKET, "Key": PRESENT_KEY }),
            bucket: ABSENT_BUCKET,
            key: PRESENT_KEY,
        },
    ]
}

#[tokio::test]
async fn a_notebook_location_the_store_holds_no_object_at_is_refused_and_records_nothing() {
    let router = emulator();
    let cluster_id = notebook_cluster(&router).await;
    s3_ok(&router, "bucket", &format!("/{BUCKET}"), &[]).await;
    s3_ok(
        &router,
        "the notebook",
        &format!("/{BUCKET}/{PRESENT_KEY}"),
        &notebook(json!([code_cell("print(1 + 1)")]), None),
    )
    .await;

    // The admitted row first, so the rows below differ from it only in the address they
    // name: the object is really there, and the execution reports the location it was
    // started for.
    let served = "the notebook the store holds";
    let answered = emr_ok(
        &router,
        "StartNotebookExecution",
        start_request(
            served,
            &cluster_id,
            Some(json!({ "Bucket": BUCKET, "Key": PRESENT_KEY })),
        ),
    )
    .await;
    let served_id = answered["NotebookExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {served:?}: an execution id, got {answered}"))
        .to_string();
    let execution = described(&router, &served_id).await;
    assert_eq!(
        (
            execution["NotebookS3Location"]["Bucket"].as_str(),
            execution["NotebookS3Location"]["Key"].as_str(),
        ),
        (Some(BUCKET), Some(PRESENT_KEY)),
        "case {served:?}: the execution reports the location it was started for, got \
         {execution}"
    );

    // A request that names no object address at all is served too: there is no location for
    // this check to resolve.
    let no_location = "a request naming no Amazon S3 location";
    let answered = emr_ok(
        &router,
        "StartNotebookExecution",
        start_request(no_location, &cluster_id, None),
    )
    .await;
    assert!(
        answered["NotebookExecutionId"].as_str().is_some(),
        "case {no_location:?}: an execution naming no location is still recorded, got \
         {answered}"
    );

    let mut expected_names: Vec<String> = vec![served.to_string(), no_location.to_string()];
    for row in rows() {
        let case = row.case;
        let (status, payload) = emr(
            &router,
            "StartNotebookExecution",
            start_request(case, &cluster_id, Some(row.location.clone())),
        )
        .await;
        assert_refused(case, status, &payload, MODELED_CLIENT_ERROR);
        let said = message(case, &payload);
        let request_id = wrapped_request_id(case, &said);
        assert_eq!(
            said,
            wrapped(&missing_sentence(row.bucket, row.key), &request_id),
            "case {case:?}: expected the missing-object sentence for {}/{}, got {said:?}",
            row.bucket,
            row.key
        );
        assert!(
            payload["NotebookExecutionId"].as_str().is_none(),
            "case {case:?}: a refusal mints no execution id, got {payload}"
        );

        // The refused call wrote NOTHING: the cluster's list is still the admitted ones.
        let mut names = listed_names(&router, &cluster_id).await;
        names.sort();
        let mut expected = expected_names.clone();
        expected.sort();
        assert_eq!(
            names, expected,
            "case {case:?}: the refused start must leave the execution list unchanged"
        );
    }

    // Put the object at one refused key, and the IDENTICAL request is served — under a new
    // execution id, for the location it names.
    let later = rows()
        .into_iter()
        .next()
        .expect("the table has a first row");
    s3_ok(
        &router,
        later.case,
        &format!("/{BUCKET}/{}", later.key),
        &notebook(json!([code_cell("answer = 6 * 7")]), None),
    )
    .await;
    let answered = emr_ok(
        &router,
        "StartNotebookExecution",
        start_request(later.case, &cluster_id, Some(later.location.clone())),
    )
    .await;
    let now_served = answered["NotebookExecutionId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: the same request must be served once the object is there, got \
                 {answered}",
                later.case
            )
        })
        .to_string();
    assert_ne!(
        now_served, served_id,
        "case {:?}: the served call mints an execution of its own",
        later.case
    );
    let execution = described(&router, &now_served).await;
    assert_eq!(
        (
            execution["NotebookS3Location"]["Bucket"].as_str(),
            execution["NotebookS3Location"]["Key"].as_str(),
        ),
        (Some(later.bucket), Some(later.key)),
        "case {:?}: the execution reports the location that now holds the notebook, got \
         {execution}",
        later.case
    );
    expected_names.push(later.case.to_string());
    let mut names = listed_names(&router, &cluster_id).await;
    names.sort();
    expected_names.sort();
    assert_eq!(
        names, expected_names,
        "case {:?}: the served start is the only one the list gained",
        later.case
    );
}
