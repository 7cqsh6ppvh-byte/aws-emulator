// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the rules an ACL is judged by, and for the ONE answer each broken rule
//! earns — whichever operation the ACL arrived at, and whichever form it arrived in.
//!
//! RULE: every ACL this service holds is judged by the same published rules, and a broken one
//! is answered with the code S3's error-responses list publishes for it, that code's own FIXED
//! sentence, and the HTTP status of the same entry — nothing of the request interpolated into
//! the sentence, what the request named carried instead in the `<ArgumentName>` /
//! `<ArgumentValue>` pair the `InvalidArgument` document names a refused argument by:
//!
//! * an ACL of at most `MAX_ACL_GRANTS` grants, a `Permission` of the set `Permission`
//!   publishes, a grantee whose `Type` agrees with the member that type is named by, and an
//!   `AccessControlPolicy` document naming its `Owner` — each of them an ACL that does not
//!   validate against the schema the API publishes for one, so `MalformedACLError` (HTTP 400)
//!   under that code's published sentence, and the ACL the resource already carried is kept;
//! * a `Group` grantee naming one of the three predefined group URIs, and a `CanonicalUser`
//!   grantee naming an id of the published canonical-user-id form (`CANONICAL_USER_ID_DIGITS`
//!   hexadecimal digits) — the grantee's own identity, which is the argument that is not
//!   valid, so `InvalidArgument` (HTTP 400) under the sentence S3 words for that kind of
//!   value, naming the grantee in the argument pair.
//!
//! The rows of each table differ along what the rule generalises over: the rule broken, the
//! operation the ACL is judged by (a bucket's ACL, an object's, the ACL a create names, the one
//! an object write names, and a logging status's target grants), the FORM the ACL arrives in (a
//! document, the `x-amz-grant-*` headers) and, for the two identity rules, the value itself —
//! its length, its characters and its spelling.
//!
//! Every assertion drives a real HTTP request through the router (the harness the
//! bucket-lifecycle suite owns), so what is pinned is the wire behaviour rather than any
//! handler's internals.

use service_com_amazonaws_s3_amazons3::state::{
    canonical_user_id, ALL_USERS_GROUP_URI, CANONICAL_USER_ID_ARGUMENT, CANONICAL_USER_ID_DIGITS,
    GRANTEE_CANONICAL_USER, GRANTEE_GROUP, GROUP_URI_ARGUMENT, INVALID_ARGUMENT_CODE,
    INVALID_GRANTEE_ID_MESSAGE, INVALID_GROUP_URI_MESSAGE, LOG_DELIVERY_GROUP_URI,
    MALFORMED_ACL_CODE, MALFORMED_ACL_MESSAGE, MAX_ACL_GRANTS, PERMISSION_READ,
    PREDEFINED_GROUP_URIS,
};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_acl::{
    access_control_policy, group_grant, put_acl, reported_grants, user_grant, GrantXml,
    ReportedGrant,
};
use super::bucket_lifecycle::{create_bucket, router, send, Answer};
use super::bucket_ownership_controls::put_ownership_controls;
use super::bucket_public_access_block::allow_public_access;
use super::object_acl::{get_object_acl, put_object_acl};
use super::object_and_tagging_roundtrip::put_object;

/// The XML namespace botocore puts on an S3 request payload.
const XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The key every object in this suite is written under: an ACL is about who may reach an
/// object, not about what is in it, so one object serves every row.
const KEY: &str = "acl-subject.bin";

/// The grant every resource in this suite already carries, so each refusal below is asserted to
/// leave an ACL in place rather than to leave nothing behind: the log delivery group's `WRITE`,
/// which reaches nobody public.
const STORED_GRANT: (&str, &str) = (LOG_DELIVERY_GROUP_URI, "WRITE");

/// The `x-amz-grant-*` header a grantee is named in when the ACL arrives in the headers rather
/// than in a document, and the one `Permission` it stands for.
const GRANT_HEADER: &str = "x-amz-grant-read";

/// A bucket whose ACLs affect permissions, holding one object, with the ACL of both set to
/// [`STORED_GRANT`].
///
/// A bucket is created with the Object Ownership setting that DISABLES ACLs, and with all four
/// Block Public Access switches on, so an ACL write on a fresh bucket is answered about one of
/// those postures rather than about the ACL itself; both are lifted here, exactly as the ACL
/// suites beside this one lift them.
async fn acl_bucket(router: &MultiServiceRouter, bucket: &str) {
    let created = create_bucket(router, bucket, None, None).await;
    assert_eq!(
        created.status,
        200,
        "the bucket {bucket:?} must be created first, got {} with body {:?}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    let enabled = put_ownership_controls(router, bucket, &["ObjectWriter"]).await;
    assert_eq!(
        enabled.status,
        200,
        "the bucket {bucket:?} must take the ownership setting that enables ACLs, got {} with \
         body {:?}",
        enabled.status,
        String::from_utf8_lossy(&enabled.body)
    );
    allow_public_access(router, bucket).await;

    let stored = put_object(router, bucket, KEY, b"acl-subject", &[]).await;
    assert_eq!(
        stored.status,
        200,
        "the object must be stored first, got {} with body {:?}",
        stored.status,
        String::from_utf8_lossy(&stored.body)
    );

    let grant = format!("uri={}", STORED_GRANT.0);
    let on_bucket = put_acl(router, bucket, &[("x-amz-grant-write", &grant)], "").await;
    assert_eq!(
        on_bucket.status,
        200,
        "the bucket's baseline ACL must be stored, got {} with body {:?}",
        on_bucket.status,
        String::from_utf8_lossy(&on_bucket.body)
    );
    let on_object =
        put_object_acl(router, bucket, KEY, "", &[("x-amz-grant-write", &grant)], "").await;
    assert_eq!(
        on_object.status,
        200,
        "the object's baseline ACL must be stored, got {} with body {:?}",
        on_object.status,
        String::from_utf8_lossy(&on_object.body)
    );
}

/// The ACL [`acl_bucket`] leaves on both resources, as a reader reports it.
fn baseline() -> Vec<ReportedGrant> {
    vec![group_grant(STORED_GRANT.0, STORED_GRANT.1)]
}

/// `GET /<bucket>?acl` — `GetBucketAcl`.
async fn get_acl(router: &MultiServiceRouter, bucket: &str) -> Answer {
    send(router, "GET", &format!("/{bucket}?acl"), &[], "").await
}

/// The `BucketLoggingStatus` payload delivering `bucket`'s logs to itself under one target
/// grant of `permission` to the grantee `named_by` names.
fn logging_payload(bucket: &str, grantee_type: &str, named_by: (&str, &str), permission: &str) -> String {
    let (element, value) = named_by;
    format!(
        "<BucketLoggingStatus xmlns=\"{XMLNS}\"><LoggingEnabled>\
         <TargetBucket>{bucket}</TargetBucket>\
         <TargetGrants><Grant>\
         <Grantee xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" \
         xsi:type=\"{grantee_type}\"><{element}>{value}</{element}></Grantee>\
         <Permission>{permission}</Permission>\
         </Grant></TargetGrants>\
         <TargetPrefix>logs/</TargetPrefix>\
         </LoggingEnabled></BucketLoggingStatus>"
    )
}

/// What a refused ACL must be answered with: the status, the code and the sentence of one entry
/// of S3's error-responses list, and the argument pair naming the grantee for the entries whose
/// document carries one.
struct Expected {
    status: u16,
    code: &'static str,
    message: &'static str,
    argument: Option<(&'static str, String)>,
}

/// The `MalformedACLError` answer — an ACL that does not validate against the published schema,
/// whichever of that schema's rules the document broke, so the sentence is that code's own and
/// no part of the request travels in the document.
fn malformed_acl() -> Expected {
    Expected {
        status: 400,
        code: MALFORMED_ACL_CODE,
        message: MALFORMED_ACL_MESSAGE,
        argument: None,
    }
}

/// The `InvalidArgument` answer for a `Group` grantee naming `uri`, which is no predefined
/// group: the fixed sentence for that kind of value, with the URI as sent in the argument pair.
fn invalid_group_uri(uri: &str) -> Expected {
    Expected {
        status: 400,
        code: INVALID_ARGUMENT_CODE,
        message: INVALID_GROUP_URI_MESSAGE,
        argument: Some((GROUP_URI_ARGUMENT, uri.to_string())),
    }
}

/// The `InvalidArgument` answer for a `CanonicalUser` grantee naming `id`, which is no canonical
/// user id, read the way [`invalid_group_uri`] is.
fn invalid_grantee_id(id: &str) -> Expected {
    Expected {
        status: 400,
        code: INVALID_ARGUMENT_CODE,
        message: INVALID_GRANTEE_ID_MESSAGE,
        argument: Some((CANONICAL_USER_ID_ARGUMENT, id.to_string())),
    }
}

/// Assert `answer` is the refusal `expected` states, naming `case` and the answer in every
/// failure.
fn assert_refused(case: &str, answer: &Answer, expected: &Expected) {
    assert_eq!(
        answer.status, expected.status,
        "case {case:?}: expected HTTP {}, got {} with body {:?}",
        expected.status,
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );
    assert_eq!(
        answer.error_code(),
        expected.code,
        "case {case:?}: expected the code S3 publishes for this rule, got {:?}",
        answer.error_code()
    );
    assert_eq!(
        answer.error_message(),
        expected.message,
        "case {case:?}: expected that code's published sentence, got {:?}",
        answer.error_message()
    );
    match expected.argument.as_ref() {
        Some((name, value)) => {
            assert_eq!(
                answer.element("ArgumentName").as_deref(),
                Some(*name),
                "case {case:?}: the refusal must name the refused argument, got {:?}",
                answer.element("ArgumentName")
            );
            assert_eq!(
                answer.element("ArgumentValue").as_deref(),
                Some(value.as_str()),
                "case {case:?}: the refusal must echo the value as sent, got {:?}",
                answer.element("ArgumentValue")
            );
        }
        None => assert_eq!(
            answer.element("ArgumentName"),
            None,
            "case {case:?}: this class names no argument, got {:?}",
            answer.element("ArgumentName")
        ),
    }
}

#[tokio::test]
async fn every_broken_acl_rule_is_answered_alike_by_the_bucket_and_the_object_acl() {
    let router = router();
    let bucket = "acl-rules-both";
    acl_bucket(&router, bucket).await;

    let owner = canonical_user_id();
    // One grant past the ceiling, which is judged on the list rather than on any one grant.
    let too_many: Vec<GrantXml<'_>> = std::iter::repeat_n(
        GrantXml::group(LOG_DELIVERY_GROUP_URI, PERMISSION_READ),
        MAX_ACL_GRANTS + 1,
    )
    .collect();
    // A URI one character short of a predefined group's, and an id that is no canonical user
    // id at all: values the published sets do not hold.
    let unknown_group = format!("{ALL_USERS_GROUP_URI}Group");
    let malformed_id = "grantee-one";

    // (case, the request body, what the refusal must be). Every row is sent to BOTH ACL
    // writes, which is what pins that one rule has one answer.
    let rows: Vec<(&str, String, Expected)> = vec![
        (
            "one grant past the number of grants an ACL may hold",
            access_control_policy(Some(&owner), &too_many),
            malformed_acl(),
        ),
        (
            "a grant naming a Permission outside the published set",
            access_control_policy(Some(&owner), &[GrantXml::user(&owner, "READ_WRITE")]),
            malformed_acl(),
        ),
        (
            "a grantee naming a Type outside the published set",
            access_control_policy(
                Some(&owner),
                &[GrantXml {
                    grantee_type: "Everybody",
                    named_by: Some(("ID", &owner)),
                    permission: Some(PERMISSION_READ),
                }],
            ),
            malformed_acl(),
        ),
        (
            "a Group grantee naming no URI",
            access_control_policy(
                Some(&owner),
                &[GrantXml {
                    grantee_type: GRANTEE_GROUP,
                    named_by: None,
                    permission: Some(PERMISSION_READ),
                }],
            ),
            malformed_acl(),
        ),
        (
            "a CanonicalUser grantee named by a URI instead of an ID",
            access_control_policy(
                Some(&owner),
                &[GrantXml {
                    grantee_type: GRANTEE_CANONICAL_USER,
                    named_by: Some(("URI", LOG_DELIVERY_GROUP_URI)),
                    permission: Some(PERMISSION_READ),
                }],
            ),
            malformed_acl(),
        ),
        (
            "a document naming no Owner",
            access_control_policy(
                None,
                &[GrantXml::group(LOG_DELIVERY_GROUP_URI, PERMISSION_READ)],
            ),
            malformed_acl(),
        ),
        (
            "a Group grantee naming a URI outside the predefined groups",
            access_control_policy(
                Some(&owner),
                &[GrantXml::group(&unknown_group, PERMISSION_READ)],
            ),
            invalid_group_uri(&unknown_group),
        ),
        (
            "a CanonicalUser grantee whose ID is no canonical user id",
            access_control_policy(
                Some(&owner),
                &[GrantXml::user(malformed_id, PERMISSION_READ)],
            ),
            invalid_grantee_id(malformed_id),
        ),
    ];

    for (case, body, expected) in rows {
        let on_bucket = put_acl(&router, bucket, &[], &body).await;
        assert_refused(&format!("{case} (PutBucketAcl)"), &on_bucket, &expected);
        assert_eq!(
            reported_grants(&get_acl(&router, bucket).await),
            baseline(),
            "case {case:?}: a refused PutBucketAcl must leave the stored ACL untouched"
        );

        let on_object = put_object_acl(&router, bucket, KEY, "", &[], &body).await;
        assert_refused(&format!("{case} (PutObjectAcl)"), &on_object, &expected);
        assert_eq!(
            reported_grants(&get_object_acl(&router, bucket, KEY, "", &[]).await),
            baseline(),
            "case {case:?}: a refused PutObjectAcl must leave the stored ACL untouched"
        );
    }
}

#[tokio::test]
async fn the_grantee_identity_rules_hold_for_every_form_an_acl_arrives_in() {
    let router = router();
    let bucket = "acl-rules-forms";
    acl_bucket(&router, bucket).await;

    let owner = canonical_user_id();
    // A group URI that is no predefined group's and an id that is no canonical user id: the two
    // rules about a grantee's own identity, each sent in every form an ACL arrives in.
    let unknown_group = "http://acs.amazonaws.com/groups/global/AllUser".to_string();
    let malformed_id = "0".repeat(CANONICAL_USER_ID_DIGITS - 1);

    let identities: Vec<(&str, &str, (&str, &str), Expected)> = vec![
        (
            "a group URI outside the predefined groups",
            GRANTEE_GROUP,
            ("URI", &unknown_group),
            invalid_group_uri(&unknown_group),
        ),
        (
            "a canonical user id one digit short of the published form",
            GRANTEE_CANONICAL_USER,
            ("ID", &malformed_id),
            invalid_grantee_id(&malformed_id),
        ),
    ];

    for (rule, grantee_type, named_by, expected) in identities {
        let (element, value) = named_by;
        let body = access_control_policy(
            Some(&owner),
            &[GrantXml {
                grantee_type,
                named_by: Some((element, value)),
                permission: Some(PERMISSION_READ),
            }],
        );
        // The same grantee as one `type=value` pair of a grant header, which is the other form
        // the API takes an explicit ACL in.
        let pair = match grantee_type {
            GRANTEE_GROUP => format!("uri={value}"),
            _ => format!("id={value}"),
        };
        let header: [(&str, &str); 1] = [(GRANT_HEADER, pair.as_str())];

        // Every operation that judges an ACL, in both forms it may name one.
        let answers: Vec<(&str, Answer)> = vec![
            (
                "PutBucketAcl with a document",
                put_acl(&router, bucket, &[], &body).await,
            ),
            (
                "PutBucketAcl with a grant header",
                put_acl(&router, bucket, &header, "").await,
            ),
            (
                "PutObjectAcl with a document",
                put_object_acl(&router, bucket, KEY, "", &[], &body).await,
            ),
            (
                "PutObjectAcl with a grant header",
                put_object_acl(&router, bucket, KEY, "", &header, "").await,
            ),
            (
                "PutObject with a grant header",
                put_object(&router, bucket, "written-with-an-acl.bin", b"body", &header).await,
            ),
            (
                "CreateBucket with a grant header",
                send(&router, "PUT", "/acl-rules-created", &header, "").await,
            ),
            (
                "PutBucketLogging with a target grant",
                send(
                    &router,
                    "PUT",
                    &format!("/{bucket}?logging"),
                    &[],
                    &logging_payload(bucket, grantee_type, named_by, PERMISSION_READ),
                )
                .await,
            ),
        ];

        for (form, answer) in answers {
            assert_refused(&format!("{rule} named by {form}"), &answer, &expected);
        }

        // Nothing the refused calls asked for was recorded: neither ACL moved, the object the
        // refused write would have created is not there, and neither is the bucket.
        assert_eq!(
            reported_grants(&get_acl(&router, bucket).await),
            baseline(),
            "case {rule:?}: the bucket's stored ACL must be untouched"
        );
        assert_eq!(
            reported_grants(&get_object_acl(&router, bucket, KEY, "", &[]).await),
            baseline(),
            "case {rule:?}: the object's stored ACL must be untouched"
        );
        let written = send(
            &router,
            "GET",
            &format!("/{bucket}/written-with-an-acl.bin"),
            &[],
            "",
        )
        .await;
        assert_eq!(
            written.status, 404,
            "case {rule:?}: a refused write must store no object, got {} with body {:?}",
            written.status,
            String::from_utf8_lossy(&written.body)
        );
        let created = send(&router, "HEAD", "/acl-rules-created", &[], "").await;
        assert_eq!(
            created.status, 404,
            "case {rule:?}: a refused create must leave no bucket, got {}",
            created.status
        );
    }
}

#[tokio::test]
async fn an_access_control_policy_is_taken_exactly_when_it_names_its_owner() {
    let router = router();
    let bucket = "acl-rules-owner";
    acl_bucket(&router, bucket).await;

    let owner = canonical_user_id();
    let granted = GrantXml::group(LOG_DELIVERY_GROUP_URI, PERMISSION_READ);

    // (case, the `Owner$ID` the document names, whether the document validates). The rows
    // differ in how the owner is named: by the account's own canonical user id, not at all, as
    // an empty element, and as an element holding only whitespace.
    let rows: Vec<(&str, Option<&str>, bool)> = vec![
        ("the owner named by its canonical user id", Some(owner.as_str()), true),
        ("no Owner container at all", None, false),
        ("an Owner whose ID is empty", Some(""), false),
        ("an Owner whose ID is blank", Some("   "), false),
    ];

    for (case, named, validates) in rows {
        let body = access_control_policy(named, &[granted]);
        let on_bucket = put_acl(&router, bucket, &[], &body).await;
        let on_object = put_object_acl(&router, bucket, KEY, "", &[], &body).await;

        if !validates {
            assert_refused(&format!("{case} (PutBucketAcl)"), &on_bucket, &malformed_acl());
            assert_refused(&format!("{case} (PutObjectAcl)"), &on_object, &malformed_acl());
            assert_eq!(
                reported_grants(&get_acl(&router, bucket).await),
                baseline(),
                "case {case:?}: a refused put must leave the bucket's ACL untouched"
            );
            assert_eq!(
                reported_grants(&get_object_acl(&router, bucket, KEY, "", &[]).await),
                baseline(),
                "case {case:?}: a refused put must leave the object's ACL untouched"
            );
            continue;
        }

        assert_eq!(
            on_bucket.status, 200,
            "case {case:?}: a document that validates must be applied to the bucket, got {} \
             with body {:?}",
            on_bucket.status,
            String::from_utf8_lossy(&on_bucket.body)
        );
        assert_eq!(
            on_object.status, 200,
            "case {case:?}: a document that validates must be applied to the object, got {} \
             with body {:?}",
            on_object.status,
            String::from_utf8_lossy(&on_object.body)
        );
        let applied = vec![group_grant(LOG_DELIVERY_GROUP_URI, PERMISSION_READ)];
        assert_eq!(
            reported_grants(&get_acl(&router, bucket).await),
            applied,
            "case {case:?}: the bucket's ACL must read back as the document named it"
        );
        assert_eq!(
            reported_grants(&get_object_acl(&router, bucket, KEY, "", &[]).await),
            applied,
            "case {case:?}: the object's ACL must read back as the document named it"
        );

        // And the baseline is restored, so the rows that follow judge the document rather than
        // the row before them.
        let grant = format!("uri={}", STORED_GRANT.0);
        put_acl(&router, bucket, &[("x-amz-grant-write", &grant)], "").await;
        put_object_acl(&router, bucket, KEY, "", &[("x-amz-grant-write", &grant)], "").await;
    }
}

#[tokio::test]
async fn a_canonical_user_grantee_is_judged_on_the_published_form_of_its_id() {
    let router = router();
    let bucket = "acl-rules-canonical-id";
    acl_bucket(&router, bucket).await;

    let owner = canonical_user_id();
    // The published form is `CANONICAL_USER_ID_DIGITS` hexadecimal digits ("a 64-digit
    // hexadecimal encoded, 256-bit value" — AWS General Reference, *AWS account identifiers*),
    // so the rows span that bound from both sides and the characters it admits: the account's
    // own id, two other ids of the form, one digit short, one digit long, a non-hexadecimal
    // character in an otherwise well-formed id, the ACCOUNT id (which is no canonical user id),
    // and a value of another shape entirely.
    let one_short = "a".repeat(CANONICAL_USER_ID_DIGITS - 1);
    let one_long = "a".repeat(CANONICAL_USER_ID_DIGITS + 1);
    let not_hexadecimal = format!("{}z", "b".repeat(CANONICAL_USER_ID_DIGITS - 1));
    let account_id = ::engine::emulator_account_id();
    let all_zeroes = "0".repeat(CANONICAL_USER_ID_DIGITS);
    let mixed = "79a59df900b949e55d96a1e698fbacedfd6e09d98eacf8f8d5218e7cd47ef2be".to_string();
    assert_eq!(
        mixed.len(),
        CANONICAL_USER_ID_DIGITS,
        "the id spelled out for the accepted row must be of the published form, got {mixed:?}"
    );

    let rows: Vec<(&str, &str, bool)> = vec![
        ("the account's own canonical user id", owner.as_str(), true),
        ("another id of the published form", all_zeroes.as_str(), true),
        ("an id mixing digits and letters", mixed.as_str(), true),
        ("one digit short of the published form", one_short.as_str(), false),
        ("one digit past the published form", one_long.as_str(), false),
        ("a non-hexadecimal character", not_hexadecimal.as_str(), false),
        ("the account id, which is no canonical user id", account_id, false),
        ("a value of another shape entirely", "grantee@example.com", false),
    ];

    for (case, id, admitted) in rows {
        let body = access_control_policy(Some(&owner), &[GrantXml::user(id, PERMISSION_READ)]);
        let answer = put_acl(&router, bucket, &[], &body).await;
        if !admitted {
            assert_refused(case, &answer, &invalid_grantee_id(id));
            assert_eq!(
                reported_grants(&get_acl(&router, bucket).await),
                baseline(),
                "case {case:?}: a refused put must leave the stored ACL untouched"
            );
            continue;
        }
        assert_eq!(
            answer.status, 200,
            "case {case:?}: an id of the published form must be admitted, got {} with body {:?}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        assert_eq!(
            reported_grants(&get_acl(&router, bucket).await),
            vec![user_grant(id, PERMISSION_READ)],
            "case {case:?}: the grant must read back naming the same grantee"
        );
        let grant = format!("uri={}", STORED_GRANT.0);
        put_acl(&router, bucket, &[("x-amz-grant-write", &grant)], "").await;
    }
}

#[tokio::test]
async fn a_group_grantee_is_judged_on_the_published_set_of_predefined_group_uris() {
    let router = router();
    let bucket = "acl-rules-group-uri";
    acl_bucket(&router, bucket).await;

    let owner = canonical_user_id();
    // Every predefined group URI the service publishes is admitted — the catalogue comes from
    // the service's own declaration of it, so a URI added to that set cannot go untested.
    for uri in PREDEFINED_GROUP_URIS {
        let body = access_control_policy(Some(&owner), &[GrantXml::group(uri, PERMISSION_READ)]);
        let answer = put_acl(&router, bucket, &[], &body).await;
        assert_eq!(
            answer.status, 200,
            "case {uri:?}: a predefined group URI must be admitted, got {} with body {:?}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        assert_eq!(
            reported_grants(&get_acl(&router, bucket).await),
            vec![group_grant(uri, PERMISSION_READ)],
            "case {uri:?}: the grant must read back naming the same group"
        );
    }

    let grant = format!("uri={}", STORED_GRANT.0);
    put_acl(&router, bucket, &[("x-amz-grant-write", &grant)], "").await;

    // And every near miss is refused: the rows differ in HOW they miss — one character of the
    // group name, the scheme, the path, a trailing separator, and a value that is no URI.
    let misses: Vec<(&str, String)> = vec![
        (
            "one character of the group name",
            format!("{ALL_USERS_GROUP_URI}s"),
        ),
        (
            "the scheme",
            ALL_USERS_GROUP_URI.replace("http://", "https://"),
        ),
        (
            "the path",
            "http://acs.amazonaws.com/groups/s3/ArchiveReaders".to_string(),
        ),
        (
            "a trailing separator",
            format!("{LOG_DELIVERY_GROUP_URI}/"),
        ),
        ("no URI at all", "AllUsers".to_string()),
    ];
    for (case, uri) in misses {
        let body = access_control_policy(Some(&owner), &[GrantXml::group(&uri, PERMISSION_READ)]);
        let answer = put_acl(&router, bucket, &[], &body).await;
        assert_refused(case, &answer, &invalid_group_uri(&uri));
        assert_eq!(
            reported_grants(&get_acl(&router, bucket).await),
            baseline(),
            "case {case:?}: a refused put must leave the stored ACL untouched"
        );
    }
}
