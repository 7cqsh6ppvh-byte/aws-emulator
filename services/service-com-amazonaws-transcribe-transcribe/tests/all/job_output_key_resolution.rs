// SPDX-License-Identifier: CC0-1.0

//! WHICH OBJECT a finished job's output document is written to and reported at, end to
//! end over the wire: a start, the family's reader polled until the job is finished, a
//! plain object-store GET of the key the job reports, and a GET of the key the OTHER
//! reading of the same request would have used, which must hold nothing.
//!
//! THE RULES THESE ROWS ASSERT, one per family of output member:
//!
//! * `OutputKey` (`StartTranscriptionJob`, `StartMedicalTranscriptionJob`) is used "to
//!   specify the output location of your transcript and, optionally, a unique name for
//!   your output file", with "The default name for your transcription output is the same
//!   as the name you specified for your transcription job" (model doc for
//!   `StartTranscriptionJobRequest$OutputKey`) — and what decides between those two
//!   readings of one value is the key's TRAILING SEPARATOR: a key ending in `/` is a
//!   folder, so the file in it is named for the job, and any other key names the output
//!   object itself and is used verbatim, with nothing appended.
//! * `OutputLocation` (`StartCallAnalyticsJob`) takes a whole URI, documented in three
//!   forms — a bucket, a folder in one, and a file — and "Unless you specify a file name
//!   (option 3), the name of your output file has a default value that matches the name
//!   you specified for your transcription job using the CallAnalyticsJobName parameter"
//!   (model doc for `StartCallAnalyticsJobRequest$OutputLocation`). A location naming a
//!   FOLDER does not hold that file directly: this family keeps its results in a folder
//!   of its own under the caller's, so the document is at
//!   `<folder>/analytics/<CallAnalyticsJobName>.json` — which is where a client
//!   following the family's layout, or listing that prefix to collect per-job results,
//!   looks for it.
//!
//! The rows differ along what each rule generalises over: whether the key carries a
//! trailing separator, whether it carries the transcript's own extension, how deep it
//! is, whether the request names one at all, which family of start the key came from,
//! and — for the Call Analytics location — each documented form of the URI.
//!
//! The emulator mounted here holds Amazon S3 beside Transcribe on ONE shared engine and
//! stages the media every row names, reusing the harness the media-resolution suite
//! stands up (`crate::media_object_resolution`) and the finished-job poll and document
//! check of the sibling output suite (`crate::job_output_objects`) rather than building
//! either a second time.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::job_output_objects::{assert_document, finished_job, object_path, Family, Row};
use crate::media_object_resolution::{call, emulator, given_bucket, given_staged_media, s3};

/// The bucket every row directs its output into, created before any start names it — as
/// the real service requires of a caller-named output bucket.
const OUTPUT_BUCKET: &str = "example-output-key-rule";

/// One row of the `OutputKey` table: what the start asks for, and the object key the
/// finished job must therefore report and have written.
struct KeyCase {
    /// What this row varies, named in every assertion it fails.
    case: &'static str,
    family: Family,
    name: &'static str,
    /// `OutputKey` as the start names it; `None` for a start that names none.
    key: Option<&'static str>,
    /// The key under [`OUTPUT_BUCKET`] the transcript must be reported at and stored at.
    expected: &'static str,
    /// The key the OTHER reading of this row's `OutputKey` would have put the document
    /// at, which must hold nothing.
    other: &'static str,
}

/// The rows: both families that take an `OutputKey`, each form the member can take (a
/// key with no trailing separator, one with it, one carrying the transcript's own
/// extension, a single-segment one, a deeply nested one) and a start that names none.
fn output_key_cases() -> Vec<KeyCase> {
    vec![
        KeyCase {
            case: "a transcription OutputKey with no trailing separator names the object",
            family: Family::Transcription,
            name: "key-exact",
            key: Some("reports/daily"),
            expected: "reports/daily",
            other: "reports/daily/key-exact.json",
        },
        KeyCase {
            case: "a transcription OutputKey with a trailing separator names a folder",
            family: Family::Transcription,
            name: "key-folder",
            key: Some("archive/weekly/"),
            expected: "archive/weekly/key-folder.json",
            other: "archive/weekly",
        },
        KeyCase {
            case: "a transcription OutputKey carrying the transcript's own extension",
            family: Family::Transcription,
            name: "key-file",
            key: Some("reports/named.json"),
            expected: "reports/named.json",
            other: "reports/named.json/key-file.json",
        },
        KeyCase {
            case: "a transcription OutputKey of one segment",
            family: Family::Transcription,
            name: "key-flat",
            key: Some("flat-output"),
            expected: "flat-output",
            other: "flat-output/key-flat.json",
        },
        KeyCase {
            case: "a deeply nested transcription OutputKey",
            family: Family::Transcription,
            name: "key-deep",
            key: Some("one/two/three/four"),
            expected: "one/two/three/four",
            other: "one/two/three/four/key-deep.json",
        },
        KeyCase {
            case: "a transcription start naming no OutputKey at all",
            family: Family::Transcription,
            name: "key-absent",
            key: None,
            expected: "key-absent.json",
            // The job's name is the default FILE name, not a folder of its own.
            other: "key-absent/key-absent.json",
        },
        KeyCase {
            case: "a medical OutputKey with no trailing separator names the object",
            family: Family::Medical,
            name: "key-medical-exact",
            key: Some("clinic/visit"),
            expected: "clinic/visit",
            other: "clinic/visit/key-medical-exact.json",
        },
        KeyCase {
            case: "a medical OutputKey with a trailing separator names a folder",
            family: Family::Medical,
            name: "key-medical-folder",
            key: Some("clinic/visits/"),
            expected: "clinic/visits/key-medical-folder.json",
            other: "clinic/visits",
        },
        KeyCase {
            case: "a medical start naming no OutputKey at all",
            family: Family::Medical,
            name: "key-medical-absent",
            key: None,
            expected: "key-medical-absent.json",
            other: "key-medical-absent/key-medical-absent.json",
        },
    ]
}

/// One row of the Call Analytics table: the `OutputLocation` form the start names, and
/// the object key the finished job must therefore report and have written.
struct LocationCase {
    /// What this row varies, named in every assertion it fails.
    case: &'static str,
    name: &'static str,
    /// What follows the bucket in the `OutputLocation` the start names — empty for the
    /// documented bucket-alone form.
    under_bucket: &'static str,
    /// The key under [`OUTPUT_BUCKET`] the transcript must be reported at and stored at.
    expected: &'static str,
    /// The key this family's own folder segment keeps the document OUT of, which must
    /// hold nothing.
    other: &'static str,
    /// The prefix a client lists to collect this family's results, which must hold
    /// [`Self::expected`]; `None` for a location naming the output file itself, which
    /// names no folder of this family.
    listed: Option<&'static str>,
}

/// The rows: each form `OutputLocation` documents (a bucket alone, a folder in one, the
/// output file itself), a folder spelled without its trailing separator, and a nested
/// folder.
fn output_location_cases() -> Vec<LocationCase> {
    vec![
        LocationCase {
            case: "a Call Analytics OutputLocation naming a folder with its separator",
            name: "ca-folder",
            under_bucket: "/calls-a/",
            expected: "calls-a/analytics/ca-folder.json",
            other: "calls-a/ca-folder.json",
            listed: Some("calls-a/"),
        },
        LocationCase {
            case: "a Call Analytics OutputLocation naming a folder without its separator",
            name: "ca-bare",
            under_bucket: "/calls-b",
            expected: "calls-b/analytics/ca-bare.json",
            other: "calls-b/ca-bare.json",
            listed: Some("calls-b/"),
        },
        LocationCase {
            case: "a Call Analytics OutputLocation naming the bucket alone",
            name: "ca-bucket",
            under_bucket: "",
            expected: "analytics/ca-bucket.json",
            other: "ca-bucket.json",
            listed: Some("analytics/"),
        },
        LocationCase {
            case: "a Call Analytics OutputLocation naming a nested folder",
            name: "ca-nested",
            under_bucket: "/calls-d/inner/",
            expected: "calls-d/inner/analytics/ca-nested.json",
            other: "calls-d/inner/ca-nested.json",
            listed: Some("calls-d/inner/"),
        },
        LocationCase {
            case: "a Call Analytics OutputLocation naming the output file itself",
            name: "ca-file",
            under_bucket: "/calls-c/chosen-call.json",
            expected: "calls-c/chosen-call.json",
            // Nothing is inserted into a location that already names the file.
            other: "calls-c/analytics/chosen-call.json",
            listed: None,
        },
    ]
}

/// A `Row` of the sibling suite's table standing for one case here, so the poll that
/// waits for a finished job is the one that suite already spells: `finished_job` reads
/// only the family, the job's name and the case to name in its own assertions.
fn polled(case: &'static str, family: Family, name: &'static str) -> Row {
    Row {
        case,
        family,
        name,
        output: || json!({}),
        buckets: &[],
        locations: 1,
    }
}

/// The one output location a finished job of these families reports.
fn reported_location(case: &str, family: Family, job: &Value) -> String {
    let locations = family.reported_locations(job);
    assert_eq!(
        locations.len(),
        1,
        "case {case:?}: a job asking for one transcript reports one output location, \
         got {locations:?}"
    );
    locations[0].clone()
}

/// Assert the document the finished job owes is at `path` and nothing is at `absent`.
async fn assert_stored_only_at(
    router: &MultiServiceRouter,
    family: Family,
    case: &str,
    name: &str,
    path: &str,
    absent: &str,
) {
    let (status, body) = s3(router, "GET", path, &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the key the job reports must hold its document, got HTTP \
         {status} from {path} with body {:?}",
        String::from_utf8_lossy(&body)
    );
    assert_document(family, case, name, path, &body);

    let (status, body) = s3(router, "GET", absent, &[]).await;
    assert_eq!(
        status, 404,
        "case {case:?}: nothing must be stored at {absent}, the key the other reading \
         of the request would have used, got HTTP {status} with body {:?}",
        String::from_utf8_lossy(&body)
    );
}

/// `ListObjectsV2` over `prefix`: the keys the output bucket holds under it, as a client
/// collecting a folder's results reads them.
async fn listed_keys(router: &MultiServiceRouter, case: &str, prefix: &str) -> Vec<String> {
    let path = format!("/{OUTPUT_BUCKET}?list-type=2&prefix={prefix}");
    let (status, body) = s3(router, "GET", &path, &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: listing {prefix:?} must answer, got HTTP {status} with body {:?}",
        String::from_utf8_lossy(&body)
    );
    let listing = String::from_utf8_lossy(&body).to_string();
    listing
        .split("<Key>")
        .skip(1)
        .filter_map(|rest| rest.split("</Key>").next())
        .map(str::to_string)
        .collect()
}

/// The trailing separator on `OutputKey`, and nothing else, decides whether the key
/// names the output object or a folder to put the job's file in.
#[tokio::test]
async fn the_trailing_separator_on_output_key_decides_the_object_name() {
    let router = emulator();
    given_staged_media(&router).await;
    given_bucket(&router, OUTPUT_BUCKET).await;

    let cases = output_key_cases();
    for case in &cases {
        let mut request = case.family.start_request(case.name);
        request["OutputBucketName"] = json!(OUTPUT_BUCKET);
        if let Some(key) = case.key {
            request["OutputKey"] = json!(key);
        }
        call(&router, case.family.start(), request)
            .await
            .ok(case.case);
    }

    for case in &cases {
        let job = finished_job(&router, &polled(case.case, case.family, case.name)).await;
        let reported = reported_location(case.case, case.family, &job);
        let expected = format!("/{OUTPUT_BUCKET}/{}", case.expected);
        assert_eq!(
            object_path(case.case, &reported),
            expected,
            "case {:?}: expected the transcript at {expected}, got {reported:?}",
            case.case
        );
        assert_stored_only_at(
            &router,
            case.family,
            case.case,
            case.name,
            &expected,
            &format!("/{OUTPUT_BUCKET}/{}", case.other),
        )
        .await;
    }
}

/// A Call Analytics `OutputLocation` naming a folder holds the job's output under this
/// family's own folder segment, both where the job reports it and where it is stored.
#[tokio::test]
async fn a_call_analytics_folder_location_holds_its_output_under_the_family_folder() {
    let router = emulator();
    given_staged_media(&router).await;
    given_bucket(&router, OUTPUT_BUCKET).await;

    let cases = output_location_cases();
    for case in &cases {
        let mut request = Family::CallAnalytics.start_request(case.name);
        request["OutputLocation"] = json!(format!(
            "s3://{OUTPUT_BUCKET}{under_bucket}",
            under_bucket = case.under_bucket
        ));
        call(&router, Family::CallAnalytics.start(), request)
            .await
            .ok(case.case);
    }

    for case in &cases {
        let job =
            finished_job(&router, &polled(case.case, Family::CallAnalytics, case.name)).await;
        let reported = reported_location(case.case, Family::CallAnalytics, &job);
        let expected = format!("/{OUTPUT_BUCKET}/{}", case.expected);
        assert_eq!(
            object_path(case.case, &reported),
            expected,
            "case {:?}: expected the transcript at {expected}, got {reported:?}",
            case.case
        );
        assert_stored_only_at(
            &router,
            Family::CallAnalytics,
            case.case,
            case.name,
            &expected,
            &format!("/{OUTPUT_BUCKET}/{}", case.other),
        )
        .await;

        // What a client that collects a folder's per-job results sees: the listing of
        // the prefix it watches holds the job's document.
        if let Some(prefix) = case.listed {
            let held = listed_keys(&router, case.case, prefix).await;
            assert!(
                held.iter().any(|key| key == case.expected),
                "case {:?}: no {:?} in the listing of {prefix:?}; it holds {held:?}",
                case.case,
                case.expected
            );
        }
    }
}
