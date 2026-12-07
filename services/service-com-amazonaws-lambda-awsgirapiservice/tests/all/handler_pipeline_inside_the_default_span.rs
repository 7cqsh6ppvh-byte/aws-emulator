// SPDX-License-Identifier: CC0-1.0

//! The same conversion, driven by an armed `s3:ObjectCreated:*` notification on a function whose
//! create stated NO `Timeout` — the configuration a client that wires an upload-driven pipeline
//! and says nothing about the span really gets.
//!
//! The rule under test: **a bucket whose notification configuration names a Lambda function for
//! an event class publishes every object event whose key EVERY rule of the configuration's
//! key-name `Filter` admits to that function, with no further call from the client, and the
//! handler's own work then runs inside the span its function is configured for — the documented
//! default of 3 seconds when the create stated none; each rule is compared LITERALLY, a `prefix`
//! as a literal leading substring of the whole key and so not as a directory boundary, and a
//! `suffix` byte for byte and so case-sensitively.**
//!
//! What only this suite reaches is the two halves TOGETHER. The sibling
//! [`crate::handler_package_work_inside_its_span`] drives the same handler at every span a create
//! may state, from a client's own `Invoke`, where the answer itself reports whether the run was
//! stopped; here nothing waits for the run at all, so a run stopped on its deadline would be
//! indistinguishable from an event the filter excluded — the output prefix would simply stay
//! empty, which is exactly how a delivery that never happened looks. The admitted rows are
//! therefore read FIRST and the suppressed row's absence only after them, against a pipeline
//! known live and known to have drained an event.
//!
//! The handler judges no key itself: every record it is handed is converted. The row that expects
//! no output can only pass because Amazon S3 never published that key.
//!
//! The rows differ along what the rule generalises over: the shape of the key — directly under
//! the filtered prefix, several prefixes deeper under it, and differing from the `suffix` rule
//! only in the case of its characters.
//!
//! The harness is [`crate::handler_workbook_pipeline`]'s and the create is the sibling's, so none
//! of the three can drift from the way a client wires such a function. The suite RUNS handlers, so
//! it takes the target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::time::Duration;

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::call;
use crate::handler_package_work_inside_its_span::{
    given_function, given_pipeline_role, source_cells,
};
use crate::handler_workbook_pipeline::{
    assert_workbook_holds, csv_text, emulator, s3, s3_ok, BUCKET, FUNCTIONS_URI, OUTPUT_PREFIX,
};
use crate::invoke_request_id::one_invocation_stream_at_a_time;

/// The event class the configuration names: "you can enable notifications for every event of a
/// type by using the wildcard", so this is every object-created event of the bucket.
const OBJECT_CREATED: &str = "s3:ObjectCreated:*";

/// The service principal Amazon S3 publishes notifications under, and the action it performs on a
/// function destination ("for Amazon Web Services services, the principal is a domain-style
/// identifier that the service defines, such as s3.amazonaws.com", `AddPermission$Principal`).
const S3_PRINCIPAL: &str = "s3.amazonaws.com";
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// The two key-name rules the configuration's filter carries — the rule kinds `FilterRuleName`
/// publishes (`smithy_query(query="shape",shape="FilterRuleName")` reports `[prefix, suffix]`).
/// The handler writes under another prefix, which neither rule admits, so a conversion never
/// triggers another one.
const FILTER_PREFIX: &str = "raw/";
const FILTER_SUFFIX: &str = ".csv";

/// How long this suite waits for an object to APPEAR, and how often it looks. Generous: what it
/// waits for is an asynchronous delivery and a run of caller-supplied code on a host shared with
/// the rest of this test target, and nothing here asserts how long either took.
const APPEARS_WITHIN: Duration = Duration::from_secs(60);
const LOOK_AGAIN: Duration = Duration::from_millis(250);

/// How long a key no rule of the filter admits is watched before its absence is read as an
/// absence. Read only after the admitted rows have converted, so the pipeline is known live and
/// known to have drained an event by then.
const STAYS_ABSENT_FOR: Duration = Duration::from_secs(5);

/// One row: the key written, and whether every rule of the configuration's key-name filter admits
/// it.
struct Upload {
    case: &'static str,
    key: &'static str,
    admitted: bool,
}

/// The rows: a key directly under the filtered prefix, a key several prefixes deeper (a `prefix`
/// rule is a literal leading substring and not a directory boundary), and a key differing from
/// the `suffix` rule only in the case of its characters, which that rule does not admit.
const UPLOADS: [Upload; 3] = [
    Upload {
        case: "a key directly under the filtered prefix",
        key: "raw/flat.csv",
        admitted: true,
    },
    Upload {
        case: "a key several prefixes under the filtered prefix",
        key: "raw/nested/deep.csv",
        admitted: true,
    },
    Upload {
        case: "a key whose suffix differs from the rule's only in case",
        key: "raw/upper.CSV",
        admitted: false,
    },
];

/// Where the handler writes the package for the source `key`: its base name, under the output
/// prefix, which is what the handler's own `_output_key` builds.
fn output_key(key: &str) -> String {
    let base = key.rsplit('/').next().unwrap_or(key);
    let stem = base.rsplit_once('.').map_or(base, |(stem, _)| stem);
    format!("{OUTPUT_PREFIX}{stem}.xlsx")
}

/// Whether the object at `key` is held, looked for until [`APPEARS_WITHIN`] is up.
async fn held_within(router: &MultiServiceRouter, key: &str) -> bool {
    let until = std::time::Instant::now() + APPEARS_WITHIN;
    loop {
        let (status, _headers, _body) = s3(router, "GET", &format!("/{BUCKET}/{key}"), &[]).await;
        if (200..300).contains(&status) {
            return true;
        }
        if std::time::Instant::now() >= until {
            return false;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Whether the object at `key` stays absent for the whole of [`STAYS_ABSENT_FOR`].
async fn absent_throughout(router: &MultiServiceRouter, key: &str) -> bool {
    let until = std::time::Instant::now() + STAYS_ABSENT_FOR;
    loop {
        let (status, _headers, _body) = s3(router, "GET", &format!("/{BUCKET}/{key}"), &[]).await;
        if (200..300).contains(&status) {
            return false;
        }
        if std::time::Instant::now() >= until {
            return true;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// RULE: an armed notification converts every key its literal key-name filter admits, and the
/// handler's work runs inside the span a create that states no `Timeout` takes.
#[tokio::test]
async fn an_armed_notification_converts_at_the_span_a_create_that_states_none_takes() {
    let _stream = one_invocation_stream_at_a_time().await;
    let case = "an armed object-created notification, no Timeout stated";
    let router = emulator();
    let role = given_pipeline_role(&router, case, "default-span-event-role").await;
    let function = "default-span-event";
    let function_arn = given_function(&router, case, function, &role, None).await;

    // Amazon S3 invokes the function as its own service principal, which the function's own
    // resource policy is what admits — and which Amazon S3 reads before it records the
    // configuration ("in the case of Lambda destinations, Amazon S3 verifies that the Lambda
    // function permissions grant Amazon S3 permission to invoke the function from the Amazon S3
    // bucket", `PutBucketNotificationConfiguration`'s own documentation).
    let permitted = call(
        &router,
        "POST",
        &format!("{FUNCTIONS_URI}/{function}/policy"),
        &json!({
            "StatementId": "s3-invoke",
            "Action": INVOKE_ACTION,
            "Principal": S3_PRINCIPAL,
            "SourceArn": format!("arn:aws:s3:::{BUCKET}"),
        }),
    )
    .await;
    assert_eq!(
        permitted.status,
        201,
        "case {case:?}: expected AddPermission to answer 201, got {} {}",
        permitted.status,
        permitted.text()
    );

    s3_ok(&router, case, "PUT", &format!("/{BUCKET}"), &[]).await;
    // The configuration, in the elements the model's own `xmlName`s give it: the Lambda list is
    // `CloudFunctionConfiguration` and its ARN member is `CloudFunction`.
    let configuration = format!(
        "<NotificationConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
         <CloudFunctionConfiguration><Id>convert-the-upload</Id>\
         <CloudFunction>{function_arn}</CloudFunction>\
         <Event>{OBJECT_CREATED}</Event>\
         <Filter><S3Key>\
         <FilterRule><Name>prefix</Name><Value>{FILTER_PREFIX}</Value></FilterRule>\
         <FilterRule><Name>suffix</Name><Value>{FILTER_SUFFIX}</Value></FilterRule>\
         </S3Key></Filter></CloudFunctionConfiguration></NotificationConfiguration>"
    );
    s3_ok(
        &router,
        case,
        "PUT",
        &format!("/{BUCKET}?notification"),
        configuration.as_bytes(),
    )
    .await;

    // Every key is written with the same bytes, so a delivery that happened always converts.
    let cells = source_cells();
    for upload in &UPLOADS {
        s3_ok(
            &router,
            upload.case,
            "PUT",
            &format!("/{BUCKET}/{}", upload.key),
            csv_text(&cells).as_bytes(),
        )
        .await;
    }
    for upload in UPLOADS.iter().filter(|upload| upload.admitted) {
        let output = output_key(upload.key);
        assert!(
            held_within(&router, &output).await,
            "case {:?}: expected the armed notification to convert {:?} into {output:?} with no \
             further call, and nothing was ever written there",
            upload.case,
            upload.key
        );
        assert_workbook_holds(&router, upload.case, &output, &cells).await;
    }
    for upload in UPLOADS.iter().filter(|upload| !upload.admitted) {
        let output = output_key(upload.key);
        assert!(
            absent_throughout(&router, &output).await,
            "case {:?}: no rule of the filter admits {:?}, so nothing may be written at \
             {output:?}, and an object appeared there",
            upload.case,
            upload.key
        );
    }
}
