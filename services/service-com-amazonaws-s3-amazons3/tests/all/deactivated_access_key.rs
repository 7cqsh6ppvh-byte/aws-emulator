// SPDX-License-Identifier: CC0-1.0

//! A request signed with an access key the account has DEACTIVATED is refused for the
//! credential, before any policy is read.
//!
//! The rule under test: `UpdateAccessKey$Status` documents what the stored value means —
//! "Active means that the key can be used for programmatic calls to Amazon Web Services,
//! while Inactive means that the key cannot be used" — so moving a key off `Active` cuts the
//! credential off while leaving the key listed, which is the reversible way to withdraw a
//! leaked one. A request presenting such a key resolves to no principal at all, so S3 answers
//! the refusal it answers an access key id that resolves to nothing with: HTTP 403
//! `InvalidAccessKeyId` with that code's fixed sentence, and the key id is not echoed back.
//!
//! The two codes mean opposite things to a client: `InvalidAccessKeyId` is terminal and tells
//! a credential provider to stop using the credential, while `AccessDenied` says the
//! credential is still believed valid and only the grant is missing — so a deactivated key
//! answered `AccessDenied`, or served, would leave a withdrawn credential in rotation.
//!
//! The rows differ along what the rule generalises over: WHICH operation the request names
//! (a read of an object, a listing of the bucket, a read of a bucket subresource, and a write
//! the key was never granted at all), so the refusal is about the credential and not about
//! any one route or about what the key may do. Two controls pin it to the status and nothing
//! else: a key the account holds no record of is served throughout, and a status moved back
//! to `Active` is served again on the very next request, because nothing was torn down to
//! refuse it.
//!
//! Every assertion drives a real HTTP request through a router holding S3 beside IAM over one
//! shared engine, so the key, its status and its policy are the ones IAM's own API wrote.

use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{create_bucket, Answer};
use super::identity_authorization::{iam, router, s3, user_with_grant};
use super::object_and_tagging_roundtrip::{put_object, text};

/// The code S3 answers an access key id that resolves to nothing with, and the sentence its
/// published error list carries for it — fixed text in full, with no key id in it.
const INVALID_ACCESS_KEY_ID: &str = "InvalidAccessKeyId";
/// See [`INVALID_ACCESS_KEY_ID`].
const INVALID_ACCESS_KEY_ID_MESSAGE: &str =
    "The AWS Access Key Id you provided does not exist in our records.";

/// The bucket and key every row addresses.
const BUCKET: &str = "deactivated-key-subject";
/// See [`BUCKET`].
const KEY: &str = "reports/held.csv";

/// The bytes the object holds.
const BODY: &[u8] = b"the subject of a withdrawn credential";

/// Move the access key `akid` of `user` to `status`, as `iam:UpdateAccessKey` does.
async fn set_status(router: &MultiServiceRouter, user: &str, akid: &str, status: &str) {
    let (code, body) = iam(
        router,
        "UpdateAccessKey",
        &[
            ("UserName", user),
            ("AccessKeyId", akid),
            ("Status", status),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "the key of {user:?} must be moved to {status:?}, got {body}"
    );
}

/// The requests a row sends: the case, the method, the address and the body.
type Call = (&'static str, &'static str, String, &'static [u8]);

/// The calls every row sends with the key under test — one per shape of S3 request, so what
/// the refusal is about is the credential rather than a route.
fn calls() -> Vec<Call> {
    vec![
        (
            "a read of an object",
            "GET",
            format!("/{BUCKET}/{KEY}"),
            b"".as_slice(),
        ),
        (
            "a listing of the bucket",
            "GET",
            format!("/{BUCKET}?list-type=2"),
            b"".as_slice(),
        ),
        (
            "a read of a bucket subresource",
            "GET",
            format!("/{BUCKET}?location"),
            b"".as_slice(),
        ),
        (
            // The key holds no grant for this one, so while it is Active the write is refused
            // for the POLICY — which is exactly what makes it worth sending: once the key is
            // Inactive the answer has to be the CREDENTIAL refusal instead.
            "a write the key was never granted",
            "PUT",
            format!("/{BUCKET}/written-by-the-key.csv"),
            BODY,
        ),
    ]
}

/// `answer` is the credential refusal the rule states, and it echoes no credential.
fn assert_refused_for_the_credential(answer: &Answer, case: &str, akid: &str) {
    assert_eq!(
        answer.status, 403,
        "case {case:?}: expected HTTP 403, got {} with body {:?}",
        answer.status,
        text(answer)
    );
    assert_eq!(
        answer.error_code(),
        INVALID_ACCESS_KEY_ID,
        "case {case:?}: expected the error code {INVALID_ACCESS_KEY_ID:?}, got {:?}",
        answer.error_code()
    );
    assert_eq!(
        answer.error_message(),
        INVALID_ACCESS_KEY_ID_MESSAGE,
        "case {case:?}: expected the message {INVALID_ACCESS_KEY_ID_MESSAGE:?}, got {:?}",
        answer.error_message()
    );
    assert!(
        !text(answer).contains(akid),
        "case {case:?}: the refusal must not echo the key id back, got {:?}",
        text(answer)
    );
}

/// RULE: every request signed with an access key whose `Status` is not `Active` is refused
/// 403 `InvalidAccessKeyId`, whatever it asks for, and is served again once the status is
/// moved back.
#[tokio::test]
async fn a_deactivated_access_key_is_refused_for_the_credential() {
    let router = router();
    let created = create_bucket(&router, BUCKET, None, None).await;
    assert_eq!(
        created.status, 200,
        "the bucket must be created first, got {} with body {:?}",
        created.status,
        text(&created)
    );
    let stored = put_object(&router, BUCKET, KEY, BODY, &[]).await;
    assert_eq!(
        stored.status, 200,
        "the object must be stored first, got {} with body {:?}",
        stored.status,
        text(&stored)
    );

    // A user holding the reads the rows below ask for, and the key a request speaks for it
    // with.
    let user = "withdrawable";
    let akid = user_with_grant(
        &router,
        user,
        &["s3:GetObject", "s3:ListBucket", "s3:GetBucketLocation"],
        &[
            format!("arn:aws:s3:::{BUCKET}"),
            format!("arn:aws:s3:::{BUCKET}/*"),
        ],
    )
    .await;

    // While the key is Active each granted call is served, so what the rows below change is
    // the key's status and nothing else.
    for (case, method, uri, body) in calls() {
        let answer = s3(&router, Some(&akid), method, &uri, body).await;
        assert_ne!(
            answer.error_code(),
            INVALID_ACCESS_KEY_ID,
            "case {case:?}: an Active key must not be refused for the credential, got {} with \
             body {:?}",
            answer.status,
            text(&answer)
        );
    }

    set_status(&router, user, &akid, "Inactive").await;

    for (case, method, uri, body) in calls() {
        let answer = s3(&router, Some(&akid), method, &uri, body).await;
        assert_refused_for_the_credential(&answer, case, &akid);
    }

    // The refused write stored nothing: the key the row named holds no object, read back with
    // a credential the account does accept.
    let read = super::object_and_tagging_roundtrip::get_object(
        &router,
        BUCKET,
        "written-by-the-key.csv",
        "",
        &[],
    )
    .await;
    assert_eq!(
        read.status, 404,
        "case \"a write the key was never granted\": a refused write must store nothing, got \
         HTTP {} with body {:?}",
        read.status,
        text(&read)
    );

    // The object itself is still served to a credential the account accepts, so what was
    // refused is the key and not the resource.
    let served = super::object_and_tagging_roundtrip::get_object(&router, BUCKET, KEY, "", &[])
        .await;
    assert_eq!(
        served.status, 200,
        "case \"a key the account holds no record of\": expected HTTP 200, got {} with body \
         {:?}",
        served.status,
        text(&served)
    );

    // And the refusal is reversible: nothing was torn down, so the very next request under an
    // Active status is served again.
    set_status(&router, user, &akid, "Active").await;
    let reinstated = s3(&router, Some(&akid), "GET", &format!("/{BUCKET}/{KEY}"), b"").await;
    assert_eq!(
        (reinstated.status, reinstated.body.as_ref()),
        (200, BODY),
        "case \"a key moved back to Active\": expected the object, got {} with body {:?}",
        reinstated.status,
        text(&reinstated)
    );
}
