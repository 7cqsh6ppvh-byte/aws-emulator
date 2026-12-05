// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the two request-metric counters a bucket publishes about the requests
//! whose objects are named in the request DOCUMENT rather than in its address: the browser-form
//! `POST` of an object and the multi-object delete.
//!
//! RULE under test: every HTTP request this service serves on a bucket contributes exactly
//! ONE observation to `AllRequests` and one to the counter of its own type, for each metrics
//! configuration of that bucket whose `Filter` selects the request — one per REQUEST, however
//! many objects that request names. `PostRequests` is "the number of HTTP POST requests made
//! to an Amazon S3 bucket", and `DeleteRequests` "also includes Delete Multiple Objects
//! requests" and "shows the number of requests, not the number of objects deleted" (Amazon S3
//! User Guide, *Amazon S3 CloudWatch request metrics*) — so a `DeleteObjects` naming a thousand
//! keys is one `DeleteRequests` observation, and it is counted as a DELETE rather than as the
//! `POST` it travels as.
//!
//! A request that names its objects in its own request DOCUMENT falls under the configurations
//! whose filter selects a key it named there: the multi-object delete's `Delete` document, and
//! the browser form's `key` field — with `${filename}` in it standing for the name of the
//! attached file, so the configuration a form upload falls under is the one selecting the
//! object it stored.
//!
//! The rows span what the rule generalises over: which verb the request is (the form upload,
//! the multi-object delete, the single-object delete, the write and the listing it is measured
//! beside), how many objects one request names (one, two, three, and a batch larger than any
//! row spells by hand), how many such requests the client makes, which status class the answer
//! carried, and which filter form the bucket carries (none, so the configuration covers the
//! whole bucket, and a prefix, which selects some of the objects the requests name and not
//! others). The recorded cases — two presigned-form uploads beside one control write and a
//! listing, and two `DeleteObjects` naming two keys and one — are two of those rows.
//!
//! Read where a client reads them: through CloudWatch's own `GetMetricStatistics`, with both
//! services mounted on the one shared engine the router assembles.

use serde_json::{json, Value};
use service_com_amazonaws_s3_amazons3::service::request_metrics::{
    ALL_REQUESTS, BUCKET_NAME_DIMENSION, DELETE_REQUESTS, FILTER_ID_DIMENSION, FIVE_XX_ERRORS,
    FOUR_XX_ERRORS, GET_REQUESTS, LIST_REQUESTS, NAMESPACE, POST_REQUESTS, PUT_REQUESTS,
};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{create_bucket, send, send_bytes};
use super::bucket_metrics_configuration::{put_metrics, Filter};
use super::object_and_tagging_roundtrip::put_object;
use super::object_batch_deletion::delete_objects;
use super::post_object_form_upload::{
    authentication_fields, form_document, form_media_type, permissive_policy,
};
use super::request_metrics::{cloudwatch, emulator, now_secs, total_of, PERIOD_SECS, WINDOW_SECS};

/// The name the browser states for the file a form attaches, and the bytes it carries: one
/// file serves every upload of this suite, because what is under test is how many requests
/// were counted rather than what they stored.
const FILE_NAME: &str = "upload.csv";
const FILE_BYTES: &[u8] = b"a,b,c\n1,2,3\n";

/// The bytes a control write carries.
const OBJECT_BYTES: &[u8] = b"object-bytes";

/// `fields` with the presentation that authenticates a form upload added, which is what every
/// form of this suite submits beside the fields its own row names.
fn submitted_form(fields: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut submitted: Vec<(String, String)> = fields
        .iter()
        .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
        .collect();
    submitted.extend(authentication_fields(&permissive_policy()));
    submitted
}

/// Those fields as the borrowed pairs a form document is built from.
fn borrowed(fields: &[(String, String)]) -> Vec<(&str, &str)> {
    fields
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect()
}

/// How many keys the row that names more keys than it spells deletes in ONE request: enough to
/// tell "one per request" from "one per key" without filling a bucket.
const BATCH_KEYS: usize = 12;

/// One request a row's client makes.
#[derive(Debug)]
enum Call {
    /// A write of an object, the control every row measures its other counters beside.
    Put { key: &'static str },
    /// A browser-form upload of an object: `POST /<bucket>/` with a `multipart/form-data`
    /// document naming the key.
    PostForm { key: &'static str },
    /// A browser-form upload the form itself earns a refusal for: a document naming no `key`
    /// field at all, which S3 answers `400 InvalidArgument` — a `POST` request of the bucket
    /// like any other.
    RefusedPostForm,
    /// A listing of the bucket's contents.
    List,
    /// A delete of ONE object, addressed by its key.
    Delete { key: &'static str },
    /// A multi-object delete naming these keys in its own `Delete` document.
    DeleteObjects { keys: &'static [&'static str] },
    /// A multi-object delete naming [`BATCH_KEYS`] keys written from one prefix, which no row
    /// spells out.
    DeleteBatch { prefix: &'static str },
}

/// What one series must report over the window: the configuration id it is dimensioned by, the
/// metric, and the `Sum` — or `None` for a series the bucket must not publish at all, which is
/// what tells "no request fell under this configuration" from "every request that did was
/// counted".
type Expectation = (&'static str, &'static str, Option<f64>);

/// One row of the table: a case name, the bucket, the metrics configurations it carries, the
/// requests the client then makes, and what each series must report.
struct Row {
    case: &'static str,
    bucket: &'static str,
    configurations: Vec<(&'static str, Option<Filter>)>,
    calls: Vec<Call>,
    expected: Vec<Expectation>,
}

/// The table.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "two form uploads beside a control write and a listing",
            bucket: "post-metrics-whole-bucket",
            configurations: vec![("EntireBucket", None)],
            calls: vec![
                Call::Put { key: "control" },
                Call::PostForm { key: "form/one" },
                Call::PostForm { key: "form/two" },
                Call::List,
            ],
            expected: vec![
                ("EntireBucket", PUT_REQUESTS, Some(1.0)),
                ("EntireBucket", POST_REQUESTS, Some(2.0)),
                ("EntireBucket", LIST_REQUESTS, Some(1.0)),
                ("EntireBucket", ALL_REQUESTS, Some(4.0)),
                ("EntireBucket", DELETE_REQUESTS, None),
                ("EntireBucket", GET_REQUESTS, None),
            ],
        },
        Row {
            case: "one form upload",
            bucket: "post-metrics-one-upload",
            configurations: vec![("EntireBucket", None)],
            calls: vec![Call::PostForm { key: "only" }],
            expected: vec![
                ("EntireBucket", POST_REQUESTS, Some(1.0)),
                ("EntireBucket", ALL_REQUESTS, Some(1.0)),
                ("EntireBucket", PUT_REQUESTS, None),
            ],
        },
        Row {
            case: "a form upload the form itself is refused for is still a POST request of the \
                   bucket",
            bucket: "post-metrics-refused-upload",
            configurations: vec![("EntireBucket", None)],
            calls: vec![
                Call::PostForm { key: "served" },
                Call::RefusedPostForm,
            ],
            expected: vec![
                ("EntireBucket", POST_REQUESTS, Some(2.0)),
                ("EntireBucket", ALL_REQUESTS, Some(2.0)),
                // "With a value of either 0 or 1": the refused upload observes 1 and the
                // served one 0, so the window's Sum is how many uploads failed that way.
                ("EntireBucket", FOUR_XX_ERRORS, Some(1.0)),
                ("EntireBucket", FIVE_XX_ERRORS, Some(0.0)),
            ],
        },
        Row {
            case: "a prefix-filtered configuration counts the form upload whose key falls under \
                   its prefix, beside an unfiltered one counting every request",
            bucket: "post-metrics-prefixed",
            configurations: vec![
                ("EntireBucket", None),
                ("uploads", Some(Filter::Prefix("uploads/".to_string()))),
            ],
            calls: vec![
                Call::Put {
                    key: "uploads/one",
                },
                Call::Put {
                    key: "elsewhere/two",
                },
                Call::PostForm {
                    key: "uploads/three",
                },
                Call::PostForm {
                    key: "elsewhere/four",
                },
            ],
            expected: vec![
                ("EntireBucket", PUT_REQUESTS, Some(2.0)),
                ("EntireBucket", POST_REQUESTS, Some(2.0)),
                ("EntireBucket", ALL_REQUESTS, Some(4.0)),
                ("uploads", PUT_REQUESTS, Some(1.0)),
                ("uploads", POST_REQUESTS, Some(1.0)),
                ("uploads", ALL_REQUESTS, Some(2.0)),
            ],
        },
        Row {
            case: "the form upload whose key fills in the name of the attached file falls under \
                   the prefix of the object it stored",
            bucket: "post-metrics-filename-placeholder",
            configurations: vec![
                ("uploads", Some(Filter::Prefix("uploads/".to_string()))),
                ("elsewhere", Some(Filter::Prefix("elsewhere/".to_string()))),
            ],
            calls: vec![Call::PostForm {
                // `${filename}` stands for the name of the attached file, so this stores
                // `uploads/<FILE_NAME>`.
                key: "uploads/${filename}",
            }],
            expected: vec![
                ("uploads", POST_REQUESTS, Some(1.0)),
                ("uploads", ALL_REQUESTS, Some(1.0)),
                ("elsewhere", POST_REQUESTS, None),
                ("elsewhere", ALL_REQUESTS, None),
            ],
        },
        Row {
            case: "two multi-object deletes, one naming two keys and one naming one",
            bucket: "delete-metrics-whole-bucket",
            configurations: vec![("EntireBucket", None)],
            calls: vec![
                Call::Put { key: "one" },
                Call::Put { key: "two" },
                Call::Put { key: "three" },
                Call::DeleteObjects {
                    keys: &["one", "two"],
                },
                Call::DeleteObjects { keys: &["three"] },
            ],
            expected: vec![
                ("EntireBucket", PUT_REQUESTS, Some(3.0)),
                ("EntireBucket", DELETE_REQUESTS, Some(2.0)),
                ("EntireBucket", ALL_REQUESTS, Some(5.0)),
                // The multi-object delete travels as an HTTP `POST`, and is counted as the
                // DELETE its own counter's definition names it.
                ("EntireBucket", POST_REQUESTS, None),
            ],
        },
        Row {
            case: "one multi-object delete naming more keys than a row spells is one request",
            bucket: "delete-metrics-batch",
            configurations: vec![("EntireBucket", None)],
            calls: vec![Call::DeleteBatch { prefix: "batch/" }],
            expected: vec![
                // The writes that filled the batch are counted too: one per key, because each
                // was its own request.
                ("EntireBucket", PUT_REQUESTS, Some(BATCH_KEYS as f64)),
                ("EntireBucket", DELETE_REQUESTS, Some(1.0)),
                ("EntireBucket", ALL_REQUESTS, Some(BATCH_KEYS as f64 + 1.0)),
            ],
        },
        Row {
            case: "the delete of one key and the multi-object delete count into the same \
                   counter",
            bucket: "delete-metrics-both-forms",
            configurations: vec![("EntireBucket", None)],
            calls: vec![
                Call::Put { key: "single" },
                Call::Put { key: "batched" },
                Call::Delete { key: "single" },
                Call::DeleteObjects { keys: &["batched"] },
            ],
            expected: vec![
                ("EntireBucket", PUT_REQUESTS, Some(2.0)),
                ("EntireBucket", DELETE_REQUESTS, Some(2.0)),
                ("EntireBucket", ALL_REQUESTS, Some(4.0)),
            ],
        },
        Row {
            case: "a prefix-filtered configuration counts the multi-object delete that named a \
                   key under it and not the one that named none",
            bucket: "delete-metrics-prefixed",
            configurations: vec![("reports", Some(Filter::Prefix("reports/".to_string())))],
            calls: vec![
                Call::Put { key: "reports/a" },
                Call::Put { key: "elsewhere/b" },
                Call::DeleteObjects {
                    keys: &["reports/a", "elsewhere/b"],
                },
                Call::DeleteObjects {
                    keys: &["elsewhere/b"],
                },
            ],
            expected: vec![
                ("reports", PUT_REQUESTS, Some(1.0)),
                ("reports", DELETE_REQUESTS, Some(1.0)),
                ("reports", ALL_REQUESTS, Some(2.0)),
            ],
        },
    ]
}

/// The keys the batch row writes and then deletes in one request.
fn batch_keys(prefix: &str) -> Vec<String> {
    (0..BATCH_KEYS).map(|at| format!("{prefix}{at}")).collect()
}

/// `POST /<bucket>/` — the browser-form upload of one object under `key`, which S3 answers
/// `204` when the form asks for no other status.
///
/// The form carries the presentation that AUTHENTICATES one
/// ([`super::post_object_form_upload::authentication_fields`]), which is what S3 serves an
/// upload on; what is under test here is how many requests were counted.
async fn post_form(router: &MultiServiceRouter, bucket: &str, key: &str, case: &str) {
    let media_type = form_media_type();
    let submitted = submitted_form(&[("key", key)]);
    let answer = send_bytes(
        router,
        "POST",
        &format!("/{bucket}/"),
        &[("content-type", media_type.as_str())],
        &form_document(&borrowed(&submitted), Some((FILE_NAME, FILE_BYTES, None))),
    )
    .await;
    assert_eq!(
        answer.status,
        204,
        "case {case:?}: the form upload of {key:?} must be served 204, got {} with body {:?}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );
}

/// Drive one of a row's calls through S3's own wire, requiring that it was served.
async fn drive(router: &MultiServiceRouter, bucket: &str, call: &Call, case: &str) {
    match call {
        Call::Put { key } => {
            let answer = put_object(router, bucket, key, OBJECT_BYTES, &[]).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: the write of {key:?} must be served, got {}",
                answer.status
            );
        }
        Call::PostForm { key } => post_form(router, bucket, key, case).await,
        Call::RefusedPostForm => {
            // A document carrying the file and no `key` field: the upload S3 refuses with
            // `InvalidArgument`, which is a served answer of this bucket all the same.
            let media_type = form_media_type();
            let submitted = submitted_form(&[]);
            let answer = send_bytes(
                router,
                "POST",
                &format!("/{bucket}/"),
                &[("content-type", media_type.as_str())],
                &form_document(&borrowed(&submitted), Some((FILE_NAME, FILE_BYTES, None))),
            )
            .await;
            assert_eq!(
                answer.status,
                400,
                "case {case:?}: a form naming no key must be refused 400, got {} with body \
                 {:?}",
                answer.status,
                String::from_utf8_lossy(&answer.body)
            );
        }
        Call::List => {
            let answer = send(router, "GET", &format!("/{bucket}?list-type=2"), &[], "").await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: the listing must be served, got {}",
                answer.status
            );
        }
        Call::Delete { key } => {
            let answer =
                send_bytes(router, "DELETE", &format!("/{bucket}/{key}"), &[], b"").await;
            assert_eq!(
                answer.status, 204,
                "case {case:?}: the delete of {key:?} must be served, got {}",
                answer.status
            );
        }
        Call::DeleteObjects { keys } => {
            let identifiers: Vec<(&str, Option<&str>)> =
                keys.iter().map(|key| (*key, None)).collect();
            let answer = delete_objects(router, bucket, &identifiers, false).await;
            assert_eq!(
                answer.status,
                200,
                "case {case:?}: the delete of {keys:?} must be served, got {} with body {:?}",
                answer.status,
                String::from_utf8_lossy(&answer.body)
            );
            assert!(
                !String::from_utf8_lossy(&answer.body).contains("<Error>"),
                "case {case:?}: the delete of {keys:?} must report no error, got body {:?}",
                String::from_utf8_lossy(&answer.body)
            );
        }
        Call::DeleteBatch { prefix } => {
            let keys = batch_keys(prefix);
            for key in &keys {
                let answer = put_object(router, bucket, key, OBJECT_BYTES, &[]).await;
                assert_eq!(
                    answer.status, 200,
                    "case {case:?}: the write of {key:?} must be served, got {}",
                    answer.status
                );
            }
            let identifiers: Vec<(&str, Option<&str>)> =
                keys.iter().map(|key| (key.as_str(), None)).collect();
            let answer = delete_objects(router, bucket, &identifiers, false).await;
            assert_eq!(
                answer.status,
                200,
                "case {case:?}: the delete of {} keys must be served, got {} with body {:?}",
                keys.len(),
                answer.status,
                String::from_utf8_lossy(&answer.body)
            );
        }
    }
}

/// `GetMetricStatistics` over one configuration's series of `metric`: its datapoints, each
/// `{Timestamp, Sum}`, across the whole span around the requests.
async fn datapoints(
    router: &MultiServiceRouter,
    bucket: &str,
    filter_id: &str,
    metric: &str,
    window: (f64, f64),
) -> Vec<Value> {
    let answered = cloudwatch(
        router,
        "GetMetricStatistics",
        &json!({
            "Namespace": NAMESPACE,
            "MetricName": metric,
            "Dimensions": [
                {"Name": BUCKET_NAME_DIMENSION, "Value": bucket},
                {"Name": FILTER_ID_DIMENSION, "Value": filter_id},
            ],
            "StartTime": window.0,
            "EndTime": window.1,
            "Period": PERIOD_SECS,
            "Statistics": ["Sum", "SampleCount"],
        }),
    )
    .await;
    answered
        .get("Datapoints")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// RULE: a request on a bucket's contents is counted once into `AllRequests` and once into the
/// counter of its own type — the form upload into `PostRequests`, the multi-object delete into
/// `DeleteRequests`, once per REQUEST and not per key — under every metrics configuration whose
/// filter selects an object that request named, and under no other.
#[tokio::test]
async fn a_request_naming_its_objects_in_its_document_is_counted_once_per_request() {
    for row in rows() {
        let case = row.case;
        let bucket = row.bucket;
        let router = emulator();
        let opened = now_secs();

        let created = create_bucket(&router, bucket, None, None).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: the bucket must be created first, got {}",
            created.status
        );
        for (id, filter) in &row.configurations {
            let put = put_metrics(&router, bucket, id, filter.as_ref()).await;
            assert_eq!(
                put.status, 204,
                "case {case:?}: the configuration {id:?} must be stored, got {} with body {:?}",
                put.status,
                String::from_utf8_lossy(&put.body)
            );
        }
        for call in &row.calls {
            drive(&router, bucket, call, case).await;
        }

        let window = (opened - WINDOW_SECS, now_secs() + WINDOW_SECS);
        for (filter_id, metric, expected) in &row.expected {
            let points = datapoints(&router, bucket, filter_id, metric, window).await;
            match expected {
                None => assert!(
                    points.is_empty(),
                    "case {case:?}: {metric} under {filter_id:?} must have no datapoint at \
                     all, got {points:?}"
                ),
                Some(sum) => {
                    let actual = total_of(&points, "Sum");
                    assert!(
                        !points.is_empty() && (actual - sum).abs() < f64::EPSILON,
                        "case {case:?}: {metric} under {filter_id:?} must sum to {sum}, got \
                         {actual} from {points:?}"
                    );
                    // One request is ONE sample of every series it observes, which is what
                    // makes a counter's `Sum` a count of requests rather than of anything a
                    // request carried. A request COUNTER observes 1 per request, so its
                    // sample count is its sum; the two error series observe "either 0 or 1"
                    // per request, so their sample count is how many requests were counted at
                    // all — the row's own `AllRequests` figure.
                    let expected_samples = if *metric == FOUR_XX_ERRORS || *metric == FIVE_XX_ERRORS
                    {
                        row.expected
                            .iter()
                            .find_map(|(id, name, counted)| {
                                (id == filter_id && *name == ALL_REQUESTS).then_some(*counted)
                            })
                            .flatten()
                    } else {
                        Some(*sum)
                    };
                    if let Some(expected_samples) = expected_samples {
                        let samples = total_of(&points, "SampleCount");
                        assert!(
                            (samples - expected_samples).abs() < f64::EPSILON,
                            "case {case:?}: {metric} under {filter_id:?} must fold \
                             {expected_samples} observations, got {samples} from {points:?}"
                        );
                    }
                }
            }
        }
    }
}
