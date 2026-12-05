// SPDX-License-Identifier: CC0-1.0

//! What `GetObjectAttributes` answers a request that asks it for PART of an object.
//!
//! Every assertion drives a real HTTP request through the router (the harness the
//! bucket-lifecycle and object suites in this crate own), so what is pinned is the wire
//! behaviour: the status and the `<Error>` document a refused read answers with.
//!
//! The rule under test: nothing this read reports can be scoped to part of the object. Its
//! input binds neither a part number nor a byte range
//! (`smithy_query(query="operation",operation="GetObjectAttributes")` reports `MaxParts` /
//! `PartNumberMarker` headers and no `PartNumber` and no `Range`), and its parts travel as a
//! PAGE of `ObjectParts` rather than one at a time. So a request that asks for part of the
//! object — however it asks — is refused `InvalidArgument` (HTTP 400) with the sentence
//! [`PART_NUMBER_NOT_ACCEPTED_MESSAGE`] and the part selector named in both
//! `<ArgumentName>` and `<ArgumentValue>`, and a request that asks for none is served the
//! whole object's attributes.
//!
//! The rows differ along HOW the request asks: the `Range` header in each of the three forms
//! HTTP's grammar defines (a window, an open end, a suffix) and one it does not, and the
//! `partNumber` query parameter with a value, with an empty value and as a bare flag. The
//! rows that ask for nothing differ along which attributes they name.

use service_com_amazonaws_s3_amazons3::state::{
    INVALID_ARGUMENT_CODE, PART_NUMBER_ARGUMENT, PART_NUMBER_NOT_ACCEPTED_MESSAGE,
};

use super::bucket_lifecycle::{router, send_bytes};
use super::object_and_tagging_roundtrip::{bucket, put_object, text};
use super::object_attributes::get_object_attributes;

/// The bytes the object under test holds.
const BODY: &[u8] = b"attributes of a whole object";

#[tokio::test]
async fn a_request_asking_for_part_of_the_object_is_refused_and_one_asking_for_none_is_served() {
    let router = router();
    let name = "attributes-part-selectors";
    bucket(&router, name).await;
    let key = "whole.txt";
    let written = put_object(&router, name, key, BODY, &[]).await;
    assert_eq!(
        written.status, 200,
        "the object must be stored first, got {} with body {:?}",
        written.status,
        text(&written)
    );

    // Asking through the `Range` HEADER, in every form the `bytes` unit defines and one it
    // does not: the header is not this operation's input whatever it carries, so each is the
    // same refusal.
    for range in [
        "bytes=0-3",
        "bytes=4-",
        "bytes=-4",
        "bytes=0-3,8-9",
        "items=0-9",
    ] {
        let answer = send_bytes(
            &router,
            "GET",
            &format!("/{name}/{key}?attributes"),
            &[
                ("x-amz-object-attributes", "ETag, ObjectSize"),
                ("range", range),
            ],
            b"",
        )
        .await;
        assert_refused(&format!("Range {range:?}"), &answer);
    }

    // And through the `partNumber` QUERY parameter, however its value is spelled — with a
    // number, with an empty value, and as a bare flag with no `=` at all.
    for query in ["&partNumber=1", "&partNumber=9999", "&partNumber=", "&partNumber"] {
        let answer =
            get_object_attributes(&router, name, key, query, &["ETag", "ObjectSize"]).await;
        assert_refused(&format!("query {query:?}"), &answer);
    }

    // A read that asks for no part of the object is served the whole object's attributes,
    // whichever fields it names.
    for attributes in [
        vec!["ETag"],
        vec!["ObjectSize"],
        vec!["ETag", "ObjectSize", "StorageClass"],
    ] {
        let answer = get_object_attributes(&router, name, key, "", &attributes).await;
        assert_eq!(
            answer.status, 200,
            "case {attributes:?}: a read asking for no part of the object is served, got {} \
             with body {:?}",
            answer.status,
            text(&answer)
        );
        assert_eq!(
            answer.element("Code"),
            None,
            "case {attributes:?}: a served read carries no error document, got {:?}",
            text(&answer)
        );
    }
}

/// What the refusal of a part selector answers: the status, the code, the sentence and the
/// pair that names the selector.
fn assert_refused(case: &str, answer: &super::bucket_lifecycle::Answer) {
    assert_eq!(
        answer.status, 400,
        "case {case}: asking for part of the object is refused, got {} with body {:?}",
        answer.status,
        text(answer)
    );
    assert_eq!(
        answer.error_code(),
        INVALID_ARGUMENT_CODE,
        "case {case}: expected {INVALID_ARGUMENT_CODE}, got {:?}",
        answer.error_code()
    );
    assert_eq!(
        answer.error_message(),
        PART_NUMBER_NOT_ACCEPTED_MESSAGE,
        "case {case}: expected {PART_NUMBER_NOT_ACCEPTED_MESSAGE:?}, got {:?}",
        answer.error_message()
    );
    assert_eq!(
        answer.element("ArgumentName").as_deref(),
        Some(PART_NUMBER_ARGUMENT),
        "case {case}: the refusal names the part selector in ArgumentName, got {:?}",
        answer.element("ArgumentName")
    );
    assert_eq!(
        answer.element("ArgumentValue").as_deref(),
        Some(PART_NUMBER_ARGUMENT),
        "case {case}: the refusal names the part selector in ArgumentValue, got {:?}",
        answer.element("ArgumentValue")
    );
}
