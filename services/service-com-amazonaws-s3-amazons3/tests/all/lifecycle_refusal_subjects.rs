// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHAT a refused `PutBucketLifecycleConfiguration` names in its sentence:
//! the CLASS of the thing the configuration asked for, and nothing the request carried.
//!
//! Two refusals state something about the configuration rather than about the document, and
//! both name a class:
//!
//! * an action a filter predicate cannot scope is refused naming that action and the PREDICATE
//!   class the filter stated — object tags, or object size — so a filter naming several members
//!   of one class, or members of both classes, is still refused naming exactly ONE class, never
//!   a list of the members the filter happened to state;
//! * a configuration put on a DIRECTORY bucket naming a member that kind of bucket does not
//!   serve is refused naming the FEATURE class it asked for, so the two spellings of a
//!   versioned-object expiry share one subject and the dated form of an expiration has its own.
//!
//! Neither sentence quotes the request back: the tag keys, the object sizes, the dates and the
//! rule identifiers a configuration carried are absent from it, so two configurations that ask
//! for the same class are refused with one sentence. The rows below therefore vary the member
//! that states the class, its value, how many members state it and where in the configuration
//! the rule sits, and assert the one sentence each class is refused with — plus that a refused
//! put leaves the stored configuration exactly as it was.

use service_com_amazonaws_s3_amazons3::state::{
    INVALID_REQUEST_CODE, INVALID_REQUEST_STATUS, NOT_IMPLEMENTED_CODE, NOT_IMPLEMENTED_STATUS,
};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, send, Answer};
use super::bucket_lifecycle_configuration::{configuration, put_lifecycle, rule};
use super::directory_bucket_sessions_and_appends::directory_bucket;
use super::object_and_tagging_roundtrip::{bucket, text};

/// `GET /<bucket>?lifecycle` — `GetBucketLifecycleConfiguration`, the reader every case below
/// converges on to show that a refusal changed nothing.
async fn get_lifecycle(router: &MultiServiceRouter, bucket: &str) -> Answer {
    send(router, "GET", &format!("/{bucket}?lifecycle"), &[], "").await
}

/// The error an answer carries, as the pair a client branches on.
fn refusal(answer: &Answer) -> (String, String) {
    (answer.error_code(), answer.error_message())
}

/// The rule every bucket kind serves, kept beside the rule under test so a refusal can be shown
/// to leave the stored configuration as it was.
const KEPT_RULE: &str = "<ID>kept</ID><Filter><Prefix>kept/</Prefix></Filter>\
                         <Status>Enabled</Status><Expiration><Days>30</Days></Expiration>";

/// The identifier the rule under test carries in every case — one of the parts of the request a
/// refusal may not quote back.
const RULE_UNDER_TEST: &str = "under-test";

/// The action that cancels an upload still in progress, with the member that states it
/// (`LifecycleRule$AbortIncompleteMultipartUpload`).
const ABORT_ACTION: (&str, &str) = (
    "AbortIncompleteMultipartUpload",
    "<AbortIncompleteMultipartUpload><DaysAfterInitiation>3</DaysAfterInitiation>\
     </AbortIncompleteMultipartUpload>",
);

/// The action that removes a delete marker left with no noncurrent versions, with the member
/// that states it (`LifecycleExpiration$ExpiredObjectDeleteMarker`).
const DELETE_MARKER_ACTION: (&str, &str) = (
    "ExpiredObjectDeleteMarker",
    "<Expiration><ExpiredObjectDeleteMarker>true</ExpiredObjectDeleteMarker></Expiration>",
);

/// The two predicate CLASSES a filter can scope a rule by that neither action above can be
/// scoped by, each as the refusal names it.
const TAGS: &str = "Tags";
const OBJECT_SIZE: &str = "Object Size";

/// One row of the predicate-class table.
struct PredicateRow {
    /// What the row varies, for the assertion messages.
    case: &'static str,
    /// The filter's predicates, as the document states them.
    filter: &'static str,
    /// The predicate classes the filter scopes the rule by: a refusal names exactly one of
    /// them, whichever members stated it.
    classes: &'static [&'static str],
    /// Parts of the REQUEST no refusal may quote back — the values and member spellings this
    /// filter carried.
    never_quoted: &'static [&'static str],
}

/// The sentence a rule carrying `action` under a filter scoping it by `class` is refused with.
fn unscopable(action: &str, class: &str) -> String {
    format!("{action} cannot be specified with {class}.")
}

/// RULE: a rule whose filter scopes it by a predicate class one of its actions cannot be scoped
/// by is refused naming that action and exactly ONE predicate class, with nothing of the
/// request in the sentence.
///
/// The rows differ along which class the filter states, which member states it
/// (`ObjectSizeGreaterThan`, `ObjectSizeLessThan`, a `Tag`, each on its own or inside an `And`),
/// how many members of a class the filter names, the values they carry, and whether the filter
/// names both classes at once — against a filter naming only a prefix, which scopes either
/// action.
#[tokio::test]
async fn an_unscopable_action_is_refused_naming_exactly_one_predicate_class() {
    let router = router();
    let name = "lifecycle-subject-predicates";
    bucket(&router, name).await;
    let kept = configuration(&[rule(KEPT_RULE)]);
    assert_eq!(
        put_lifecycle(&router, name, &[], &kept).await.status,
        200,
        "the rule every case keeps beside the one under test must be stored"
    );

    let rows: [PredicateRow; 8] = [
        PredicateRow {
            case: "a minimum object size of zero bytes",
            filter: "<ObjectSizeGreaterThan>0</ObjectSizeGreaterThan>",
            classes: &[OBJECT_SIZE],
            never_quoted: &["ObjectSizeGreaterThan"],
        },
        PredicateRow {
            case: "a minimum object size of five gibibytes",
            filter: "<ObjectSizeGreaterThan>5368709120</ObjectSizeGreaterThan>",
            classes: &[OBJECT_SIZE],
            never_quoted: &["ObjectSizeGreaterThan", "5368709120"],
        },
        PredicateRow {
            case: "a maximum object size",
            filter: "<ObjectSizeLessThan>1048576</ObjectSizeLessThan>",
            classes: &[OBJECT_SIZE],
            never_quoted: &["ObjectSizeLessThan", "1048576"],
        },
        PredicateRow {
            case: "both object-size bounds inside a conjunction",
            filter: "<And><Prefix>logs/</Prefix>\
                     <ObjectSizeGreaterThan>1024</ObjectSizeGreaterThan>\
                     <ObjectSizeLessThan>1048576</ObjectSizeLessThan></And>",
            classes: &[OBJECT_SIZE],
            never_quoted: &[
                "ObjectSizeGreaterThan",
                "ObjectSizeLessThan",
                "1024",
                "1048576",
                "logs/",
            ],
        },
        PredicateRow {
            case: "one tag",
            filter: "<Tag><Key>team</Key><Value>data</Value></Tag>",
            classes: &[TAGS],
            never_quoted: &["team", "data", "Tag>"],
        },
        PredicateRow {
            case: "two tags inside a conjunction",
            filter: "<And><Prefix>logs/</Prefix><Tag><Key>team</Key><Value>data</Value></Tag>\
                     <Tag><Key>tier</Key><Value>cold</Value></Tag></And>",
            classes: &[TAGS],
            never_quoted: &["team", "tier", "cold", "logs/"],
        },
        // A filter stating BOTH classes is still refused naming ONE of them: the sentence names
        // the class of predicate the action cannot be scoped by, not the list of members the
        // filter happened to carry.
        PredicateRow {
            case: "a tag beside a maximum object size",
            filter: "<And><Tag><Key>team</Key><Value>data</Value></Tag>\
                     <ObjectSizeLessThan>1048576</ObjectSizeLessThan></And>",
            classes: &[TAGS, OBJECT_SIZE],
            never_quoted: &["team", "data", "ObjectSizeLessThan", "1048576"],
        },
        PredicateRow {
            case: "a tag beside both object-size bounds",
            filter: "<And><Tag><Key>tier</Key><Value>cold</Value></Tag>\
                     <ObjectSizeGreaterThan>1024</ObjectSizeGreaterThan>\
                     <ObjectSizeLessThan>1048576</ObjectSizeLessThan></And>",
            classes: &[TAGS, OBJECT_SIZE],
            never_quoted: &["tier", "cold", "ObjectSizeGreaterThan", "1024"],
        },
    ];

    for (action, member) in [ABORT_ACTION, DELETE_MARKER_ACTION] {
        for row in &rows {
            let case = format!("{action} scoped by {}", row.case);
            let under_test = format!(
                "<ID>{RULE_UNDER_TEST}</ID><Filter>{}</Filter><Status>Enabled</Status>{member}",
                row.filter
            );
            let answer = put_lifecycle(
                &router,
                name,
                &[],
                &configuration(&[rule(KEPT_RULE), rule(&under_test)]),
            )
            .await;
            let (code, message) = refusal(&answer);
            let admitted: Vec<String> = row
                .classes
                .iter()
                .map(|class| unscopable(action, class))
                .collect();
            assert_eq!(
                (answer.status, code.as_str()),
                (INVALID_REQUEST_STATUS, INVALID_REQUEST_CODE),
                "case {case:?}: the refusal keeps its published status and code, got {} {:?}",
                answer.status,
                refusal(&answer)
            );
            assert!(
                admitted.contains(&message),
                "case {case:?}: the refusal names the action and exactly one predicate class, \
                 one of {admitted:?}, got {message:?}"
            );
            for fragment in row.never_quoted.iter().copied().chain([RULE_UNDER_TEST]) {
                assert!(
                    !message.contains(fragment),
                    "case {case:?}: the refusal states the rule rather than quoting \
                     {fragment:?} back, got {message:?}"
                );
            }
            // And the refused put wrote nothing: the configuration a later caller reads is the
            // one that was stored before it.
            let read = get_lifecycle(&router, name).await;
            assert!(
                text(&read).contains("<ID>kept</ID>")
                    && !text(&read).contains(RULE_UNDER_TEST),
                "case {case:?}: a refused put leaves the stored configuration as it was, got \
                 {:?}",
                text(&read)
            );
        }
    }

    // The sentence is about the rule the configuration broke, so it does not move with the
    // rule: the same rule refused above states the same thing wherever the document carries it,
    // and names neither its own identifier nor its position.
    let under_test = format!(
        "<ID>{RULE_UNDER_TEST}</ID><Filter><ObjectSizeLessThan>4096</ObjectSizeLessThan>\
         </Filter><Status>Enabled</Status>{}",
        ABORT_ACTION.1
    );
    let other = "<ID>other</ID><Filter><Prefix>other/</Prefix></Filter><Status>Enabled</Status>\
                 <Expiration><Days>7</Days></Expiration>";
    for (case, rules) in [
        ("first of three rules", vec![rule(&under_test), rule(KEPT_RULE), rule(other)]),
        ("last of three rules", vec![rule(KEPT_RULE), rule(other), rule(&under_test)]),
    ] {
        let answer = put_lifecycle(&router, name, &[], &configuration(&rules)).await;
        assert_eq!(
            (answer.status, refusal(&answer)),
            (
                INVALID_REQUEST_STATUS,
                (
                    INVALID_REQUEST_CODE.to_string(),
                    unscopable(ABORT_ACTION.0, OBJECT_SIZE)
                )
            ),
            "case {case:?}: the sentence does not depend on where the rule sits, got {} {:?}",
            answer.status,
            refusal(&answer)
        );
    }
}

/// One row of the directory-bucket feature table.
struct FeatureRow {
    /// What the row varies, for the assertion messages.
    case: &'static str,
    /// The members of the rule under test, as the document states them.
    members: &'static str,
    /// The subject the refusal names: the class of behaviour the member belongs to.
    subject: &'static str,
    /// Parts of the REQUEST no refusal may quote back.
    never_quoted: &'static [&'static str],
}

/// The sentence a directory bucket's lifecycle surface refuses `subject` with.
fn unsupported(subject: &str) -> String {
    format!("{subject} not supported in S3 Express lifecycle configurations.")
}

/// RULE: a lifecycle configuration put on a DIRECTORY bucket naming a member that kind of bucket
/// does not serve is refused naming the FEATURE class the member belongs to, with nothing of the
/// request in the sentence — and a rule that breaks a published rule EVERY bucket is judged by
/// is refused for that instead, since the bucket's kind narrows a surface rather than replacing
/// the rules a configuration is judged by.
///
/// The rows differ along which class the configuration names, which member states it and what
/// value that member carries; the general-purpose bucket at the end shows the same members
/// being served, so the refusal is about the bucket's KIND and not about the member.
#[tokio::test]
async fn a_directory_bucket_put_is_refused_naming_the_feature_class() {
    let router = router();
    let express = "lifecycle-subject--use1-az4--x-s3";
    directory_bucket(&router, express, "use1-az4").await;
    let kept = configuration(&[rule(KEPT_RULE)]);
    assert_eq!(
        put_lifecycle(&router, express, &[], &kept).await.status,
        200,
        "a directory bucket serves an expiry by day count"
    );

    // The date-based expiry and the versioned-object expiry, each stated two ways.
    let rows: [FeatureRow; 4] = [
        FeatureRow {
            case: "an expiration measured from a date in the near future",
            members: "<Expiration><Date>2026-12-31T00:00:00Z</Date></Expiration>",
            subject: "Expiration based on Date is",
            never_quoted: &["2026-12-31"],
        },
        FeatureRow {
            case: "an expiration measured from a date a decade out",
            members: "<Expiration><Date>2040-07-01T00:00:00Z</Date></Expiration>",
            subject: "Expiration based on Date is",
            never_quoted: &["2040-07-01"],
        },
        FeatureRow {
            case: "an expiry of delete markers",
            members: "<Expiration><ExpiredObjectDeleteMarker>true\
                      </ExpiredObjectDeleteMarker></Expiration>",
            subject: "Noncurrent version and delete marker expiration rules are",
            never_quoted: &["ExpiredObjectDeleteMarker", "true"],
        },
        FeatureRow {
            case: "an expiry of noncurrent versions",
            members: "<NoncurrentVersionExpiration><NoncurrentDays>12</NoncurrentDays>\
                      </NoncurrentVersionExpiration>",
            subject: "Noncurrent version and delete marker expiration rules are",
            never_quoted: &["NoncurrentDays", "12"],
        },
    ];

    for row in &rows {
        let under_test = format!(
            "<ID>{RULE_UNDER_TEST}</ID><Filter><Prefix>logs/</Prefix></Filter>\
             <Status>Enabled</Status>{}",
            row.members
        );
        let answer = put_lifecycle(
            &router,
            express,
            &[],
            &configuration(&[rule(KEPT_RULE), rule(&under_test)]),
        )
        .await;
        let case = row.case;
        assert_eq!(
            (answer.status, refusal(&answer)),
            (
                NOT_IMPLEMENTED_STATUS,
                (
                    NOT_IMPLEMENTED_CODE.to_string(),
                    unsupported(row.subject)
                )
            ),
            "case {case:?}: the refusal names the feature class, got {} {:?}",
            answer.status,
            refusal(&answer)
        );
        let message = answer.error_message();
        for fragment in row.never_quoted.iter().copied().chain([RULE_UNDER_TEST]) {
            assert!(
                !message.contains(fragment),
                "case {case:?}: the refusal states the rule rather than quoting {fragment:?} \
                 back, got {message:?}"
            );
        }
        let read = get_lifecycle(&router, express).await;
        assert!(
            text(&read).contains("<ID>kept</ID>") && !text(&read).contains(RULE_UNDER_TEST),
            "case {case:?}: a refused put leaves the stored configuration as it was, got {:?}",
            text(&read)
        );
    }

    // A rule that breaks a published rule EVERY lifecycle configuration is judged by is refused
    // for THAT, on a directory bucket as on any other: the narrower surface removes behaviours,
    // it does not change what a configuration has to satisfy — so a delete-marker expiry under a
    // tag filter is refused as an action a tag cannot scope rather than as a feature the bucket
    // lacks.
    let both = format!(
        "<ID>{RULE_UNDER_TEST}</ID><Filter><Tag><Key>team</Key><Value>data</Value></Tag>\
         </Filter><Status>Enabled</Status>{}",
        DELETE_MARKER_ACTION.1
    );
    let answer = put_lifecycle(
        &router,
        express,
        &[],
        &configuration(&[rule(KEPT_RULE), rule(&both)]),
    )
    .await;
    assert_eq!(
        (answer.status, refusal(&answer)),
        (
            INVALID_REQUEST_STATUS,
            (
                INVALID_REQUEST_CODE.to_string(),
                unscopable(DELETE_MARKER_ACTION.0, TAGS)
            )
        ),
        "case \"a rule wrong for every bucket on a directory bucket\": the shared rules are \
         judged first, got {} {:?}",
        answer.status,
        refusal(&answer)
    );

    // And every member refused above is served by a GENERAL PURPOSE bucket, which is what makes
    // those refusals about the bucket's kind: the same rules are stored and read back there.
    let general = "lifecycle-subject-general";
    bucket(&router, general).await;
    let served = configuration(&[
        rule("<ID>dated</ID><Filter><Prefix>logs/</Prefix></Filter><Status>Enabled</Status>\
              <Expiration><Date>2026-12-31T00:00:00Z</Date></Expiration>"),
        rule("<ID>markers</ID><Filter><Prefix>markers/</Prefix></Filter><Status>Enabled</Status>\
              <Expiration><ExpiredObjectDeleteMarker>true</ExpiredObjectDeleteMarker>\
              </Expiration>"),
        rule("<ID>noncurrent</ID><Filter><Prefix>old/</Prefix></Filter><Status>Enabled</Status>\
              <NoncurrentVersionExpiration><NoncurrentDays>12</NoncurrentDays>\
              </NoncurrentVersionExpiration>"),
    ]);
    let stored = put_lifecycle(&router, general, &[], &served).await;
    assert_eq!(
        stored.status,
        200,
        "a general purpose bucket serves a dated expiry, a delete-marker expiry and a \
         noncurrent-version expiry, got {} {:?}",
        stored.status,
        refusal(&stored)
    );
    let read = get_lifecycle(&router, general).await;
    for fragment in ["<ID>dated</ID>", "<ID>markers</ID>", "<ID>noncurrent</ID>"] {
        assert!(
            text(&read).contains(fragment),
            "the stored configuration must report {fragment:?}, got {:?}",
            text(&read)
        );
    }
}
