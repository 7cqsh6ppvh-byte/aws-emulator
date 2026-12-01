// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH lifecycle configurations S3 admits, over the rules a
//! configuration has to satisfy rather than over one document:
//!
//! * a document validates against the published schema only if every element it names is one
//!   the schema declares inside the container it arrived in AS MANY TIMES as it names it — a
//!   single member of a structure is named once, and only a LIST member (`Rule`, `Transition`,
//!   `NoncurrentVersionTransition`, and the `Tag` of an `And`) may be named again;
//! * `NewerNoncurrentVersions` retains "up to 100 noncurrent versions"
//!   (`NoncurrentVersionExpiration$NewerNoncurrentVersions`) and at least one, and the refusal
//!   names the ACTION the member arrived in;
//! * a rule written in the legacy form — one identifying its objects with the rule-level
//!   `Prefix` — cannot name a member the current version of the API introduced;
//! * a key prefix is bounded where an object key is, at 1,024 bytes, wherever the rule states
//!   it;
//! * `AbortIncompleteMultipartUpload` and `ExpiredObjectDeleteMarker` act on something a tag
//!   or an object-size predicate cannot describe, so neither can be scoped by one;
//! * `NoncurrentVersionTransition$NoncurrentDays` publishes no floor where
//!   `NoncurrentVersionExpiration$NoncurrentDays` publishes one ("the value must be a non-zero
//!   positive integer");
//! * a rule `ID` is "unique identifier for the rule" as the document spells it, so two that
//!   differ in case are two identifiers;
//! * `x-amz-transition-default-minimum-object-size` names one of two BEHAVIOURS, matched
//!   however a client cases it and refused for a value naming neither;
//! * "lifecyle configurations for directory buckets only support expiring objects and
//!   cancelling multipart uploads. Expiring of versioned objects, transitions and tag filters
//!   are not supported" (`PutBucketLifecycleConfiguration`'s own documentation).
//!
//! Every assertion drives a real HTTP request through the router (the harness
//! [`super::bucket_lifecycle`] owns), so what is pinned is the wire behaviour.

use service_com_amazonaws_s3_amazons3::ops::types::TRANSITION_DEFAULT_MINIMUM_OBJECT_SIZE_VALUES;
use service_com_amazonaws_s3_amazons3::state::{
    lifecycle_v2_only_element_message, DEFAULT_TRANSITION_MINIMUM_OBJECT_SIZE,
    INVALID_REQUEST_CODE, MALFORMED_XML_CODE, MALFORMED_XML_MESSAGE, MAX_LIFECYCLE_PREFIX_BYTES,
    MAX_NEWER_NONCURRENT_VERSIONS, NOT_IMPLEMENTED_CODE, NOT_IMPLEMENTED_HEADER_MESSAGE,
    NO_SUCH_LIFECYCLE_CONFIGURATION_CODE,
};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, send, Answer};
use super::bucket_lifecycle_configuration::{configuration, put_lifecycle, rule};
use super::directory_bucket_sessions_and_appends::directory_bucket;
use super::object_and_tagging_roundtrip::{bucket, text};

/// `GET /<bucket>?lifecycle` — `GetBucketLifecycleConfiguration`.
async fn get_lifecycle(router: &MultiServiceRouter, bucket: &str) -> Answer {
    send(router, "GET", &format!("/{bucket}?lifecycle"), &[], "").await
}

/// `DELETE /<bucket>?lifecycle` — `DeleteBucketLifecycle`.
async fn delete_lifecycle(router: &MultiServiceRouter, bucket: &str) -> Answer {
    send(router, "DELETE", &format!("/{bucket}?lifecycle"), &[], "").await
}

/// The error an answer carries, as the pair a client branches on.
fn refusal(answer: &Answer) -> (String, String) {
    (answer.error_code(), answer.error_message())
}

/// The header the put names a minimum-object-size behaviour on.
const MINIMUM_OBJECT_SIZE_HEADER: &str = "x-amz-transition-default-minimum-object-size";

/// A rule that expires by day count, which every bucket kind serves — the rule the cases below
/// keep beside the one under test, so a refusal can be shown to leave the stored configuration
/// as it was.
const DAY_COUNT_RULE: &str =
    "<ID>kept</ID><Filter><Prefix>kept/</Prefix></Filter><Status>Enabled</Status>\
     <Expiration><Days>30</Days></Expiration>";

/// RULE: an element the published schema declares ONCE inside its container makes a document
/// that names it twice one that does not validate, and only a LIST member may be named again.
///
/// The rows differ along which container repeats a child and whether that child is a list
/// member: the single members of a `Filter`, of an `Expiration`, of a `Rule` and of a `Tag`
/// against the four flattened lists of the closure.
#[tokio::test]
async fn a_repeated_single_element_does_not_validate() {
    let router = router();
    let name = "lifecycle-cardinality";
    bucket(&router, name).await;

    // (case, the rule body, whether the document validates)
    let rows: [(&str, String, bool); 10] = [
        (
            "a Filter naming two Prefix elements",
            "<ID>r</ID><Filter><Prefix>a/</Prefix><Prefix>b/</Prefix></Filter>\
             <Status>Enabled</Status><Expiration><Days>1</Days></Expiration>"
                .to_string(),
            false,
        ),
        (
            "a Filter naming two Tag elements",
            "<ID>r</ID><Filter><Tag><Key>k1</Key><Value>v</Value></Tag>\
             <Tag><Key>k2</Key><Value>v</Value></Tag></Filter><Status>Enabled</Status>\
             <Expiration><Days>1</Days></Expiration>"
                .to_string(),
            false,
        ),
        (
            "an Expiration naming two Days elements",
            "<ID>r</ID><Filter><Prefix>a/</Prefix></Filter><Status>Enabled</Status>\
             <Expiration><Days>1</Days><Days>2</Days></Expiration>"
                .to_string(),
            false,
        ),
        (
            "a Rule naming two ID elements",
            "<ID>one</ID><ID>two</ID><Filter><Prefix>a/</Prefix></Filter>\
             <Status>Enabled</Status><Expiration><Days>1</Days></Expiration>"
                .to_string(),
            false,
        ),
        (
            "a Rule naming two Status elements",
            "<ID>r</ID><Filter><Prefix>a/</Prefix></Filter><Status>Enabled</Status>\
             <Status>Disabled</Status><Expiration><Days>1</Days></Expiration>"
                .to_string(),
            false,
        ),
        (
            "a Tag naming two Key elements",
            "<ID>r</ID><Filter><Tag><Key>k</Key><Key>k2</Key><Value>v</Value></Tag></Filter>\
             <Status>Enabled</Status><Expiration><Days>1</Days></Expiration>"
                .to_string(),
            false,
        ),
        (
            "an And naming two Tag elements, the list member",
            "<ID>r</ID><Filter><And><Prefix>a/</Prefix>\
             <Tag><Key>k1</Key><Value>v</Value></Tag>\
             <Tag><Key>k2</Key><Value>v</Value></Tag></And></Filter><Status>Enabled</Status>\
             <Expiration><Days>1</Days></Expiration>"
                .to_string(),
            true,
        ),
        (
            "a Rule naming two Transition elements, the list member",
            "<ID>r</ID><Filter><Prefix>a/</Prefix></Filter><Status>Enabled</Status>\
             <Transition><Days>30</Days><StorageClass>STANDARD_IA</StorageClass></Transition>\
             <Transition><Days>90</Days><StorageClass>GLACIER</StorageClass></Transition>"
                .to_string(),
            true,
        ),
        (
            "a Rule naming two NoncurrentVersionTransition elements, the list member",
            "<ID>r</ID><Filter><Prefix>a/</Prefix></Filter><Status>Enabled</Status>\
             <NoncurrentVersionTransition><NoncurrentDays>30</NoncurrentDays>\
             <StorageClass>STANDARD_IA</StorageClass></NoncurrentVersionTransition>\
             <NoncurrentVersionTransition><NoncurrentDays>90</NoncurrentDays>\
             <StorageClass>GLACIER</StorageClass></NoncurrentVersionTransition>"
                .to_string(),
            true,
        ),
        (
            "a Filter naming one Prefix",
            "<ID>r</ID><Filter><Prefix>a/</Prefix></Filter><Status>Enabled</Status>\
             <Expiration><Days>1</Days></Expiration>"
                .to_string(),
            true,
        ),
    ];

    for (case, body, validates) in rows {
        let answer = put_lifecycle(&router, name, &[], &configuration(&[rule(&body)])).await;
        match validates {
            true => assert_eq!(
                answer.status,
                200,
                "case {case:?}: the published schema admits this document, got {} {:?}",
                answer.status,
                refusal(&answer)
            ),
            false => assert_eq!(
                refusal(&answer),
                (
                    MALFORMED_XML_CODE.to_string(),
                    MALFORMED_XML_MESSAGE.to_string()
                ),
                "case {case:?}: a repeated single element does not validate, got {} {:?}",
                answer.status,
                refusal(&answer)
            ),
        }
    }
}

/// RULE: the `And` operator is a conjunction of DISTINCT predicates, so it carries at most one
/// `Prefix` — which S3 reports against the operator rather than as a document whose shape is
/// wrong.
///
/// The rows differ along how many prefixes the conjunction names and what else it conjoins
/// them with.
#[tokio::test]
async fn an_and_operator_carries_at_most_one_prefix() {
    let router = router();
    let name = "lifecycle-and-prefixes";
    bucket(&router, name).await;

    // (case, the And body, whether the conjunction is one S3 applies)
    let rows: [(&str, &str, bool); 4] = [
        (
            "two prefixes beside a tag",
            "<Prefix>a/</Prefix><Prefix>b/</Prefix>\
             <Tag><Key>k</Key><Value>v</Value></Tag>",
            false,
        ),
        (
            "two prefixes alone",
            "<Prefix>a/</Prefix><Prefix>b/</Prefix>",
            false,
        ),
        (
            "two prefixes beside an object-size bound",
            "<Prefix>a/</Prefix><Prefix>b/</Prefix><ObjectSizeGreaterThan>5</ObjectSizeGreaterThan>",
            false,
        ),
        (
            "one prefix beside a tag",
            "<Prefix>a/</Prefix><Tag><Key>k</Key><Value>v</Value></Tag>",
            true,
        ),
    ];

    for (case, and, applies) in rows {
        let body = format!(
            "<ID>r</ID><Filter><And>{and}</And></Filter><Status>Enabled</Status>\
             <Expiration><Days>1</Days></Expiration>"
        );
        let answer = put_lifecycle(&router, name, &[], &configuration(&[rule(&body)])).await;
        match applies {
            true => assert_eq!(
                answer.status,
                200,
                "case {case:?}: a conjunction of distinct predicates applies, got {} {:?}",
                answer.status,
                refusal(&answer)
            ),
            false => assert_eq!(
                refusal(&answer),
                (
                    INVALID_REQUEST_CODE.to_string(),
                    "An And operator may only contain one 'Prefix'.".to_string()
                ),
                "case {case:?}: an And carries at most one Prefix, got {} {:?}",
                answer.status,
                refusal(&answer)
            ),
        }
    }
}

/// RULE: `NewerNoncurrentVersions` retains between one and
/// [`MAX_NEWER_NONCURRENT_VERSIONS`] noncurrent versions, and a count outside that range is
/// refused with the sentence naming the ACTION that carried it.
///
/// The rows differ along the count (each published bound, one inside, and one past each end)
/// and along which of the two noncurrent-version actions states it.
#[tokio::test]
async fn newer_noncurrent_versions_is_bounded_by_its_published_range() {
    let router = router();
    let name = "lifecycle-newer-noncurrent";
    bucket(&router, name).await;

    let actions: [(&str, &str); 2] = [
        (
            "NoncurrentVersionExpiration",
            "<NoncurrentVersionExpiration><NoncurrentDays>10</NoncurrentDays>\
             <NewerNoncurrentVersions>{count}</NewerNoncurrentVersions>\
             </NoncurrentVersionExpiration>",
        ),
        (
            "NoncurrentVersionTransition",
            "<NoncurrentVersionTransition><NoncurrentDays>10</NoncurrentDays>\
             <StorageClass>GLACIER</StorageClass>\
             <NewerNoncurrentVersions>{count}</NewerNoncurrentVersions>\
             </NoncurrentVersionTransition>",
        ),
    ];
    // Each count, with whether the published range admits it.
    let counts: [(i32, bool); 5] = [
        (0, false),
        (1, true),
        (50, true),
        (MAX_NEWER_NONCURRENT_VERSIONS, true),
        (MAX_NEWER_NONCURRENT_VERSIONS + 1, false),
    ];

    for (action, template) in actions {
        for (count, inside) in counts {
            let case = format!("{action} retaining {count}");
            let body = format!(
                "<ID>r</ID><Filter><Prefix>p/</Prefix></Filter><Status>Enabled</Status>{}",
                template.replace("{count}", &count.to_string())
            );
            let answer = put_lifecycle(&router, name, &[], &configuration(&[rule(&body)])).await;
            match inside {
                true => assert_eq!(
                    answer.status,
                    200,
                    "case {case:?}: the published range admits it, got {} {:?}",
                    answer.status,
                    refusal(&answer)
                ),
                false => assert_eq!(
                    refusal(&answer),
                    (
                        "InvalidArgument".to_string(),
                        format!(
                            "'NewerNoncurrentVersions' for {action} action must be a positive \
                             integer and not exceed {MAX_NEWER_NONCURRENT_VERSIONS}"
                        )
                    ),
                    "case {case:?}: a count outside the range is refused against the action, \
                     got {} {:?}",
                    answer.status,
                    refusal(&answer)
                ),
            }
        }
    }
}

/// RULE: a rule written in the LEGACY form — one that identifies its objects with the
/// rule-level `Prefix` — cannot name a member the current version of the API introduced.
///
/// The rows differ along which action carries the member and along the form the rule is
/// written in, the current-version form being the one that serves it.
#[tokio::test]
async fn a_legacy_rule_cannot_name_a_current_version_member() {
    let router = router();
    let name = "lifecycle-rule-versions";
    bucket(&router, name).await;

    // (case, how the rule identifies its objects, the action, whether it is served)
    let rows: [(&str, &str, &str, bool); 4] = [
        (
            "a legacy Prefix rule expiring noncurrent versions by count",
            "<Prefix>p/</Prefix>",
            "<NoncurrentVersionExpiration><NewerNoncurrentVersions>2\
             </NewerNoncurrentVersions></NoncurrentVersionExpiration>",
            false,
        ),
        (
            "a legacy Prefix rule transitioning noncurrent versions by count",
            "<Prefix>p/</Prefix>",
            "<NoncurrentVersionTransition><NoncurrentDays>10</NoncurrentDays>\
             <StorageClass>GLACIER</StorageClass><NewerNoncurrentVersions>2\
             </NewerNoncurrentVersions></NoncurrentVersionTransition>",
            false,
        ),
        (
            "a Filter rule expiring noncurrent versions by count",
            "<Filter><Prefix>p/</Prefix></Filter>",
            "<NoncurrentVersionExpiration><NewerNoncurrentVersions>2\
             </NewerNoncurrentVersions></NoncurrentVersionExpiration>",
            true,
        ),
        (
            "a legacy Prefix rule expiring noncurrent versions by day count",
            "<Prefix>p/</Prefix>",
            "<NoncurrentVersionExpiration><NoncurrentDays>10</NoncurrentDays>\
             </NoncurrentVersionExpiration>",
            true,
        ),
    ];

    for (case, scope, action, served) in rows {
        let body = format!("<ID>r</ID>{scope}<Status>Enabled</Status>{action}");
        let answer = put_lifecycle(&router, name, &[], &configuration(&[rule(&body)])).await;
        match served {
            true => assert_eq!(
                answer.status,
                200,
                "case {case:?}: this form serves the member, got {} {:?}",
                answer.status,
                refusal(&answer)
            ),
            false => assert_eq!(
                refusal(&answer),
                (
                    INVALID_REQUEST_CODE.to_string(),
                    lifecycle_v2_only_element_message("NewerNoncurrentVersions")
                ),
                "case {case:?}: the legacy form does not serve the member, got {} {:?}",
                answer.status,
                refusal(&answer)
            ),
        }
    }
}

/// RULE: a key prefix is bounded where an object key is — at [`MAX_LIFECYCLE_PREFIX_BYTES`]
/// bytes — wherever the rule states it, and a put refused for one leaves the configuration the
/// bucket already carries exactly as it was.
///
/// The rows differ along where the prefix is stated (the legacy member, a filter's own, and the
/// one inside a conjunction) and along its length: the published bound, one byte past it, and a
/// prefix whose multi-byte characters reach the bound with fewer characters than bytes.
#[tokio::test]
async fn a_key_prefix_is_bounded_in_bytes_wherever_it_is_stated() {
    let router = router();
    let name = "lifecycle-prefix-bounds";
    bucket(&router, name).await;

    // The configuration the bucket carries before each refused put.
    let kept = configuration(&[rule(DAY_COUNT_RULE)]);
    let stored = put_lifecycle(&router, name, &[], &kept).await;
    assert_eq!(
        stored.status,
        200,
        "the prior configuration must be stored first, got {} {:?}",
        stored.status,
        refusal(&stored)
    );

    let at_bound = "a".repeat(MAX_LIFECYCLE_PREFIX_BYTES);
    let past_bound = "a".repeat(MAX_LIFECYCLE_PREFIX_BYTES + 1);
    // Two bytes per character: the bound is reached with half as many characters.
    let multi_byte = "é".repeat(MAX_LIFECYCLE_PREFIX_BYTES / 2);
    let multi_byte_past = format!("{multi_byte}é");

    // (case, the rule's scope, whether the prefix is within the bound)
    let rows: [(&str, String, bool); 6] = [
        (
            "a legacy Prefix at the bound",
            format!("<Prefix>{at_bound}</Prefix>"),
            true,
        ),
        (
            "a legacy Prefix one byte past the bound",
            format!("<Prefix>{past_bound}</Prefix>"),
            false,
        ),
        (
            "a Filter Prefix one byte past the bound",
            format!("<Filter><Prefix>{past_bound}</Prefix></Filter>"),
            false,
        ),
        (
            "an And Prefix one byte past the bound",
            format!(
                "<Filter><And><Prefix>{past_bound}</Prefix>\
                 <Tag><Key>k</Key><Value>v</Value></Tag></And></Filter>"
            ),
            false,
        ),
        (
            "a multi-byte Filter Prefix at the bound",
            format!("<Filter><Prefix>{multi_byte}</Prefix></Filter>"),
            true,
        ),
        (
            "a multi-byte Filter Prefix past the bound",
            format!("<Filter><Prefix>{multi_byte_past}</Prefix></Filter>"),
            false,
        ),
    ];

    for (case, scope, within) in rows {
        let body = format!(
            "<ID>under-test</ID>{scope}<Status>Enabled</Status>\
             <Expiration><Days>1</Days></Expiration>"
        );
        let answer = put_lifecycle(&router, name, &[], &configuration(&[rule(&body)])).await;
        if within {
            assert_eq!(
                answer.status,
                200,
                "case {case:?}: a prefix within the bound is stored, got {} {:?}",
                answer.status,
                refusal(&answer)
            );
            // Put the prior configuration back, so the next refusal is judged against it.
            put_lifecycle(&router, name, &[], &kept).await;
            continue;
        }
        assert_eq!(
            refusal(&answer),
            (
                INVALID_REQUEST_CODE.to_string(),
                format!("The maximum size of a prefix is {MAX_LIFECYCLE_PREFIX_BYTES}")
            ),
            "case {case:?}: a prefix past the bound is refused, got {} {:?}",
            answer.status,
            refusal(&answer)
        );
        let read = get_lifecycle(&router, name).await;
        assert!(
            text(&read).contains("<ID>kept</ID>") && !text(&read).contains("<ID>under-test</ID>"),
            "case {case:?}: the refused put must leave the stored rules as they were, got {:?}",
            text(&read)
        );
    }
}

/// One row of the expiration-form table: the case, the rule body, and the refusal expected —
/// `None` for a configuration S3 stores.
type ExpirationFormRow = (&'static str, &'static str, Option<(&'static str, &'static str)>);

/// One row of the noncurrent-day table: the case, the action, the day count, and the refusal
/// expected — `None` for a count S3 stores.
type NoncurrentDayRow = (
    &'static str,
    &'static str,
    i32,
    Option<(&'static str, &'static str)>,
);

/// RULE: an `Expiration` states the expiration "in the form of date, days and, whether the
/// object has a delete marker" (`LifecycleRule$Expiration`), so a container stating none of the
/// three makes a document that does not validate — where a rule carrying no action AT ALL is
/// refused for the action it does not carry.
#[tokio::test]
async fn an_expiration_states_one_of_the_three_forms() {
    let router = router();
    let name = "lifecycle-expiration-forms";
    bucket(&router, name).await;

    // (case, the rule body, the refusal expected — None for a configuration S3 stores)
    let rows: [ExpirationFormRow; 5] = [
        (
            "an Expiration naming nothing",
            "<ID>r</ID><Filter><Prefix>p/</Prefix></Filter><Status>Enabled</Status>\
             <Expiration></Expiration>",
            Some((MALFORMED_XML_CODE, MALFORMED_XML_MESSAGE)),
        ),
        (
            "an Expiration left self-closing",
            "<ID>r</ID><Filter><Prefix>p/</Prefix></Filter><Status>Enabled</Status>\
             <Expiration/>",
            Some((MALFORMED_XML_CODE, MALFORMED_XML_MESSAGE)),
        ),
        (
            "a rule carrying no action at all",
            "<ID>r</ID><Filter><Prefix>p/</Prefix></Filter><Status>Enabled</Status>",
            Some((
                INVALID_REQUEST_CODE,
                "At least one action needs to be specified in a rule",
            )),
        ),
        (
            "an Expiration naming Days",
            "<ID>r</ID><Filter><Prefix>p/</Prefix></Filter><Status>Enabled</Status>\
             <Expiration><Days>1</Days></Expiration>",
            None,
        ),
        (
            "an Expiration naming ExpiredObjectDeleteMarker",
            "<ID>r</ID><Filter><Prefix>p/</Prefix></Filter><Status>Enabled</Status>\
             <Expiration><ExpiredObjectDeleteMarker>true</ExpiredObjectDeleteMarker>\
             </Expiration>",
            None,
        ),
    ];

    for (case, body, expected) in rows {
        let answer = put_lifecycle(&router, name, &[], &configuration(&[rule(body)])).await;
        match expected {
            None => assert_eq!(
                answer.status,
                200,
                "case {case:?}: an expiration naming one form is stored, got {} {:?}",
                answer.status,
                refusal(&answer)
            ),
            Some((code, message)) => assert_eq!(
                refusal(&answer),
                (code.to_string(), message.to_string()),
                "case {case:?}: got {} {:?}",
                answer.status,
                refusal(&answer)
            ),
        }
    }
}

/// RULE: `NoncurrentVersionTransition$NoncurrentDays` publishes no floor, so a transition of a
/// version that became noncurrent today is a configuration S3 stores — where
/// `NoncurrentVersionExpiration$NoncurrentDays` publishes one ("the value must be a non-zero
/// positive integer").
///
/// The rows differ along the day count (zero, one, and a count below zero) and along which of
/// the two actions states it.
#[tokio::test]
async fn only_the_noncurrent_expiration_publishes_a_day_floor() {
    let router = router();
    let name = "lifecycle-noncurrent-days";
    bucket(&router, name).await;

    // (case, the action, the day count, the refusal expected — None for one S3 stores)
    let rows: [NoncurrentDayRow; 5] = [
        (
            "a noncurrent transition after no days",
            "NoncurrentVersionTransition",
            0,
            None,
        ),
        (
            "a noncurrent transition after one day",
            "NoncurrentVersionTransition",
            1,
            None,
        ),
        (
            "a noncurrent transition after a negative count",
            "NoncurrentVersionTransition",
            -1,
            Some((
                "InvalidArgument",
                "'NoncurrentDays' in NoncurrentVersionTransition action must be nonnegative",
            )),
        ),
        (
            "a noncurrent expiration after no days",
            "NoncurrentVersionExpiration",
            0,
            Some((
                "InvalidArgument",
                "'NoncurrentDays' for NoncurrentVersionExpiration action must be a positive \
                 integer",
            )),
        ),
        (
            "a noncurrent expiration after one day",
            "NoncurrentVersionExpiration",
            1,
            None,
        ),
    ];

    for (case, action, days, expected) in rows {
        let inner = match action {
            "NoncurrentVersionTransition" => format!(
                "<NoncurrentVersionTransition><NoncurrentDays>{days}</NoncurrentDays>\
                 <StorageClass>GLACIER</StorageClass></NoncurrentVersionTransition>"
            ),
            _ => format!(
                "<NoncurrentVersionExpiration><NoncurrentDays>{days}</NoncurrentDays>\
                 </NoncurrentVersionExpiration>"
            ),
        };
        let body =
            format!("<ID>r</ID><Filter><Prefix>p/</Prefix></Filter><Status>Enabled</Status>{inner}");
        let answer = put_lifecycle(&router, name, &[], &configuration(&[rule(&body)])).await;
        match expected {
            None => {
                assert_eq!(
                    answer.status,
                    200,
                    "case {case:?}: this count is one S3 stores, got {} {:?}",
                    answer.status,
                    refusal(&answer)
                );
                // Read back through the implemented reader, so the stored count is the one the
                // put carried rather than one reported.
                let read = get_lifecycle(&router, name).await;
                assert!(
                    text(&read).contains(&format!("<NoncurrentDays>{days}</NoncurrentDays>")),
                    "case {case:?}: the stored rule must carry the day count the put named, \
                     got {:?}",
                    text(&read)
                );
            }
            Some((code, message)) => assert_eq!(
                refusal(&answer),
                (code.to_string(), message.to_string()),
                "case {case:?}: got {} {:?}",
                answer.status,
                refusal(&answer)
            ),
        }
    }
}

/// RULE: `AbortIncompleteMultipartUpload` and `ExpiredObjectDeleteMarker` act on something a
/// tag or an object-size predicate cannot describe — an upload still in progress carries no
/// object tags and has no object size, and a delete marker carries neither — so a rule whose
/// filter names one of those predicates cannot carry either action.
///
/// The rows differ along which action the rule carries, which predicate its filter names and
/// where (the filter's own `Tag`, a tag inside its `And`, each object-size bound directly and
/// inside the `And`), against a filter naming only a prefix, which scopes either action.
#[tokio::test]
async fn neither_unscopable_action_can_be_scoped_by_a_tag_or_a_size() {
    let router = router();
    let name = "lifecycle-unscopable-actions";
    bucket(&router, name).await;

    // (the case, the filter body, the predicate the refusal names — None for a filter whose
    // predicate can scope either action)
    let filters: [(&str, &str, Option<&str>); 6] = [
        (
            "a tag predicate",
            "<Tag><Key>k</Key><Value>v</Value></Tag>",
            Some("Tags"),
        ),
        (
            "a tag inside a conjunction",
            "<And><Prefix>p/</Prefix><Tag><Key>k</Key><Value>v</Value></Tag></And>",
            Some("Tags"),
        ),
        (
            "a minimum object size",
            "<ObjectSizeGreaterThan>1024</ObjectSizeGreaterThan>",
            Some("ObjectSizeGreaterThan or ObjectSizeLessThan"),
        ),
        (
            "a maximum object size",
            "<ObjectSizeLessThan>1024</ObjectSizeLessThan>",
            Some("ObjectSizeGreaterThan or ObjectSizeLessThan"),
        ),
        (
            "an object size inside a conjunction",
            "<And><Prefix>p/</Prefix><ObjectSizeGreaterThan>1024</ObjectSizeGreaterThan></And>",
            Some("ObjectSizeGreaterThan or ObjectSizeLessThan"),
        ),
        ("a prefix alone", "<Prefix>p/</Prefix>", None),
    ];
    // The two actions, each with the member that states it.
    let actions: [(&str, &str); 2] = [
        (
            "AbortIncompleteMultipartUpload",
            "<AbortIncompleteMultipartUpload><DaysAfterInitiation>7\
             </DaysAfterInitiation></AbortIncompleteMultipartUpload>",
        ),
        (
            "ExpiredObjectDeleteMarker",
            "<Expiration><ExpiredObjectDeleteMarker>true</ExpiredObjectDeleteMarker>\
             </Expiration>",
        ),
    ];

    for (action, member) in actions {
        for (scope, filter, predicate) in filters {
            let case = format!("{action} scoped by {scope}");
            let body =
                format!("<ID>r</ID><Filter>{filter}</Filter><Status>Enabled</Status>{member}");
            let answer = put_lifecycle(&router, name, &[], &configuration(&[rule(&body)])).await;
            match predicate {
                None => assert_eq!(
                    answer.status,
                    200,
                    "case {case:?}: a prefix scopes either action, got {} {:?}",
                    answer.status,
                    refusal(&answer)
                ),
                Some(predicate) => assert_eq!(
                    refusal(&answer),
                    (
                        INVALID_REQUEST_CODE.to_string(),
                        format!("{action} cannot be specified with {predicate}.")
                    ),
                    "case {case:?}: the action cannot be scoped that way, got {} {:?}",
                    answer.status,
                    refusal(&answer)
                ),
            }
        }
    }
}

/// RULE: a rule `ID` is an identifier as the document SPELLS it, so two identifiers differing
/// only in case — or only in the whitespace at either end, which the codec would otherwise trim
/// away — are two rules and both are stored.
///
/// The rows differ along how the two identifiers differ: the case of one letter, the case of
/// every letter, a mixed spelling, the whitespace one ends with and the whitespace the other
/// begins with, and (the other half of the rule) two spelled identically, which is one
/// identifier used twice.
#[tokio::test]
async fn rule_identifiers_are_distinguished_by_their_spelling() {
    let router = router();
    let name = "lifecycle-rule-ids";
    bucket(&router, name).await;

    // (case, the first id, the second id, whether they are two identifiers)
    let rows: [(&str, &str, &str, bool); 6] = [
        ("one letter cased differently", "r1", "R1", true),
        ("every letter cased differently", "rule", "RULE", true),
        ("a mixed spelling", "Archive", "archive", true),
        ("one ending in a space", "spaced", "spaced ", true),
        ("one beginning with a space", "lead", " lead", true),
        ("the same spelling twice", "r1", "r1", false),
    ];

    for (case, first, second, distinct) in rows {
        let rules = [first, second]
            .iter()
            .enumerate()
            .map(|(index, id)| {
                rule(&format!(
                    "<ID>{id}</ID><Filter><Prefix>p{index}/</Prefix></Filter>\
                     <Status>Enabled</Status><Expiration><Days>{}</Days></Expiration>",
                    index + 1
                ))
            })
            .collect::<Vec<String>>();
        let answer = put_lifecycle(&router, name, &[], &configuration(&rules)).await;
        match distinct {
            true => {
                assert_eq!(
                    answer.status,
                    200,
                    "case {case:?}: two spellings are two identifiers, got {} {:?}",
                    answer.status,
                    refusal(&answer)
                );
                let read = get_lifecycle(&router, name).await;
                let ids = read.elements("ID");
                assert_eq!(
                    ids,
                    vec![first.to_string(), second.to_string()],
                    "case {case:?}: both rules must be stored under the identifier they \
                     carried, got {ids:?}"
                );
            }
            false => assert_eq!(
                refusal(&answer),
                (
                    "InvalidArgument".to_string(),
                    "Rule ID must be unique. Found same ID for more than one rule".to_string()
                ),
                "case {case:?}: one identifier used twice is refused, got {} {:?}",
                answer.status,
                refusal(&answer)
            ),
        }
    }
}

/// RULE, the other documents it reaches: an `ID` is the identifier the document SPELLS in
/// every request document of this service that carries one — a replication rule's as much as a
/// lifecycle rule's — so two that differ only in the whitespace at an end are two rules and
/// both are stored.
///
/// The rows differ along which end carries the whitespace; the lifecycle half of the same rule
/// is the table above.
#[tokio::test]
async fn a_replication_rule_identifier_keeps_the_whitespace_it_was_spelled_with() {
    let router = router();
    let name = "lifecycle-replication-ids";
    // A replication configuration applies to a versioning-enabled bucket whose destinations
    // exist, stood up through the one place this crate's replication suites stand them up.
    super::bucket_replication::versioned_bucket(&router, name).await;
    super::bucket_replication::replication_destinations(&router).await;

    // (case, the first id, the second id)
    let rows: [(&str, &str, &str); 3] = [
        ("one ending in a space", "replicate", "replicate "),
        ("one beginning with a space", "archive", " archive"),
        ("one ending in a tab", "logs", "logs\t"),
    ];
    for (case, first, second) in rows {
        let rules: String = [first, second]
            .iter()
            .enumerate()
            .map(|(index, id)| {
                format!(
                    "<Rule><ID>{id}</ID><Priority>{}</Priority>\
                     <Filter><Prefix>p{index}/</Prefix></Filter><Status>Enabled</Status>\
                     <DeleteMarkerReplication><Status>Disabled</Status>\
                     </DeleteMarkerReplication>\
                     <Destination><Bucket>arn:aws:s3:::replication-destination</Bucket>\
                     </Destination></Rule>",
                    index + 1
                )
            })
            .collect();
        let payload = format!(
            "<ReplicationConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
             <Role>arn:aws:iam::000000000000:role/s3-replication-role</Role>{rules}\
             </ReplicationConfiguration>"
        );
        let answer = send(
            &router,
            "PUT",
            &format!("/{name}?replication"),
            &[],
            &payload,
        )
        .await;
        assert_eq!(
            answer.status,
            200,
            "case {case:?}: two spellings are two identifiers, got {} {:?}",
            answer.status,
            refusal(&answer)
        );
        let read = send(&router, "GET", &format!("/{name}?replication"), &[], "").await;
        let ids = read.elements("ID");
        assert_eq!(
            ids,
            vec![first.to_string(), second.to_string()],
            "case {case:?}: both rules must be stored under the identifier they carried, \
             got {ids:?}"
        );
    }
}

/// RULE: `x-amz-transition-default-minimum-object-size` names one of the two BEHAVIOURS its
/// member publishes, matched however a client cases it, and a value naming neither is refused.
///
/// The rows differ along the behaviour named and the case it is spelled in; every accepted
/// spelling is applied as the behaviour the model spells, which is what the put reports and a
/// later read reports.
#[tokio::test]
async fn the_minimum_object_size_header_names_a_behaviour_in_any_case() {
    let router = router();
    let name = "lifecycle-minimum-object-size";
    bucket(&router, name).await;

    let mut rows: Vec<(String, String, Option<&str>)> = Vec::new();
    // The model's own value set, so a value it gains cannot drift from this table
    // (`smithy_query(query="shape",shape="TransitionDefaultMinimumObjectSize")`).
    for behaviour in TRANSITION_DEFAULT_MINIMUM_OBJECT_SIZE_VALUES {
        rows.push((
            format!("{behaviour} as the model spells it"),
            (*behaviour).to_string(),
            Some(behaviour),
        ));
        rows.push((
            format!("{behaviour} upper-cased"),
            behaviour.to_uppercase(),
            Some(behaviour),
        ));
        rows.push((
            format!("{behaviour} lower-cased"),
            behaviour.to_lowercase(),
            Some(behaviour),
        ));
    }
    rows.push((
        "a size no behaviour names".to_string(),
        "all_storage_classes_256K".to_string(),
        None,
    ));
    rows.push((
        "a word that is no behaviour".to_string(),
        "whatever".to_string(),
        None,
    ));

    for (case, sent, applied) in rows {
        let answer = put_lifecycle(
            &router,
            name,
            &[(MINIMUM_OBJECT_SIZE_HEADER, sent.as_str())],
            &configuration(&[rule(DAY_COUNT_RULE)]),
        )
        .await;
        match applied {
            Some(behaviour) => {
                assert_eq!(
                    answer.header(MINIMUM_OBJECT_SIZE_HEADER).as_deref(),
                    Some(behaviour),
                    "case {case:?}: the applied behaviour is the one the model spells, got {:?}",
                    answer.header(MINIMUM_OBJECT_SIZE_HEADER)
                );
                let read = get_lifecycle(&router, name).await;
                assert_eq!(
                    read.header(MINIMUM_OBJECT_SIZE_HEADER).as_deref(),
                    Some(behaviour),
                    "case {case:?}: a later read reports the behaviour the put applied, got {:?}",
                    read.header(MINIMUM_OBJECT_SIZE_HEADER)
                );
            }
            None => assert_eq!(
                refusal(&answer),
                (
                    INVALID_REQUEST_CODE.to_string(),
                    format!("Invalid TransitionDefaultMinimumObjectSize found: {sent}")
                ),
                "case {case:?}: a value naming no behaviour is refused, got {} {:?}",
                answer.status,
                refusal(&answer)
            ),
        }
    }

    // The behaviour a put naming none applies, which is the one that member's documentation
    // states is the default.
    let silent = put_lifecycle(&router, name, &[], &configuration(&[rule(DAY_COUNT_RULE)])).await;
    assert_eq!(
        silent.header(MINIMUM_OBJECT_SIZE_HEADER).as_deref(),
        Some(DEFAULT_TRANSITION_MINIMUM_OBJECT_SIZE),
        "a put naming no behaviour applies the default one, got {:?}",
        silent.header(MINIMUM_OBJECT_SIZE_HEADER)
    );
}

/// RULE: a DIRECTORY bucket's lifecycle serves expiring objects by day count and cancelling
/// incomplete multipart uploads, and nothing else — a configuration naming a member that kind
/// of bucket does not have is refused for the feature it asks for, and the bucket keeps the
/// configuration it had.
///
/// The rows differ along which unsupported member the configuration names: both transition
/// forms, both versioned-expiry forms, a tag filter, and an expiration measured from a date.
#[tokio::test]
async fn a_directory_bucket_lifecycle_serves_expiry_and_upload_cancellation() {
    let router = router();
    let name = "dirlifecycle--use1-az4--x-s3";
    directory_bucket(&router, name, "use1-az4").await;

    // What such a bucket DOES serve, in one call carrying both actions and two rules.
    let served = configuration(&[
        rule(
            "<ID>expire</ID><Filter><Prefix>logs/</Prefix></Filter><Status>Enabled</Status>\
             <Expiration><Days>7</Days></Expiration>",
        ),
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
        "a directory bucket serves expiry and upload cancellation, got {} {:?}",
        stored.status,
        refusal(&stored)
    );
    let read = get_lifecycle(&router, name).await;
    for fragment in [
        "<ID>expire</ID>",
        "<Days>7</Days>",
        "<ID>cancel</ID>",
        "<DaysAfterInitiation>3</DaysAfterInitiation>",
    ] {
        assert!(
            text(&read).contains(fragment),
            "the stored configuration must report {fragment:?}, got {:?}",
            text(&read)
        );
    }
    // Such a configuration carries no minimum-object-size behaviour at all, so neither the put
    // nor the read reports one: the member "applies to general purpose buckets only".
    for (call, answer) in [("the put", &stored), ("the read", &read)] {
        assert_eq!(
            answer.header(MINIMUM_OBJECT_SIZE_HEADER),
            None,
            "{call} of a directory bucket's lifecycle reports no minimum-object-size \
             behaviour, got {:?}",
            answer.header(MINIMUM_OBJECT_SIZE_HEADER)
        );
    }

    // (case, the rule body, the sentence the refusal states)
    let rows: [(&str, &str, &str); 6] = [
        (
            "a transition",
            "<ID>r</ID><Filter><Prefix>p/</Prefix></Filter><Status>Enabled</Status>\
             <Transition><Days>30</Days><StorageClass>GLACIER</StorageClass></Transition>",
            "Transition rules are not supported in S3 Express lifecycle configurations.",
        ),
        (
            "a noncurrent-version transition",
            "<ID>r</ID><Filter><Prefix>p/</Prefix></Filter><Status>Enabled</Status>\
             <NoncurrentVersionTransition><NoncurrentDays>30</NoncurrentDays>\
             <StorageClass>GLACIER</StorageClass></NoncurrentVersionTransition>",
            "Transition rules are not supported in S3 Express lifecycle configurations.",
        ),
        (
            "a noncurrent-version expiration",
            "<ID>r</ID><Filter><Prefix>p/</Prefix></Filter><Status>Enabled</Status>\
             <NoncurrentVersionExpiration><NoncurrentDays>30</NoncurrentDays>\
             </NoncurrentVersionExpiration>",
            "Noncurrent version expiration is not supported in S3 Express lifecycle \
             configurations.",
        ),
        (
            "an expiry of delete markers",
            "<ID>r</ID><Filter><Prefix>p/</Prefix></Filter><Status>Enabled</Status>\
             <Expiration><ExpiredObjectDeleteMarker>true</ExpiredObjectDeleteMarker>\
             </Expiration>",
            "ExpiredObjectDeleteMarker is not supported in S3 Express lifecycle \
             configurations.",
        ),
        (
            "a tag filter",
            "<ID>r</ID><Filter><Tag><Key>k</Key><Value>v</Value></Tag></Filter>\
             <Status>Enabled</Status><Expiration><Days>7</Days></Expiration>",
            "Tag filters are not supported in S3 Express lifecycle configurations.",
        ),
        (
            "an expiration measured from a date",
            "<ID>r</ID><Filter><Prefix>p/</Prefix></Filter><Status>Enabled</Status>\
             <Expiration><Date>2030-01-01T00:00:00Z</Date></Expiration>",
            "Date based expiration is not supported in S3 Express lifecycle configurations.",
        ),
    ];

    for (case, body, message) in rows {
        let answer = put_lifecycle(&router, name, &[], &configuration(&[rule(body)])).await;
        assert_eq!(
            refusal(&answer),
            (NOT_IMPLEMENTED_CODE.to_string(), message.to_string()),
            "case {case:?}: a directory bucket does not serve this, got {} {:?}",
            answer.status,
            refusal(&answer)
        );
        let kept = get_lifecycle(&router, name).await;
        assert!(
            text(&kept).contains("<ID>expire</ID>"),
            "case {case:?}: the refused put must leave the stored configuration as it was, \
             got {:?}",
            text(&kept)
        );
    }

    // The minimum-object-size behaviour arrives on a HEADER, which such a bucket's endpoint
    // implements nothing for, so the refusal names the header class.
    let header = put_lifecycle(
        &router,
        name,
        &[(MINIMUM_OBJECT_SIZE_HEADER, "varies_by_storage_class")],
        &served,
    )
    .await;
    assert_eq!(
        refusal(&header),
        (
            NOT_IMPLEMENTED_CODE.to_string(),
            NOT_IMPLEMENTED_HEADER_MESSAGE.to_string()
        ),
        "the minimum-object-size header is not implemented for a directory bucket, got {} {:?}",
        header.status,
        refusal(&header)
    );

    // And the read of a configuration the bucket no longer carries answers in the wording this
    // kind of bucket's endpoint publishes.
    let deleted = delete_lifecycle(&router, name).await;
    assert_eq!(
        deleted.status,
        204,
        "the delete must remove the configuration, got {} {:?}",
        deleted.status,
        refusal(&deleted)
    );
    let gone = get_lifecycle(&router, name).await;
    assert_eq!(
        refusal(&gone),
        (
            NO_SUCH_LIFECYCLE_CONFIGURATION_CODE.to_string(),
            "The bucket lifecycle configuration does not exist".to_string()
        ),
        "the read of a removed configuration answers this bucket kind's own sentence, got {} \
         {:?}",
        gone.status,
        refusal(&gone)
    );
}
