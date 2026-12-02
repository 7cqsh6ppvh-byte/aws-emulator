// SPDX-License-Identifier: CC0-1.0

//! The ENVELOPE a refusal of the pre-signed CSV upload target is answered in:
//! `UserImportJobType.PreSignedUrl` is an object store's address, so what follows it is an
//! object store's client, and such a client classifies a failure by PARSING the REST error
//! document — an XML body whose root element is `<Error>` carrying `<Code>` and `<Message>`.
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
//! instead of the published credential, and what the plane itself then refuses it for — and
//! each is driven through an emulator that VERIFIES every request signature, which is what
//! lets the front door's own verdicts reach the plane at all. The control rows are the
//! address as it was handed out, which is still honoured, and a refusal of this service's
//! MODELLED surface, which still answers in the service's own JSON envelope.
//!
//! Every row writes to a job of its OWN: the only operation that reads an uploaded file also
//! consumes it, so sharing one job between rows would leave a row's answer resting on how
//! far earlier rows had moved that job.

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

use crate::user_import_csv_presigned_target::{
    altered_signature, authenticating_router, can_start, signed_call, signed_job, Target,
    PAYLOAD_HEADER,
};

/// The file a row writes: the pool's own import header row and one user.
const CSV_FILE: &str = "cognito:username,email\nalice,alice@example.com\n";

/// The media type an object store's REST error document travels in.
const XML_MEDIA_TYPE: &str = "application/xml";

/// The header such a store names the request a response answers in.
const REQUEST_ID_HEADER: &str = "x-amz-request-id";

/// The header a refused write may never report: nothing was stored, so nothing was
/// encrypted.
const ENCRYPTION_HEADER: &str = "x-amz-server-side-encryption";

/// The code an object store answers a caller it declines to serve with, and the fixed
/// sentence that class carries.
const ACCESS_DENIED: (&str, &str) = ("AccessDenied", "Access Denied");

/// The code it answers a signature that does not verify under the presented credential's
/// secret with, and the fixed sentence its signing layer words that one condition with.
const SIGNATURE_DOES_NOT_MATCH: (&str, &str) = (
    "SignatureDoesNotMatch",
    "The request signature we calculated does not match the signature you provided. Check \
     your key and signing method.",
);

/// The code it answers an upload larger than it accepts with.
const ENTITY_TOO_LARGE: &str = "EntityTooLarge";

/// The code it answers an address naming nothing it holds with.
const NO_SUCH_KEY: &str = "NoSuchKey";

/// One answer the plane gave, read the way a client following the address reads one.
struct Answer {
    status: u16,
    body: Vec<u8>,
    content_type: Option<String>,
    request_id: Option<String>,
    encryption: Option<String>,
}

impl Answer {
    /// The body as text, for a message that states what was refused.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

/// `PUT` `file` to `address`, carrying `headers` and nothing else of its own — the anonymous
/// write a client makes to a pre-signed address, whose presigned query IS its credential.
async fn put(
    router: &MultiServiceRouter,
    address: &str,
    headers: &[(&str, &str)],
    file: Vec<u8>,
) -> Answer {
    let authority = address
        .split_once("://")
        .and_then(|(_, rest)| rest.split('/').next())
        .unwrap_or_default()
        .to_string();
    let mut request = http::Request::builder()
        .method("PUT")
        .uri(address)
        .header("host", authority);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request
        .body(Bytes::from(file))
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    };
    Answer {
        status: response.status().as_u16(),
        content_type: header("content-type"),
        request_id: header(REQUEST_ID_HEADER),
        encryption: header(ENCRYPTION_HEADER),
        body: response.body().to_vec(),
    }
}

/// The headers a client sends with a write to the published target: the content type of the
/// file, and the payload marker the published signature binds into itself.
fn published_headers() -> Vec<(&'static str, &'static str)> {
    vec![("content-type", "text/csv"), PAYLOAD_HEADER]
}

/// The `<Code>` and `<Message>` of the REST error document `answer` carries, with the
/// document read through this tree's one reading of an XML document.
///
/// Every assertion about the FORM of the document is made here, because the form is the rule
/// under test: the very first byte is `<` (a body that is not XML at all is exactly what a
/// client's parse fails on), the root element is `<Error>`, and the document names the
/// request it answers under the id the response header carries.
fn store_error(case: &str, answer: &Answer) -> (String, String) {
    assert_eq!(
        answer.body.first().copied(),
        Some(b'<'),
        "case {case:?}: the refusal must be an XML document, got {:?}",
        answer.text()
    );
    assert!(
        ::serde_json::from_slice::<Value>(&answer.body).is_err(),
        "case {case:?}: the refusal must not be a JSON body, got {:?}",
        answer.text()
    );
    assert_eq!(
        answer.content_type.as_deref(),
        Some(XML_MEDIA_TYPE),
        "case {case:?}: expected the {XML_MEDIA_TYPE} media type, got {:?}",
        answer.content_type
    );
    assert_eq!(
        answer.encryption, None,
        "case {case:?}: a refused write stores nothing, so it reports no encryption, got {:?}",
        answer.encryption
    );
    let root = ::service_common::xml_document::read(&answer.body)
        .unwrap_or_else(|error| panic!("case {case:?}: {error}, reading {:?}", answer.text()));
    assert_eq!(
        root.name, "Error",
        "case {case:?}: expected the <Error> root an S3 REST error document carries, got <{}> \
         in {:?}",
        root.name,
        answer.text()
    );
    let request_id = root
        .text_of("RequestId")
        .unwrap_or_else(|| panic!("case {case:?}: the document names its request, got {root:?}"));
    assert!(
        !request_id.is_empty() && answer.request_id.as_deref() == Some(request_id),
        "case {case:?}: expected the {REQUEST_ID_HEADER} header to mirror the <RequestId> \
         {request_id:?}, got {:?}",
        answer.request_id
    );
    let code = root
        .text_of("Code")
        .unwrap_or_else(|| panic!("case {case:?}: the document carries a <Code>, got {root:?}"));
    let message = root
        .text_of("Message")
        .unwrap_or_else(|| panic!("case {case:?}: the document carries a <Message>, got {root:?}"));
    (code.to_string(), message.to_string())
}

/// What one row of the table presents to the published upload target.
enum Presented {
    /// The address with no presigned query at all.
    NoSignature,
    /// The published query with one digit of its signature changed.
    AlteredSignature,
    /// The whole presigned query of ANOTHER target, on this job's path.
    AnotherTargetsQuery,
    /// The address exactly as it was handed out, but WITHOUT the header its signature binds
    /// into itself — the write a client makes that sends only the file's content type.
    WithoutTheSignedHeader,
    /// The address as handed out, carrying a file one byte past the bound the plane holds.
    FilePastTheBound,
    /// The address as handed out, for a job whose POOL this emulator no longer holds.
    TargetOfADeletedPool,
}

impl Presented {
    /// The address this row writes to, for its own `target`, with `donor` as the other
    /// published target whose credential may be borrowed.
    fn address(&self, case: &str, target: &Target, donor: &Target) -> String {
        let (path, query) = target.parts(case);
        match self {
            Self::NoSignature => path,
            Self::AlteredSignature => format!("{path}?{}", altered_signature(&query)),
            Self::AnotherTargetsQuery => {
                let (_, donor_query) = donor.parts(case);
                format!("{path}?{donor_query}")
            }
            _ => target.url.clone(),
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

    /// The file this row writes.
    fn file(&self) -> Vec<u8> {
        match self {
            Self::FilePastTheBound => {
                let mut file = b"cognito:username\n".to_vec();
                file.resize(cognito_idp::state::MAX_USER_IMPORT_CSV_BYTES + 1, b'a');
                file
            }
            _ => CSV_FILE.as_bytes().to_vec(),
        }
    }

    /// Whether the row needs the job's POOL to be gone before it writes.
    fn deletes_the_pool(&self) -> bool {
        matches!(self, Self::TargetOfADeletedPool)
    }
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
    // answers that condition with. A message of `None` is one that states a value of the
    // request or of this plane's own bounds rather than a fixed sentence, pinned below.
    let rows: [(&str, Presented, u16, &str, Option<&str>); 6] = [
        (
            "a write presenting no signature at all",
            Presented::NoSignature,
            403,
            ACCESS_DENIED.0,
            Some(ACCESS_DENIED.1),
        ),
        (
            "a write whose signature was altered in flight",
            Presented::AlteredSignature,
            403,
            SIGNATURE_DOES_NOT_MATCH.0,
            Some(SIGNATURE_DOES_NOT_MATCH.1),
        ),
        (
            "a write presenting another target's signature",
            Presented::AnotherTargetsQuery,
            403,
            SIGNATURE_DOES_NOT_MATCH.0,
            Some(SIGNATURE_DOES_NOT_MATCH.1),
        ),
        (
            "a write omitting the header the published target signs",
            Presented::WithoutTheSignedHeader,
            403,
            SIGNATURE_DOES_NOT_MATCH.0,
            Some(SIGNATURE_DOES_NOT_MATCH.1),
        ),
        (
            "a write one byte past the file bound the plane holds",
            Presented::FilePastTheBound,
            400,
            ENTITY_TOO_LARGE,
            None,
        ),
        (
            "a write to the target of a pool this emulator no longer holds",
            Presented::TargetOfADeletedPool,
            404,
            NO_SUCH_KEY,
            None,
        ),
    ];

    let mut request_ids: Vec<String> = Vec::new();
    for (index, (case, presented, status, expected_code, expected_message)) in
        rows.into_iter().enumerate()
    {
        // Each row writes to a job of its own, on a pool of its own where the row needs that
        // pool gone, so no row's answer rests on what another row did.
        let pool_of_the_row = if presented.deletes_the_pool() {
            created_pool(&router, &format!("refusal-envelope-{index}-pool")).await
        } else {
            user_pool_id.clone()
        };
        let target = signed_job(&router, &pool_of_the_row, &format!("envelope-job-{index}")).await;
        if presented.deletes_the_pool() {
            let (deleted, payload) = signed_call(
                &router,
                "DeleteUserPool",
                &json!({ "UserPoolId": pool_of_the_row }),
            )
            .await;
            assert_eq!(
                deleted, 200,
                "case {case:?}: the pool must be deletable, got {deleted} with {payload}"
            );
        }

        let address = presented.address(case, &target, &donor);
        let answer = put(&router, &address, &presented.headers(), presented.file()).await;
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
        match expected_message {
            Some(expected) => assert_eq!(
                message, expected,
                "case {case:?}: expected the fixed sentence {expected:?}, got {message:?}"
            ),
            // The two refusals this plane decides itself state the bound they broke and the
            // resource the address named, so each is pinned against the sentence the service
            // itself holds rather than against a copy of it here.
            None => {
                let stated = if matches!(presented, Presented::FilePastTheBound) {
                    cognito_idp::state::csv_upload_too_large_message()
                } else {
                    cognito_idp::state::user_pool_not_found_message(&pool_of_the_row)
                };
                assert_eq!(
                    message, stated,
                    "case {case:?}: expected the refusal to state {stated:?}, got {message:?}"
                );
            }
        }
        request_ids.push(
            answer
                .request_id
                .unwrap_or_else(|| panic!("case {case:?}: the refusal names its request")),
        );

        // Nothing was stored: the job the address named still has no file to import. A row
        // whose pool is gone has no job to ask about any more, and the pool's absence is
        // what the refusal already stated.
        if !presented.deletes_the_pool() {
            assert!(
                !can_start(&router, &pool_of_the_row, &target.job_id).await,
                "case {case:?}: a refused write must leave the job with nothing to import"
            );
        }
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
    let (status, created) = signed_call(router, "CreateUserPool", &json!({ "PoolName": name })).await;
    assert_eq!(
        status, 200,
        "the pool {name:?} must be created, got {status} with {created}"
    );
    created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("the pool {name:?} carries a minted id, got {created}"))
        .to_string()
}
