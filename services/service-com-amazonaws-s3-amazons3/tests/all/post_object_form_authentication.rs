// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what AUTHORIZES S3's browser-based upload, and for the refusals the
//! submitted document itself earns: "the POST operation adds an object to a specified bucket
//! by using HTML forms" (Amazon S3 API Reference, *POST Object*), and the form is where its
//! credential, its policy and its file travel.
//!
//! Every assertion drives a real HTTP request through the router, so what is pinned is the
//! wire behaviour a browser or a `curl -F` sees — the status, the `<Code>` and the
//! `<Message>` — and every refusal is followed by a read of the key the form named, so a
//! refusal that stored the object anyway cannot pass.
//!
//! The rules under test:
//!
//! * the bucket's `POST` endpoint serves the form submission and nothing else, so a `POST`
//!   whose payload announces any other media type is refused the METHOD (405
//!   `MethodNotAllowed`) rather than answered as an operation nobody wrote;
//! * a form presenting neither a policy nor a signature is the anonymous caller's, served
//!   only what the bucket's own policy gives to every principal and otherwise refused
//!   `AccessDenied`;
//! * a form presenting either of them is held to the WHOLE presentation — the `policy` and
//!   the four fields that sign it — and a field it does not carry is refused
//!   `InvalidArgument` naming that field;
//! * the credential is RESOLVED before the policy is read: an access key id this emulator
//!   holds nothing for is `InvalidAccessKeyId`, and a signature the named credential did not
//!   produce is `SignatureDoesNotMatch`;
//! * a form must attach exactly one file part, and a file outside the policy's
//!   `content-length-range` is refused by the size with S3's own fixed sentence for it;
//! * what a form carries before the file it uploads — its fields and that file part's head —
//!   is bounded at 20 KB, and a document carrying more is not a form this endpoint reads, so
//!   only that much of one is read at all.
//!
//! The rows differ along what each rule generalises over: the media type announced, what the
//! bucket's policy grants, which field of the presentation is missing, which credential
//! signed, how many file parts arrived, where the file's size falls against each published
//! bound, and how many bytes of fields precede the file.

use std::time::SystemTime;

use serde_json::json;

use super::object_event_dual_destinations::{policy_signature, signing_dates};
use super::object_event_notifications::{Answer, Emulator, REGION};
use super::post_object_form_upload::{
    authentication_fields, encoded_policy, form_document_with_files, form_media_type,
    permissive_policy, pre_file_bytes, UNEXPIRED,
};

/// One refusal a row expects: the HTTP status, the `<Code>` and the `<Message>`.
type Refusal<'a> = (u16, &'a str, &'a str);

/// One file part a form attaches: the name the browser states for it, its bytes, and the
/// media type the part announces.
type FilePart<'a> = (&'a str, &'a [u8], Option<&'a str>);

/// The bytes the attached file carries unless a row names its own.
const FILE_BYTES: &[u8] = b"browser,form,upload\n1,2,3\n";

/// The name the browser states for the attached file.
const FILE_NAME: &str = "quarterly.csv";

/// The XML namespace botocore puts on an S3 request payload.
const XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The key pair this process publishes, which is what a client of this emulator signs with.
///
/// Minted here rather than assumed, so the credential every row names is the real one and the
/// rows about a key id the emulator holds nothing for are decided against a process that does
/// resolve credentials.
fn published() -> &'static ::emulator_server::request_authentication::SigV4Authenticator {
    ::emulator_server::request_authentication::SigV4Authenticator::for_this_process()
}

/// The text of the first `<name>` element of a document, with the XML escaping the
/// serializer applies undone.
fn element(body: &str, name: &str) -> Option<String> {
    body.split_once(&format!("<{name}>"))
        .and_then(|(_, rest)| rest.split_once(&format!("</{name}>")))
        .map(|(text, _)| {
            text.replace("&quot;", "\"")
                .replace("&apos;", "'")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&amp;", "&")
        })
}

/// `GET /<bucket>/<key>` — what the upload really stored, which is what makes a refusal more
/// than a status.
async fn get_object(emulator: &Emulator, bucket: &str, key: &str) -> Answer {
    emulator
        .send("s3", "GET", &format!("/{bucket}/{key}"), &[], Vec::new())
        .await
}

/// `POST /<bucket>/` carrying `body` under `media_type` — the request a browser's form makes,
/// with the payload the row states.
async fn post_payload(
    emulator: &Emulator,
    bucket: &str,
    media_type: Option<&str>,
    body: Vec<u8>,
) -> Answer {
    let headers: Vec<(&str, &str)> = media_type
        .map(|media_type| vec![("content-type", media_type)])
        .unwrap_or_default();
    emulator
        .send("s3", "POST", &format!("/{bucket}/"), &headers, body)
        .await
}

/// `POST /<bucket>/` submitting `fields` and `files` as a form document.
async fn post_form(
    emulator: &Emulator,
    bucket: &str,
    fields: &[(&str, &str)],
    files: &[FilePart<'_>],
) -> Answer {
    let media_type = form_media_type();
    post_payload(
        emulator,
        bucket,
        Some(media_type.as_str()),
        form_document_with_files(fields, files),
    )
    .await
}

/// The presentation that authenticates one form: the `policy`, the algorithm, the credential
/// naming `access_key_id`, the instant it was signed at, and the signature `secret` produces
/// over that policy.
///
/// Built here rather than taken from the served suite's own helper because the rows below
/// vary exactly the two things it fixes: which key id the credential names, and which secret
/// signed the policy.
fn presentation(
    encoded_policy: &str,
    access_key_id: &str,
    secret: &str,
) -> Vec<(String, String)> {
    let signed_at = SystemTime::now();
    let (day, instant) = signing_dates(signed_at);
    vec![
        ("policy".to_string(), encoded_policy.to_string()),
        (
            "x-amz-algorithm".to_string(),
            "AWS4-HMAC-SHA256".to_string(),
        ),
        (
            "x-amz-credential".to_string(),
            format!("{access_key_id}/{day}/{REGION}/s3/aws4_request"),
        ),
        ("x-amz-date".to_string(), instant),
        (
            "x-amz-signature".to_string(),
            policy_signature(secret, signed_at, encoded_policy),
        ),
    ]
}

/// The LEGACY presentation of the same policy: "`AWSAccessKeyId`", "`policy`" and
/// "`signature`" (*POST Object*'s own field list), whose signature is that scheme's own —
/// "the HMAC-SHA1 of the UTF-8 encoding of the StringToSign, base64-encoded" (Amazon S3 API
/// Reference, *REST Authentication*) over the base64 policy, under the secret of the key pair
/// this process published.
///
/// `signed_with` is the secret the signature is computed under, so a row can present one the
/// credential it names did not sign with.
fn legacy_presentation(
    encoded_policy: &str,
    access_key_id: &str,
    signed_with: &str,
) -> Vec<(String, String)> {
    use ::base64::Engine as _;
    use ::hmac::Mac as _;

    let mut mac = <::hmac::Hmac<::sha1::Sha1> as ::hmac::Mac>::new_from_slice(
        signed_with.as_bytes(),
    )
    .expect("the derivation takes this key");
    mac.update(encoded_policy.as_bytes());
    let signature = ::base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
    vec![
        ("policy".to_string(), encoded_policy.to_string()),
        ("AWSAccessKeyId".to_string(), access_key_id.to_string()),
        ("signature".to_string(), signature),
    ]
}

/// `fields` as the borrowed pairs a form document is built from.
fn borrowed(fields: &[(String, String)]) -> Vec<(&str, &str)> {
    fields
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect()
}

/// Assert that `answer` is the refusal `(status, code, message)`, and that the upload stored
/// nothing at `key`.
async fn refused(
    emulator: &Emulator,
    case: &str,
    bucket: &str,
    key: &str,
    answer: &Answer,
    expected: Refusal<'_>,
) {
    let (status, code, message) = expected;
    let body = answer.text();
    assert_eq!(
        answer.status, status,
        "case {case:?}: expected HTTP {status}, got {} with {body:?}",
        answer.status
    );
    assert_eq!(
        element(&body, "Code").as_deref(),
        Some(code),
        "case {case:?}: expected the code {code:?}, got {body:?}"
    );
    assert_eq!(
        element(&body, "Message").as_deref(),
        Some(message),
        "case {case:?}: expected the published sentence, got {body:?}"
    );
    let stored = get_object(emulator, bucket, key).await;
    assert_eq!(
        stored.status, 404,
        "case {case:?}: a refused upload must store nothing, got HTTP {} reading {key:?} back",
        stored.status
    );
}

/// RULE: the bucket's `POST` endpoint serves the browser-form submission and nothing else, so
/// a `POST` to a bucket whose payload announces any other media type is refused the method —
/// `MethodNotAllowed`, HTTP 405 — and stores nothing.
///
/// The rows differ along the media type announced: the one a browser's `<form>` with no
/// `enctype` sends, two document types an SDK sends, a type with no payload structure at all,
/// and no `Content-Type` header at all. The form submission itself is the control row.
#[tokio::test]
async fn a_post_that_is_not_a_form_submission_is_refused_the_method() {
    let emulator = Emulator::new();
    let bucket = "non-form-posts";
    emulator.create_bucket(bucket).await;

    // (case, the media type the POST announces, the body it carries)
    let rows: &[(&str, Option<&str>, &[u8])] = &[
        (
            "the url-encoded form a browser sends with no enctype",
            Some("application/x-www-form-urlencoded"),
            b"key=url-encoded.csv&file=browser%2Cform",
        ),
        (
            "a url-encoded payload announced with a charset",
            Some("application/x-www-form-urlencoded; charset=UTF-8"),
            b"key=url-encoded.csv&file=browser%2Cform",
        ),
        ("a JSON document", Some("application/json"), b"{}"),
        (
            "an XML document",
            Some("application/xml"),
            b"<Delete></Delete>",
        ),
        ("plain text", Some("text/plain"), b"browser,form"),
        ("no Content-Type header at all", None, b"browser,form"),
    ];

    for (case, media_type, body) in rows {
        let answer = post_payload(&emulator, bucket, *media_type, body.to_vec()).await;
        refused(
            &emulator,
            case,
            bucket,
            "url-encoded.csv",
            &answer,
            (
                405,
                "MethodNotAllowed",
                "The specified method is not allowed against this resource.",
            ),
        )
        .await;
        // The sentence names no method, so the document's own `<Method>` is where the
        // refusal says which one was refused.
        assert_eq!(
            element(&answer.text(), "Method").as_deref(),
            Some("POST"),
            "case {case:?}: expected the refusal to name the method it refused, got {:?}",
            answer.text()
        );
    }

    // The one payload this endpoint does serve, so the refusals above are about the media
    // type and not about the endpoint.
    let authentication = authentication_fields(&permissive_policy());
    let mut fields = vec![("key", "served.csv")];
    fields.extend(borrowed(&authentication));
    let served = post_form(
        &emulator,
        bucket,
        &fields,
        &[(FILE_NAME, FILE_BYTES, Some("text/csv"))],
    )
    .await;
    assert_eq!(
        served.status,
        204,
        "case \"the form submission itself\": expected HTTP 204, got {} with {:?}",
        served.status,
        served.text()
    );
    let stored = get_object(&emulator, bucket, "served.csv").await;
    assert_eq!(
        stored.status,
        200,
        "case \"the form submission itself\": the uploaded object must be readable, got HTTP {}",
        stored.status
    );
}

/// RULE: a document that is not a well-formed form submission is refused as the document it
/// is — `MalformedPOSTRequest`, HTTP 400 — and stores nothing, whatever shape its
/// malformation takes.
///
/// The rows differ along how the document is broken: empty, not multipart at all, truncated
/// mid-head, a part whose head never ends, and one whose delimiter is not the announced
/// boundary. What they pin together is that nothing in this path reads past what it was given.
#[tokio::test]
async fn a_document_that_is_not_a_form_is_refused_rather_than_read() {
    let emulator = Emulator::new();
    let bucket = "malformed-documents";
    emulator.create_bucket(bucket).await;

    let media_type = form_media_type();
    let boundary = media_type
        .split_once("boundary=")
        .map(|(_, boundary)| boundary.to_string())
        .unwrap_or_default();
    let truncated = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"q.csv\""
    );
    let endless_head = format!("--{boundary}\r\n{}", "h".repeat(64 * 1024));
    let other_boundary = "--not-the-announced-boundary\r\n\
                          Content-Disposition: form-data; name=\"key\"\r\n\r\nk\r\n"
        .to_string();

    // (case, the body the POST carries)
    let rows: &[(&str, String)] = &[
        ("an empty body", String::new()),
        ("a body that is not multipart at all", "browser,form".to_string()),
        ("a document truncated inside a part's head", truncated),
        ("a part whose head never ends", endless_head),
        ("a document delimited by another boundary", other_boundary),
    ];

    for (case, body) in rows {
        let answer = post_payload(
            &emulator,
            bucket,
            Some(media_type.as_str()),
            body.as_bytes().to_vec(),
        )
        .await;
        refused(
            &emulator,
            case,
            bucket,
            "q.csv",
            &answer,
            (
                400,
                "MalformedPOSTRequest",
                "The body of your POST request is not well-formed multipart/form-data.",
            ),
        )
        .await;
    }
}

/// RULE: a document is read only as far as the 20 KB that may precede its file, so a payload
/// whose delimiters never put a file part inside that span is refused without being read
/// through — whatever its size, and whatever boundary it announces.
///
/// The rows differ along what a search of the whole payload would cost: a boundary of the one
/// byte the payload repeats, a long boundary of that same byte, and a boundary that occurs in
/// it nowhere at all.
#[tokio::test]
async fn a_payload_that_puts_no_file_inside_the_ceiling_is_refused_without_being_read_through() {
    let emulator = Emulator::new();
    let bucket = "unmatched-payloads";
    emulator.create_bucket(bucket).await;

    // A payload of one repeated byte, ending in a byte no delimiter can match.
    let mut payload = vec![b'-'; 1024 * 1024];
    if let Some(last) = payload.last_mut() {
        *last = b'x';
    }

    // (case, the boundary the request announces)
    let rows: &[(&str, String)] = &[
        ("a one-byte boundary the payload repeats", "-".to_string()),
        (
            "a long boundary of that same byte",
            "-".repeat(4 * 1024),
        ),
        (
            "a boundary the payload does not carry at all",
            "emulator-form-boundary".to_string(),
        ),
    ];

    for (case, boundary) in rows {
        let media_type = format!("multipart/form-data; boundary={boundary}");
        let answer = post_payload(
            &emulator,
            bucket,
            Some(media_type.as_str()),
            payload.clone(),
        )
        .await;
        refused(
            &emulator,
            case,
            bucket,
            "unmatched.csv",
            &answer,
            (
                400,
                "MalformedPOSTRequest",
                "The body of your POST request is not well-formed multipart/form-data.",
            ),
        )
        .await;
    }
}

/// RULE: a form presenting NEITHER a policy nor a signature presents no credential, so it is
/// the anonymous caller's upload: it is served only what the bucket's own policy gives to
/// every principal, and otherwise refused `AccessDenied`.
///
/// The rows differ along what the bucket grants the anonymous principal: nothing at all, the
/// write itself, and another action entirely.
#[tokio::test]
async fn a_form_presenting_no_credential_is_served_only_what_the_bucket_makes_public() {
    // (case, the action a public statement allows — `None` for a bucket carrying no policy —
    // the status the upload must answer)
    let rows: &[(&str, Option<&str>, u16)] = &[
        ("a bucket carrying no policy at all", None, 403),
        (
            "a bucket whose policy allows the write to every principal",
            Some("s3:PutObject"),
            204,
        ),
        (
            "a bucket whose policy allows every principal another action",
            Some("s3:GetObject"),
            403,
        ),
    ];

    for (index, (case, allowed, status)) in rows.iter().enumerate() {
        let emulator = Emulator::new();
        let bucket = format!("anonymous-form-{index}");
        emulator.create_bucket(&bucket).await;
        if let Some(action) = allowed {
            // "Amazon S3 automatically enables S3 Block Public Access for new buckets", so a
            // bucket that is to carry a public statement has to have the guardrail lifted
            // first, exactly as a client of real S3 must.
            let lifted = emulator
                .s3_xml(
                    "PUT",
                    &format!("/{bucket}?publicAccessBlock"),
                    &format!(
                        "<PublicAccessBlockConfiguration xmlns=\"{XMLNS}\">\
                         <BlockPublicAcls>false</BlockPublicAcls>\
                         <IgnorePublicAcls>false</IgnorePublicAcls>\
                         <BlockPublicPolicy>false</BlockPublicPolicy>\
                         <RestrictPublicBuckets>false</RestrictPublicBuckets>\
                         </PublicAccessBlockConfiguration>"
                    ),
                )
                .await;
            assert_eq!(
                lifted.status, 200,
                "case {case:?}: lifting Block Public Access must succeed, got {} with {:?}",
                lifted.status,
                lifted.text()
            );
            let document = json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Principal": "*",
                    "Action": action,
                    "Resource": format!("arn:aws:s3:::{bucket}/*"),
                }],
            })
            .to_string();
            let put = emulator
                .s3_xml("PUT", &format!("/{bucket}?policy"), &document)
                .await;
            assert_eq!(
                put.status, 204,
                "case {case:?}: the public policy must be stored, got {} with {:?}",
                put.status,
                put.text()
            );
        }

        let key = "anonymous.csv";
        let answer = post_form(
            &emulator,
            &bucket,
            &[("key", key)],
            &[(FILE_NAME, FILE_BYTES, Some("text/csv"))],
        )
        .await;
        if *status == 403 {
            refused(
                &emulator,
                case,
                &bucket,
                key,
                &answer,
                (403, "AccessDenied", "Access Denied"),
            )
            .await;
            continue;
        }
        assert_eq!(
            answer.status, *status,
            "case {case:?}: expected HTTP {status}, got {} with {:?}",
            answer.status,
            answer.text()
        );
        let stored = get_object(&emulator, &bucket, key).await;
        assert_eq!(
            stored.status, 200,
            "case {case:?}: the public upload must be readable back, got HTTP {}",
            stored.status
        );
    }
}

/// RULE: a form that presents a credential is held to the whole presentation it is making —
/// S3 publishes two, the SigV4 one and the legacy one, each with its own fields — and a field
/// it does not carry is refused `InvalidArgument` naming the field, before anything of the
/// policy is read.
///
/// The rows differ along which presentation the form makes and which of its fields is
/// missing: each of the five SigV4 ones in turn, and each of the three legacy ones. Every
/// row's policy states a condition on the field it then drops, so a refusal naming the field
/// cannot be the policy condition answering instead.
#[tokio::test]
async fn a_form_missing_a_field_of_its_presentation_is_refused_for_that_field() {
    let emulator = Emulator::new();
    let bucket = "incomplete-presentations";
    emulator.create_bucket(bucket).await;
    let published = published();

    // (case, the field the form drops, the name the refusal states for it, whether the form
    // makes the LEGACY presentation)
    let rows: &[(&str, &str, &str, bool)] = &[
        ("no policy", "policy", "policy", false),
        ("no algorithm", "x-amz-algorithm", "X-Amz-Algorithm", false),
        ("no credential", "x-amz-credential", "X-Amz-Credential", false),
        ("no date", "x-amz-date", "X-Amz-Date", false),
        ("no signature", "x-amz-signature", "X-Amz-Signature", false),
        ("a legacy form with no policy", "policy", "policy", true),
        (
            "a legacy form with no access key id",
            "AWSAccessKeyId",
            "AWSAccessKeyId",
            true,
        ),
        (
            "a legacy form with no signature",
            "signature",
            "signature",
            true,
        ),
    ];

    for (case, dropped, named, legacy) in rows {
        let policy = encoded_policy(
            UNEXPIRED,
            json!([
                { "bucket": bucket },
                ["starts-with", "$key", ""],
                ["starts-with", "$x-amz-algorithm", ""],
                ["starts-with", "$x-amz-credential", ""],
                ["starts-with", "$x-amz-date", ""],
                ["starts-with", "$AWSAccessKeyId", ""],
            ]),
        );
        let presented = match legacy {
            true => legacy_presentation(
                &policy,
                &published.access_key_id,
                &published.secret_access_key,
            ),
            false => presentation(&policy, &published.access_key_id, &published.secret_access_key),
        };
        let key = "incomplete.csv";
        let mut fields = vec![("key", key)];
        fields.extend(
            presented
                .iter()
                .filter(|(name, _)| name != dropped)
                .map(|(name, value)| (name.as_str(), value.as_str())),
        );
        let answer = post_form(
            &emulator,
            bucket,
            &fields,
            &[(FILE_NAME, FILE_BYTES, Some("text/csv"))],
        )
        .await;
        let message = format!(
            "Bucket POST must contain a field named '{named}'.  If it is specified, please \
             check the order of the fields."
        );
        refused(
            &emulator,
            case,
            bucket,
            key,
            &answer,
            (400, "InvalidArgument", &message),
        )
        .await;
    }
}

/// RULE: the credential a form names is RESOLVED before its policy is judged — a key id this
/// emulator holds no credential for is refused `InvalidAccessKeyId`, which is terminal for a
/// client, and a signature the named credential did not produce is `SignatureDoesNotMatch`.
///
/// The rows differ along the credential: the published pair signing its own policy, a key id
/// no credential of this emulator carries, and the published key id with a signature another
/// secret produced. Every row's policy fixes the credential field with an `eq` condition, so
/// a refusal naming the KEY cannot be that condition answering instead.
#[tokio::test]
async fn a_form_is_refused_for_the_credential_it_names_before_its_policy_is_judged() {
    let emulator = Emulator::new();
    let bucket = "form-credentials";
    emulator.create_bucket(bucket).await;
    let published = published();

    // (case, the key id the credential names, the secret that signs the policy, the refusal
    // the upload must earn — `None` for a form S3 serves)
    let rows: &[(&str, &str, &str, Option<Refusal<'_>>)] = &[
        (
            "the credential this emulator published, signing its own policy",
            &published.access_key_id,
            &published.secret_access_key,
            None,
        ),
        (
            "an access key id no credential of this emulator carries",
            "AKIAIOSFODNN7EXAMPLE",
            &published.secret_access_key,
            Some((
                403,
                "InvalidAccessKeyId",
                "The AWS Access Key Id you provided does not exist in our records.",
            )),
        ),
        (
            "a key id of one character, which names no credential either",
            "A",
            &published.secret_access_key,
            Some((
                403,
                "InvalidAccessKeyId",
                "The AWS Access Key Id you provided does not exist in our records.",
            )),
        ),
        (
            "the published key id with a signature another secret produced",
            &published.access_key_id,
            "0123456789abcdef0123456789abcdef01234567",
            Some((
                403,
                "SignatureDoesNotMatch",
                "The request signature we calculated does not match the signature you \
                 provided. Check your key and signing method.",
            )),
        ),
    ];

    for (index, (case, key_id, secret, expected)) in rows.iter().enumerate() {
        let signed_at = SystemTime::now();
        let (day, _) = signing_dates(signed_at);
        let credential = format!("{key_id}/{day}/{REGION}/s3/aws4_request");
        let key = format!("credentials/{index}.csv");
        let policy = encoded_policy(
            UNEXPIRED,
            json!([
                { "bucket": bucket },
                ["starts-with", "$key", "credentials/"],
                { "x-amz-credential": credential },
            ]),
        );
        let presented = presentation(&policy, key_id, secret);
        let mut fields = vec![("key", key.as_str())];
        fields.extend(borrowed(&presented));
        let answer = post_form(
            &emulator,
            bucket,
            &fields,
            &[(FILE_NAME, FILE_BYTES, Some("text/csv"))],
        )
        .await;
        match expected {
            Some(expected) => {
                refused(&emulator, case, bucket, &key, &answer, *expected).await;
            }
            None => {
                assert_eq!(
                    answer.status,
                    204,
                    "case {case:?}: expected HTTP 204, got {} with {:?}",
                    answer.status,
                    answer.text()
                );
                let stored = get_object(&emulator, bucket, &key).await;
                assert_eq!(
                    stored.status, 200,
                    "case {case:?}: the served upload must be readable back, got HTTP {}",
                    stored.status
                );
            }
        }
    }
}

/// RULE: the LEGACY presentation authorizes an upload on its OWN three fields, in the same
/// order — the access key id resolved before the policy is judged, then the signature of that
/// policy reproduced under that credential's secret — so a complete, correctly signed legacy
/// form is served, and one naming a key id this emulator holds nothing for, or carrying a
/// signature another secret produced, is refused.
///
/// The rows differ along the credential and the secret that signed: the published key id
/// signing with its own secret, a key id no credential of this emulator carries, and the
/// published key id with another secret's signature.
#[tokio::test]
async fn a_legacy_presentation_is_served_on_its_own_three_fields() {
    let emulator = Emulator::new();
    let bucket = "legacy-presentations";
    emulator.create_bucket(bucket).await;

    // (case, the key id the form names, the secret its signature is computed under, the
    // refusal it earns — `None` for a form S3 serves)
    let rows: &[(&str, &str, &str, Option<Refusal<'_>>)] = &[
        (
            "the key id this process published, signing with its own secret",
            &published().access_key_id,
            &published().secret_access_key,
            None,
        ),
        (
            "a key id no credential of this emulator carries",
            "AKIAIOSFODNN7EXAMPLE",
            &published().secret_access_key,
            Some((
                403,
                "InvalidAccessKeyId",
                "The AWS Access Key Id you provided does not exist in our records.",
            )),
        ),
        (
            "the published key id with a signature another secret produced",
            &published().access_key_id,
            "0123456789abcdef0123456789abcdef01234567",
            Some((
                403,
                "SignatureDoesNotMatch",
                "The request signature we calculated does not match the signature you \
                 provided. Check your key and signing method.",
            )),
        ),
    ];

    for (index, (case, key_id, secret, expected)) in rows.iter().enumerate() {
        let key = format!("legacy/{index}.csv");
        let policy = encoded_policy(
            UNEXPIRED,
            json!([
                { "bucket": bucket },
                ["starts-with", "$key", "legacy/"],
                ["content-length-range", 0, 1_048_576],
            ]),
        );
        let presented = legacy_presentation(&policy, key_id, secret);
        let mut fields = vec![("key", key.as_str())];
        fields.extend(borrowed(&presented));
        let answer = post_form(
            &emulator,
            bucket,
            &fields,
            &[(FILE_NAME, FILE_BYTES, Some("text/csv"))],
        )
        .await;
        match expected {
            Some(expected) => {
                refused(&emulator, case, bucket, &key, &answer, *expected).await;
            }
            None => {
                assert_eq!(
                    answer.status,
                    204,
                    "case {case:?}: expected HTTP 204, got {} with {:?}",
                    answer.status,
                    answer.text()
                );
                let stored = get_object(&emulator, bucket, &key).await;
                assert_eq!(
                    stored.bytes(),
                    FILE_BYTES,
                    "case {case:?}: expected the attached file's bytes at {key:?}, got {:?}",
                    stored.text()
                );
            }
        }
    }
}

/// RULE: "POST requires exactly one file upload per request" — a form attaching no file part,
/// or more than one, is refused `InvalidArgument` with that sentence and stores nothing.
///
/// The rows differ along the number of file parts: none, two, and three.
#[tokio::test]
async fn a_form_must_attach_exactly_one_file_part() {
    let emulator = Emulator::new();
    let bucket = "file-part-counts";
    emulator.create_bucket(bucket).await;

    let attachment = (FILE_NAME, FILE_BYTES, Some("text/csv"));
    // (case, the file parts the form attaches)
    let rows: &[(&str, Vec<FilePart<'_>>)] = &[
        ("no file part at all", vec![]),
        ("two file parts", vec![attachment, attachment]),
        ("three file parts", vec![attachment, attachment, attachment]),
    ];

    for (case, files) in rows {
        let authentication = authentication_fields(&permissive_policy());
        let key = "counted.csv";
        let mut fields = vec![("key", key)];
        fields.extend(borrowed(&authentication));
        let answer = post_form(&emulator, bucket, &fields, files).await;
        refused(
            &emulator,
            case,
            bucket,
            key,
            &answer,
            (
                400,
                "InvalidArgument",
                "POST requires exactly one file upload per request.",
            ),
        )
        .await;
    }
}

/// RULE: a file outside the policy's `content-length-range` is refused by its SIZE, with the
/// fixed sentence S3 states for each end of that range — "your proposed upload is smaller
/// than the minimum allowed size" and "your proposed upload exceeds the maximum allowed
/// size", neither of which names a bound.
///
/// The rows differ along where the file's size falls against the range the policy states:
/// each published bound, and one byte past each of them.
#[tokio::test]
async fn a_file_outside_the_policy_content_length_range_is_refused_by_its_size() {
    let emulator = Emulator::new();
    let bucket = "sized-uploads";
    emulator.create_bucket(bucket).await;

    let minimum = 16usize;
    let maximum = 64usize;
    // (case, the number of bytes the file carries, the refusal it earns — `None` for a size
    // inside the range)
    let rows: &[(&str, usize, Option<Refusal<'_>>)] = &[
        (
            "one byte under the range's minimum",
            minimum - 1,
            Some((
                400,
                "EntityTooSmall",
                "Your proposed upload is smaller than the minimum allowed size",
            )),
        ),
        ("exactly the range's minimum", minimum, None),
        ("exactly the range's maximum", maximum, None),
        (
            "one byte over the range's maximum",
            maximum + 1,
            Some((
                400,
                "EntityTooLarge",
                "Your proposed upload exceeds the maximum allowed size",
            )),
        ),
        (
            "an empty file against a minimum of one byte",
            0,
            Some((
                400,
                "EntityTooSmall",
                "Your proposed upload is smaller than the minimum allowed size",
            )),
        ),
    ];

    for (index, (case, bytes, expected)) in rows.iter().enumerate() {
        let floor = match bytes {
            // The empty-file row is judged against a minimum of one byte, which is the
            // smallest range that refuses it.
            0 => 1,
            _ => minimum,
        };
        let policy = encoded_policy(
            UNEXPIRED,
            json!([
                { "bucket": bucket },
                ["starts-with", "$key", "sized/"],
                ["content-length-range", floor, maximum],
            ]),
        );
        let presented = presentation(
            &policy,
            &published().access_key_id,
            &published().secret_access_key,
        );
        let key = format!("sized/{index}.csv");
        let mut fields = vec![("key", key.as_str())];
        fields.extend(borrowed(&presented));
        let file = vec![b'x'; *bytes];
        let answer = post_form(
            &emulator,
            bucket,
            &fields,
            &[(FILE_NAME, file.as_slice(), Some("text/csv"))],
        )
        .await;
        match expected {
            Some(expected) => {
                refused(&emulator, case, bucket, &key, &answer, *expected).await;
                // Neither sentence names a size, so the document's own `<ProposedSize>` and
                // the bound beside it are where the refusal says which size and which bound.
                let body = answer.text();
                let (bound, owed) = match expected.1 {
                    "EntityTooSmall" => ("MinSizeAllowed", floor),
                    _ => ("MaxSizeAllowed", maximum),
                };
                assert_eq!(
                    element(&body, "ProposedSize").as_deref(),
                    Some(bytes.to_string().as_str()),
                    "case {case:?}: expected the refusal to report the proposed size, got \
                     {body:?}"
                );
                assert_eq!(
                    element(&body, bound).as_deref(),
                    Some(owed.to_string().as_str()),
                    "case {case:?}: expected the refusal to report the {bound} it was judged \
                     against, got {body:?}"
                );
            }
            None => {
                assert_eq!(
                    answer.status,
                    204,
                    "case {case:?}: expected HTTP 204, got {} with {:?}",
                    answer.status,
                    answer.text()
                );
                let stored = get_object(&emulator, bucket, &key).await;
                assert_eq!(
                    stored.bytes().len(),
                    *bytes,
                    "case {case:?}: expected the {bytes}-byte file to be stored, got {} bytes",
                    stored.bytes().len()
                );
            }
        }
    }
}

/// RULE: what a form carries BEFORE the file it uploads — its fields and that file part's own
/// head — is bounded at 20 KB: a document carrying more is not a form this endpoint reads, so
/// it is refused as the document it is (`MalformedPOSTRequest`) and stores nothing.
///
/// The rows differ along where that measure falls against the published bound: exactly on it,
/// one byte past it, and far past it.
#[tokio::test]
async fn a_form_whose_fields_before_the_file_exceed_twenty_kilobytes_is_refused() {
    let emulator = Emulator::new();
    let bucket = "pre-file-fields";
    emulator.create_bucket(bucket).await;

    /// The published ceiling on what precedes the file, in bytes.
    const CEILING: usize = 20 * 1024;
    /// The field the padding travels in: a field of the form that configures nothing, which
    /// is what every field a policy does not name is.
    const PAD_FIELD: &str = "pad";

    // (case, how many bytes the form carries before the file, the status it must answer)
    let rows: &[(&str, usize, u16)] = &[
        ("exactly the published ceiling", CEILING, 204),
        ("one byte past the ceiling", CEILING + 1, 400),
        ("far past the ceiling", CEILING * 2, 400),
    ];

    for (index, (case, carried, status)) in rows.iter().enumerate() {
        let authentication = authentication_fields(&permissive_policy());
        let key = format!("padded/{index}.csv");
        let mut fields = vec![("key".to_string(), key.clone())];
        fields.extend(authentication);
        // The padding brings what the document carries before the file to exactly what the
        // row states: what it already carries, with an empty padding field in place, is what
        // the padding's own value is sized against.
        let measured = |fields: &[(String, String)]| {
            pre_file_bytes(&borrowed(fields), FILE_NAME, Some("text/csv"))
        };
        fields.push((PAD_FIELD.to_string(), String::new()));
        let framed = measured(&fields);
        let pad = carried.saturating_sub(framed);
        if let Some(last) = fields.last_mut() {
            last.1 = "p".repeat(pad);
        }
        assert_eq!(
            measured(&fields),
            *carried,
            "case {case:?}: this row must submit {carried} bytes before its file ({framed} \
             of them framing and fields), got {}",
            measured(&fields)
        );
        let answer = post_form(
            &emulator,
            bucket,
            &borrowed(&fields),
            &[(FILE_NAME, FILE_BYTES, Some("text/csv"))],
        )
        .await;
        if *status == 400 {
            refused(
                &emulator,
                case,
                bucket,
                &key,
                &answer,
                (
                    400,
                    "MalformedPOSTRequest",
                    "The body of your POST request is not well-formed multipart/form-data.",
                ),
            )
            .await;
            continue;
        }
        assert_eq!(
            answer.status, *status,
            "case {case:?}: expected HTTP {status}, got {} with {:?}",
            answer.status,
            answer.text()
        );
        let stored = get_object(&emulator, bucket, &key).await;
        assert_eq!(
            stored.status, 200,
            "case {case:?}: a form inside the ceiling must store its file, got HTTP {}",
            stored.status
        );
    }
}
