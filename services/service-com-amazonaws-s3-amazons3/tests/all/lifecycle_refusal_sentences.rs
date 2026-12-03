// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SENTENCE a refused `PutBucketLifecycleConfiguration` carries, over
//! the two refusals that name something about the configuration rather than the document:
//!
//! * an action that cannot be scoped by a filter predicate is refused naming the predicate
//!   CLASS the filter stated — the one thing the filter scopes the rule by — however many
//!   members of that class the filter names and wherever it names them;
//! * a configuration put on a DIRECTORY bucket naming a member that kind of bucket does not
//!   serve is refused naming the FEATURE class it asked for, so two spellings of one
//!   unsupported behaviour are refused with one sentence and two different behaviours are
//!   told apart by theirs.
//!
//! A client branches on that pair — the code and the message — so each row below asserts both,
//! and then re-reads the bucket's configuration: a refused put states a rule, it does not
//! change what a later caller sees.

use service_com_amazonaws_s3_amazons3::state::{
    INVALID_REQUEST_CODE, INVALID_REQUEST_STATUS, NOT_IMPLEMENTED_CODE, NOT_IMPLEMENTED_STATUS,
};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, send, Answer};
use super::bucket_lifecycle_configuration::{configuration, put_lifecycle, rule};
use super::directory_bucket_sessions_and_appends::directory_bucket;
use super::object_and_tagging_roundtrip::{bucket, text};

/// `GET /<bucket>?lifecycle` — `GetBucketLifecycleConfiguration`, the reader every row below
/// converges on.
async fn get_lifecycle(router: &MultiServiceRouter, bucket: &str) -> Answer {
    send(router, "GET", &format!("/{bucket}?lifecycle"), &[], "").await
}

/// The error an answer carries, as the pair a client branches on.
fn refusal(answer: &Answer) -> (String, String) {
    (answer.error_code(), answer.error_message())
}

/// The rule a bucket of either kind serves, which every case below leaves stored beside the
/// configuration under test — so a refusal can be shown to leave it exactly as it was.
const DAY_COUNT_RULE: &str = "<ID>kept</ID><Filter><Prefix>kept/</Prefix></Filter>\
                              <Status>Enabled</Status><Expiration><Days>30</Days></Expiration>";

/// RULE: a rule whose filter scopes it by a predicate an action cannot be scoped by is refused
/// naming that action and the predicate CLASS the filter stated — one subject per class, since
/// every member of a class scopes the rule by the same thing.
///
/// The rows differ along which class the filter names (object tags, object size), which member
/// of it states the class (either size bound, either bound inside a conjunction, both bounds at
/// once, a tag beside a prefix), and which of the two unscopable actions the rule carries,
/// against a filter naming only a prefix — which scopes either action.
#[tokio::test]
async fn an_unscopable_action_is_refused_naming_the_predicate_class() {
    let router = router();
    let name = "lifecycle-sentence-predicates";
    bucket(&router, name).await;
    let kept = configuration(&[rule(DAY_COUNT_RULE)]);
    assert_eq!(
        put_lifecycle(&router, name, &[], &kept).await.status,
        200,
        "the day-count rule every case keeps beside the one under test must be stored"
    );

    // (case, the filter's predicates, the class the refusal names — None for a filter whose
    // predicate scopes either action)
    let filters: [(&str, &str, Option<&str>); 7] = [
        (
            "a tag",
            "<Tag><Key>team</Key><Value>data</Value></Tag>",
            Some("Tags"),
        ),
        (
            "a tag beside a prefix",
            "<And><Prefix>logs/</Prefix><Tag><Key>team</Key><Value>data</Value></Tag></And>",
            Some("Tags"),
        ),
        (
            "a minimum object size",
            "<ObjectSizeGreaterThan>2048</ObjectSizeGreaterThan>",
            Some("Object Size"),
        ),
        (
            "a maximum object size",
            "<ObjectSizeLessThan>1048576</ObjectSizeLessThan>",
            Some("Object Size"),
        ),
        (
            "a maximum object size beside a prefix",
            "<And><Prefix>logs/</Prefix><ObjectSizeLessThan>1048576</ObjectSizeLessThan></And>",
            Some("Object Size"),
        ),
        (
            "both object-size bounds beside a prefix",
            "<And><Prefix>logs/</Prefix><ObjectSizeGreaterThan>2048</ObjectSizeGreaterThan>\
             <ObjectSizeLessThan>1048576</ObjectSizeLessThan></And>",
            Some("Object Size"),
        ),
        ("a prefix alone", "<Prefix>logs/</Prefix>", None),
    ];
    // The two actions a predicate cannot scope, each with the member that states it: an upload
    // still in progress and a delete marker carry neither a tag set nor a size.
    let actions: [(&str, &str); 2] = [
        (
            "AbortIncompleteMultipartUpload",
            "<AbortIncompleteMultipartUpload><DaysAfterInitiation>3\
             </DaysAfterInitiation></AbortIncompleteMultipartUpload>",
        ),
        (
            "ExpiredObjectDeleteMarker",
            "<Expiration><ExpiredObjectDeleteMarker>true</ExpiredObjectDeleteMarker>\
             </Expiration>",
        ),
    ];

    for (action, member) in actions {
        for (scope, filter, class) in filters {
            let case = format!("{action} scoped by {scope}");
            let body = format!(
                "<ID>under-test</ID><Filter>{filter}</Filter><Status>Enabled</Status>{member}"
            );
            let answer = put_lifecycle(
                &router,
                name,
                &[],
                &configuration(&[rule(DAY_COUNT_RULE), rule(&body)]),
            )
            .await;
            match class {
                None => {
                    assert_eq!(
                        answer.status,
                        200,
                        "case {case:?}: a prefix scopes either action, got {} {:?}",
                        answer.status,
                        refusal(&answer)
                    );
                    // Stored, so the read reports it — and then the baseline the refusal rows
                    // converge on is put back.
                    let read = get_lifecycle(&router, name).await;
                    assert!(
                        text(&read).contains("<ID>under-test</ID>"),
                        "case {case:?}: an accepted put is what a later read reports, got {:?}",
                        text(&read)
                    );
                    assert_eq!(
                        put_lifecycle(&router, name, &[], &kept).await.status,
                        200,
                        "case {case:?}: the baseline configuration must be restored"
                    );
                }
                Some(class) => {
                    assert_eq!(
                        (answer.status, refusal(&answer)),
                        (
                            INVALID_REQUEST_STATUS,
                            (
                                INVALID_REQUEST_CODE.to_string(),
                                format!("{action} cannot be specified with {class}.")
                            )
                        ),
                        "case {case:?}: the refusal names the predicate class, got {} {:?}",
                        answer.status,
                        refusal(&answer)
                    );
                    // And the refused put changed nothing: the configuration a later caller
                    // reads is the one that was stored before it.
                    let read = get_lifecycle(&router, name).await;
                    assert!(
                        text(&read).contains("<ID>kept</ID>")
                            && !text(&read).contains("<ID>under-test</ID>"),
                        "case {case:?}: a refused put leaves the stored configuration as it \
                         was, got {:?}",
                        text(&read)
                    );
                }
            }
        }
    }
}

/// RULE: a configuration put on a DIRECTORY bucket naming a member that kind of bucket does not
/// serve is refused naming the FEATURE class it asked for — one sentence per class, so the two
/// spellings of a versioned-object expiry and the two spellings of a transition each state one
/// subject, and the dated form of an expiration is told apart from both.
///
/// The rows differ along which class the configuration names and which member states it: a
/// transition by day count and one by date, a noncurrent-version transition, the two
/// versioned-object expiry members, a tag filter and an expiration measured from a date —
/// against the expiry by day count and the upload cancellation such a bucket does serve.
#[tokio::test]
async fn a_directory_bucket_put_is_refused_naming_the_feature_class() {
    let router = router();
    let name = "lifecycle-sentence--use1-az4--x-s3";
    directory_bucket(&router, name, "use1-az4").await;
    let kept = configuration(&[rule(DAY_COUNT_RULE)]);
    assert_eq!(
        put_lifecycle(&router, name, &[], &kept).await.status,
        200,
        "a directory bucket serves an expiry by day count"
    );

    // The sentence frame each class's subject is stated in.
    let unsupported = |subject: &str| format!("{subject} not supported in S3 Express lifecycle \
                                               configurations.");

    // (case, the members under test, the subject the refusal names)
    let rows: [(&str, &str, &str); 7] = [
        (
            "a transition by day count",
            "<Transition><Days>30</Days><StorageClass>GLACIER</StorageClass></Transition>",
            "Transition rules are",
        ),
        (
            "a transition by date",
            "<Transition><Date>2030-01-01T00:00:00Z</Date>\
             <StorageClass>GLACIER</StorageClass></Transition>",
            "Transition rules are",
        ),
        (
            "a noncurrent-version transition",
            "<NoncurrentVersionTransition><NoncurrentDays>30</NoncurrentDays>\
             <StorageClass>GLACIER</StorageClass></NoncurrentVersionTransition>",
            "Transition rules are",
        ),
        (
            "a noncurrent-version expiration",
            "<NoncurrentVersionExpiration><NoncurrentDays>30</NoncurrentDays>\
             </NoncurrentVersionExpiration>",
            "Noncurrent version and delete marker expiration rules are",
        ),
        (
            "an expiry of delete markers",
            "<Expiration><ExpiredObjectDeleteMarker>true</ExpiredObjectDeleteMarker>\
             </Expiration>",
            "Noncurrent version and delete marker expiration rules are",
        ),
        (
            "an expiration measured from a date",
            "<Expiration><Date>2030-01-01T00:00:00Z</Date></Expiration>",
            "Expiration based on Date is",
        ),
        (
            "an expiration measured from the last midnight of a leap day",
            "<Expiration><Date>2028-02-29T00:00:00Z</Date></Expiration>",
            "Expiration based on Date is",
        ),
    ];

    for (case, members, subject) in rows {
        let body =
            format!("<ID>under-test</ID><Filter><Prefix>logs/</Prefix></Filter>\
                     <Status>Enabled</Status>{members}");
        let answer = put_lifecycle(
            &router,
            name,
            &[],
            &configuration(&[rule(DAY_COUNT_RULE), rule(&body)]),
        )
        .await;
        assert_eq!(
            (answer.status, refusal(&answer)),
            (
                NOT_IMPLEMENTED_STATUS,
                (
                    NOT_IMPLEMENTED_CODE.to_string(),
                    unsupported(subject)
                )
            ),
            "case {case:?}: the refusal names the feature class, got {} {:?}",
            answer.status,
            refusal(&answer)
        );
        let read = get_lifecycle(&router, name).await;
        assert!(
            text(&read).contains("<ID>kept</ID>") && !text(&read).contains("<ID>under-test</ID>"),
            "case {case:?}: a refused put leaves the stored configuration as it was, got {:?}",
            text(&read)
        );
    }

    // A tag filter is a predicate rather than an action, so it is stated as the whole filter.
    let tagged = "<ID>under-test</ID><Filter><Tag><Key>team</Key><Value>data</Value></Tag>\
                  </Filter><Status>Enabled</Status><Expiration><Days>7</Days></Expiration>";
    let answer = put_lifecycle(
        &router,
        name,
        &[],
        &configuration(&[rule(DAY_COUNT_RULE), rule(tagged)]),
    )
    .await;
    assert_eq!(
        (answer.status, refusal(&answer)),
        (
            NOT_IMPLEMENTED_STATUS,
            (
                NOT_IMPLEMENTED_CODE.to_string(),
                unsupported("Tag filters are")
            )
        ),
        "case \"a tag filter\": the refusal names the feature class, got {} {:?}",
        answer.status,
        refusal(&answer)
    );

    // And what such a bucket DOES serve is still served: the two behaviours the narrower
    // surface carries, in one configuration.
    let served = configuration(&[
        rule(DAY_COUNT_RULE),
        rule(
            "<ID>cancel</ID><Filter><Prefix>uploads/</Prefix></Filter><Status>Enabled</Status>\
             <AbortIncompleteMultipartUpload><DaysAfterInitiation>3\
             </DaysAfterInitiation></AbortIncompleteMultipartUpload>",
        ),
    ]);
    let stored = put_lifecycle(&router, name, &[], &served).await;
    assert_eq!(
        stored.status,
        200,
        "a directory bucket serves expiry by day count and upload cancellation, got {} {:?}",
        stored.status,
        refusal(&stored)
    );
    let read = get_lifecycle(&router, name).await;
    for fragment in ["<ID>kept</ID>", "<ID>cancel</ID>"] {
        assert!(
            text(&read).contains(fragment),
            "the stored configuration must report {fragment:?}, got {:?}",
            text(&read)
        );
    }
}
