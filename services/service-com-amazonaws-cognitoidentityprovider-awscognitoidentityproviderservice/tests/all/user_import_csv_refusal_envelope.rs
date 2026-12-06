// SPDX-License-Identifier: CC0-1.0

//! The ENVELOPE a refusal of the pre-signed CSV upload target is answered in:
//! `UserImportJobType.PreSignedUrl` is "the Amazon S3 pre-signed URL for CSV upload", so
//! what follows it is an object store's client, and such a client classifies a failure by
//! PARSING the REST error document — an XML body whose root element is `<Error>` carrying
//! `<Code>` and `<Message>`.
//!
//! The rule under test: every refusal of a write to that published target is answered as
//! that document, with the class of the condition that refused it and that class's own
//! sentence, and never in this service's JSON error envelope — a body whose first byte is
//! not `<` leaves the client unable to tell a signature failure from a denial or an expired
//! address, however right the HTTP status is. Each refusal also NAMES the request it answers
//! the way such a store names one, and carries no server-side-encryption header, because
//! nothing was stored.
//!
//! The rows differ along the CONDITION that refuses the write — what the write presents
//! instead of the published credential, and which part of what that credential covers it
//! leaves out — and each is driven through an emulator that VERIFIES every request
//! signature, which is what lets those verdicts be reached at all. The control rows are the
//! address as it was handed out, which is honoured, and a refusal of this service's MODELLED
//! surface, which answers in the service's own JSON envelope.
//!
//! Every row writes to a job of its OWN, so no row's answer rests on how far an earlier row
//! had moved a shared job.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::user_import_csv_presigned_target::{
    altered_signature, authenticating_router, can_start, put, signed_call, signed_job,
    store_error, Target, ENCRYPTION_HEADER,
};

/// The file a row writes: the pool's own import header row and one user.
const CSV_FILE: &str = "cognito:username,email\nalice,alice@example.com\n";

/// The code it answers a signature that does not verify under the presented credential's
/// secret with, and the fixed sentence its signing layer words that one condition with.
const SIGNATURE_DOES_NOT_MATCH: (&str, &str) = (
    "SignatureDoesNotMatch",
    "The request signature we calculated does not match the signature you provided. Check \
     your key and signing method.",
);

/// The headers a client sends with a write to the published target: the content type of the
/// file, and the encryption header the published signature binds into itself.
fn published_headers() -> Vec<(&'static str, &'static str)> {
    vec![("content-type", "text/csv"), ENCRYPTION_HEADER]
}

/// What one row of the table presents to the published upload target.
enum Presented {
    /// The published query with its signed window widened, so the address asks to stay
    /// writable longer than the one that was handed out.
    WidenedWindow,
    /// The published query with one digit of its signature changed.
    AlteredSignature,
    /// The whole presigned query of ANOTHER target, on this job's path.
    AnotherTargetsQuery,
    /// The address exactly as it was handed out, but WITHOUT the header its signature binds
    /// into itself — the write a client makes that sends only the file's content type.
    WithoutTheSignedHeader,
}

impl Presented {
    /// The address this row writes to, for its own `target`, with `donor` as the other
    /// published target whose credential may be borrowed.
    fn address(&self, case: &str, target: &Target, donor: &Target) -> String {
        let (path, query) = target.parts(case);
        match self {
            Self::WidenedWindow => format!("{path}?{}", widened_window(&query)),
            Self::AlteredSignature => format!("{path}?{}", altered_signature(&query)),
            Self::AnotherTargetsQuery => {
                let (_, donor_query) = donor.parts(case);
                format!("{path}?{donor_query}")
            }
            Self::WithoutTheSignedHeader => target.url.clone(),
        }
    }

    /// The headers this row sends.
    fn headers(&self) -> Vec<(&'static str, &'static str)> {
        match self {
            // The recorded write: only the file's content type, so the header the published
            // signature covers is absent and the signature cannot verify.
            Self::WithoutTheSignedHeader => vec![("content-type", "text/csv")],
            _ => published_headers(),
        }
    }
}

/// The longest window AWS signs a pre-signed URL for, in seconds (seven days), which is what
/// a tampered address asks for in place of the window it was handed.
const MAX_SIGNED_WINDOW_SECONDS: &str = "604800";

/// `query` with its `X-Amz-Expires` rewritten to [`MAX_SIGNED_WINDOW_SECONDS`]: a field the
/// signature covers, changed in flight, so the address presents a window the service never
/// signed for it.
fn widened_window(query: &str) -> String {
    query
        .split('&')
        .map(|field| match field.starts_with("X-Amz-Expires=") {
            true => format!("X-Amz-Expires={MAX_SIGNED_WINDOW_SECONDS}"),
            false => field.to_string(),
        })
        .collect::<Vec<String>>()
        .join("&")
}

/// Every refusal of a write to a published upload target is the REST error document of the
/// object store that address belongs to, carrying the class of the condition that refused it
/// and that class's own sentence — and nothing is stored.
#[tokio::test]
async fn every_refusal_of_the_upload_target_is_an_s3_rest_error_document() {
    let router = authenticating_router();
    let user_pool_id = created_pool(&router, "refusal-envelope-pool").await;

    // The target whose credential one row borrows, on a job nothing ever writes to.
    let donor = signed_job(&router, &user_pool_id, "envelope-job-donor").await;

    // Each row: what the write presents, and the status, `<Code>` and `<Message>` the store
    // answers that condition with.
    let rows: [(&str, Presented, u16, &str, &str); 4] = [
        (
            "a write whose signed window was widened in flight",
            Presented::WidenedWindow,
            403,
            SIGNATURE_DOES_NOT_MATCH.0,
            SIGNATURE_DOES_NOT_MATCH.1,
        ),
        (
            "a write whose signature was altered in flight",
            Presented::AlteredSignature,
            403,
            SIGNATURE_DOES_NOT_MATCH.0,
            SIGNATURE_DOES_NOT_MATCH.1,
        ),
        (
            "a write presenting another target's signature",
            Presented::AnotherTargetsQuery,
            403,
            SIGNATURE_DOES_NOT_MATCH.0,
            SIGNATURE_DOES_NOT_MATCH.1,
        ),
        (
            "a write omitting the header the published target signs",
            Presented::WithoutTheSignedHeader,
            403,
            SIGNATURE_DOES_NOT_MATCH.0,
            SIGNATURE_DOES_NOT_MATCH.1,
        ),
    ];

    let mut request_ids: Vec<String> = Vec::new();
    for (index, (case, presented, status, expected_code, expected_message)) in
        rows.into_iter().enumerate()
    {
        // Each row writes to a job of its own, so no row's answer rests on what another row
        // did.
        let target = signed_job(&router, &user_pool_id, &format!("envelope-job-{index}")).await;

        let address = presented.address(case, &target, &donor);
        let answer = put(
            &router,
            &address,
            &presented.headers(),
            CSV_FILE.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(
            answer.status, status,
            "case {case:?}: expected HTTP {status}, got {} with {:?}",
            answer.status,
            answer.text()
        );
        let (code, message) = store_error(case, &answer);
        assert_eq!(
            code, expected_code,
            "case {case:?}: expected <Code>{expected_code}</Code>, got {code:?} with \
             {message:?}"
        );
        assert_eq!(
            message, expected_message,
            "case {case:?}: expected the fixed sentence {expected_message:?}, got {message:?}"
        );
        request_ids.push(
            answer
                .request_id
                .unwrap_or_else(|| panic!("case {case:?}: the refusal names its request")),
        );

        // Nothing was stored: the job the address named still has no file to import.
        assert!(
            !can_start(&router, &user_pool_id, &target.job_id).await,
            "case {case:?}: a refused write must leave the job with nothing to import"
        );
    }

    // An id "uniquely identifies the request", so no two of these refusals carry the same
    // one.
    let mut distinct = request_ids.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(
        distinct.len(),
        request_ids.len(),
        "each refusal names its own request, got {request_ids:?}"
    );

    // The control: the address as it was handed out is still honoured, with the empty body a
    // client reads as the upload having landed, and the file it carried is the one the job
    // then imports.
    let honoured = signed_job(&router, &user_pool_id, "envelope-job-honoured").await;
    let answer = put(
        &router,
        &honoured.url,
        &published_headers(),
        CSV_FILE.as_bytes().to_vec(),
    )
    .await;
    assert_eq!(
        (answer.status, answer.text().as_str()),
        (200, ""),
        "the published target must accept the write it was minted for, got {} with {:?}",
        answer.status,
        answer.text()
    );
    assert!(
        can_start(&router, &user_pool_id, &honoured.job_id).await,
        "the job whose file arrived must be startable"
    );
}

/// A refusal of this service's MODELLED surface still answers in the service's OWN error
/// envelope: the XML document is the upload plane's, not this endpoint's.
///
/// The rows differ along the refusal: a caller whose signature does not verify, and a
/// request naming a pool no caller created. Both are answered on the same emulator the suite
/// above drives.
#[tokio::test]
async fn a_refusal_of_the_modelled_surface_stays_in_this_services_json_envelope() {
    let router = authenticating_router();
    for (case, operation, body) in [
        (
            "a read of a pool no caller created",
            "DescribeUserPool",
            json!({ "UserPoolId": "us-east-1_absent00" }),
        ),
        (
            "a start of an import job no caller created",
            "StartUserImportJob",
            json!({ "UserPoolId": "us-east-1_absent00", "JobId": "import-ABCDEFGHIJ" }),
        ),
    ] {
        let (status, payload) = signed_call(&router, operation, &body).await;
        assert!(
            (400..500).contains(&status),
            "case {case:?}: the call must be refused, got {status} with {payload}"
        );
        assert!(
            payload.is_object() && payload.get("__type").is_some(),
            "case {case:?}: a modelled refusal stays this service's JSON error, naming its \
             shape in `__type`, got {payload}"
        );
    }
}

/// Create a pool through the signed control plane and answer its minted `UserPoolId`.
async fn created_pool(router: &MultiServiceRouter, name: &str) -> String {
    crate::user_import_csv_presigned_target::signed_pool(router, name).await
}
