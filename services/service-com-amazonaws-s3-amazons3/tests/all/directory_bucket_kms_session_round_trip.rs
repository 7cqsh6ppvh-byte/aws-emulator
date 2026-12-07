// SPDX-License-Identifier: CC0-1.0

//! S3 Express One Zone under a CUSTOMER MANAGED KMS key, end to end: a directory bucket is
//! created in a zone, sessioned straight away, and every Zonal endpoint answer about the
//! objects written under that session reports the key those objects are protected by.
//!
//! Every assertion drives a real HTTP request through the router (the harness, the
//! directory-bucket create and the KMS-backed engine are the ones [`super::bucket_lifecycle`],
//! [`super::directory_bucket_sessions_and_appends`] and [`super::kms_key_references`] already
//! own), so what is pinned is the wire behaviour — status, bound headers and the bytes a later
//! read serves. The key each row names is made with KMS's OWN `CreateKey` over the same
//! engine: nothing here plants a key in a store.
//!
//! The rules under test, with their sources:
//!
//! * a bucket the directory-bucket create accepted can be SESSIONED as soon as it exists:
//!   `CreateSession` "creates a session that establishes temporary security credentials to
//!   support fast authentication and authorization for the Zonal endpoint API operations on
//!   directory buckets" and models one error, `NoSuchBucket` (404), for a bucket that is not
//!   there (`smithy_query(query="operation",operation="CreateSession")`) — so a name this
//!   account holds a bucket under is sessioned rather than refused, in whichever zone of the
//!   Region the bucket was placed;
//! * the encryption that session was established under is what protects the objects written
//!   under it: "Amazon S3 will use the encryption settings values from the `CreateSession`
//!   request to protect new objects in the directory bucket"
//!   (`smithy_query(query="doc",shape="PutObjectRequest",member="ServerSideEncryption")`), so
//!   the write, the read and the head of such an object all report `aws:kms` and the key — on
//!   `x-amz-server-side-encryption` and `x-amz-server-side-encryption-aws-kms-key-id`, the
//!   headers those members bind;
//! * and WHICH key they report is the key the reference RESOLVED to, named by its own ARN
//!   rather than by the spelling the request used: a directory bucket's SSE-KMS configuration
//!   is addressed "using key ID or ARN, not alias"
//!   (`smithy_query(query="doc",shape="PutObjectRequest",member="SSEKMSKeyId")`), and either
//!   spelling names one key.
//!
//! What the sibling suites state: [`super::directory_bucket_sessions_and_appends`] pins the
//! sessionability of a fresh directory bucket over the zones, the kinds of zone and both
//! published control-plane addresses; [`super::sse_kms_key_identity`] pins the key a VEND
//! reports over every form a reference takes and the refusal a reference KMS resolves to
//! nothing earns; [`super::directory_bucket_session_write_semantics`] pins what a write naming
//! other settings than its session committed earns. What this suite adds is the ROUND TRIP the
//! three of them meet in: the objects a KMS-backed session protects, read back through the
//! Zonal endpoint's own reader in each zone, which is what a client doing SSE-KMS on S3
//! Express actually performs.

use service_com_amazonaws_s3_amazons3::service::express_session::SESSION_TOKEN_HEADER;
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{send_bytes, Answer};
use super::directory_bucket_sessions_and_appends::directory_bucket;
use super::kms_key_references::{created_key, router_with_kms};
use super::object_and_tagging_roundtrip::text;
use super::sse_kms_key_identity::create_session;

/// `CreateSessionRequest$ServerSideEncryption`, `PutObjectRequest$ServerSideEncryption` and
/// the output members of the reads all bind `x-amz-server-side-encryption`
/// (`smithy_query(query="operation",operation="CreateSession,PutObject,GetObject,HeadObject")`).
const SSE_HEADER: &str = "x-amz-server-side-encryption";

/// The same four operations bind their `SSEKMSKeyId` member to
/// `x-amz-server-side-encryption-aws-kms-key-id` (same query).
const KEY_ID_HEADER: &str = "x-amz-server-side-encryption-aws-kms-key-id";

/// The `ServerSideEncryption` value that asks for server-side encryption with a KMS key —
/// "server-side encryption with KMS keys (SSE-KMS) (`aws:kms`)", one of the two options a
/// directory bucket supports (`CreateSessionRequest$ServerSideEncryption`).
const KMS: &str = "aws:kms";

/// The bytes every object in this suite is written with.
const BODY: &[u8] = b"express-one-zone payload under a customer managed key";

/// One row: the case, the zone the directory bucket is placed in, and the spelling the session
/// addresses the key by — which is a function of the key this suite creates, so each row
/// carries a selector for it rather than the reference itself.
struct Row {
    case: &'static str,
    zone_id: &'static str,
    /// Whether the session names the key by its ARN (`true`) or by its bare key id.
    by_arn: bool,
}

/// A Zonal endpoint request on `bucket_name` under the session `token`.
async fn under_session(
    router: &MultiServiceRouter,
    method: &str,
    bucket_name: &str,
    key: &str,
    token: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Answer {
    let mut all: Vec<(&str, &str)> = vec![(SESSION_TOKEN_HEADER, token)];
    all.extend_from_slice(headers);
    send_bytes(router, method, &format!("/{bucket_name}/{key}"), &all, body).await
}

/// Assert `answer` was served and reports `aws:kms` and `key_arn` as what protects the object.
fn assert_protected_by(case: &str, operation: &str, answer: &Answer, key_arn: &str) {
    // The modelled success status of all four operations
    // (`smithy_query(query="operation",operation="CreateSession,PutObject,GetObject,HeadObject")`
    // reports 200 for each), asserted exactly rather than as a class.
    assert_eq!(
        answer.status, 200,
        "case {case:?}: {operation} must be served, got {} with body {:?}",
        answer.status,
        text(answer)
    );
    assert_eq!(
        answer.header(SSE_HEADER).as_deref(),
        Some(KMS),
        "case {case:?}: {operation} must report {KMS:?} as the encryption, got {:?}",
        answer.header(SSE_HEADER)
    );
    assert_eq!(
        answer.header(KEY_ID_HEADER).as_deref(),
        Some(key_arn),
        "case {case:?}: {operation} must report {key_arn:?} as the key, got {:?}",
        answer.header(KEY_ID_HEADER)
    );
}

/// RULE: a directory bucket is sessionable the moment the create accepted its name, and the
/// SSE-KMS settings its session was established under protect every object written under that
/// session — so the vend, the write and both reads report `aws:kms` and the ARN of the key the
/// session's reference resolved to, and the read serves the bytes the write stored.
///
/// The rows differ along what the rule generalises over and nothing it is keyed to: WHICH zone
/// of the Region the bucket was placed in, and WHICH spelling the session addressed the one key
/// by. Inside each row the write is made both ways a Zonal endpoint client makes it — naming the
/// session's own settings, and naming none at all — because "you don't need to explicitly
/// specify these encryption settings values in Zonal endpoint API calls".
#[tokio::test]
async fn a_kms_session_on_a_directory_bucket_protects_the_objects_it_round_trips() {
    let router = router_with_kms();
    let (key_id, key_arn) =
        created_key(&router, "the customer managed key these sessions name").await;

    // Three Availability Zones of the Region these requests are signed for, each one S3
    // Express One Zone is offered in: a directory bucket's name carries the Zone ID of the
    // zone it is placed in (`<base>--<zone-id>--x-s3`, Amazon S3 User Guide, *Directory bucket
    // naming rules*), so varying the zone varies the bucket's own name too.
    let rows: [Row; 3] = [
        Row {
            case: "one Availability Zone, the session naming the key ARN",
            zone_id: "use1-az4",
            by_arn: true,
        },
        Row {
            case: "another Availability Zone, the session naming the bare key id",
            zone_id: "use1-az6",
            by_arn: false,
        },
        Row {
            case: "a third Availability Zone, the session naming the key ARN again",
            zone_id: "use1-az5",
            by_arn: true,
        },
    ];

    for row in rows {
        let case = row.case;
        let reference = match row.by_arn {
            true => key_arn.as_str(),
            false => key_id.as_str(),
        };
        let bucket_name = format!("kmsroundtrip--{}--x-s3", row.zone_id);
        directory_bucket(&router, &bucket_name, row.zone_id).await;

        // The session, established under the customer managed key: served for the bucket the
        // create just accepted (never the `NoSuchBucket` reserved for a name nothing holds),
        // carrying the credentials it vends and reporting the key its reference resolved to.
        let vended = create_session(
            &router,
            &bucket_name,
            &[(SSE_HEADER, KMS), (KEY_ID_HEADER, reference)],
        )
        .await;
        assert_protected_by(case, "CreateSession", &vended, &key_arn);
        for member in [
            "AccessKeyId",
            "SecretAccessKey",
            "SessionToken",
            "Expiration",
        ] {
            let value = vended.element(member).unwrap_or_default();
            assert!(
                !value.is_empty(),
                "case {case:?}: the vended session must carry a {member}, got {:?}",
                text(&vended)
            );
        }
        let token = vended.element("SessionToken").unwrap_or_default();

        // The writes under it, and the reads of what they stored. Both forms of the write are
        // the same write as far as the stored object is concerned, so both must round-trip
        // under the session's own settings.
        let writes: [(&str, Vec<(&str, &str)>); 2] = [
            (
                "naming the session's own settings",
                vec![(SSE_HEADER, KMS), (KEY_ID_HEADER, reference)],
            ),
            ("naming no encryption member at all", Vec::new()),
        ];
        for (write_case, headers) in writes {
            let case = format!("{case}, the write {write_case}");
            let case = case.as_str();
            let key = format!("round-trip/{}.bin", write_case.replace(' ', "-"));

            let written =
                under_session(&router, "PUT", &bucket_name, &key, &token, &headers, BODY).await;
            assert_protected_by(case, "PutObject", &written, &key_arn);

            let read = under_session(&router, "GET", &bucket_name, &key, &token, &[], b"").await;
            assert_protected_by(case, "GetObject", &read, &key_arn);
            assert_eq!(
                read.body.as_ref(),
                BODY,
                "case {case:?}: the read must serve the bytes the write stored, got {:?}",
                String::from_utf8_lossy(&read.body)
            );

            let headed =
                under_session(&router, "HEAD", &bucket_name, &key, &token, &[], b"").await;
            assert_protected_by(case, "HeadObject", &headed, &key_arn);
        }
    }
}
