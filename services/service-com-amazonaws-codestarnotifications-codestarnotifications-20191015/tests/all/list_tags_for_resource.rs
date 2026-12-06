// SPDX-License-Identifier: CC0-1.0

//! `ListTagsForResource` and `UntagResource` over the wire: what the tag listing of a
//! notification rule reports, and what removing keys from one leaves behind.
//!
//! The RULES:
//!
//! * `ListTagsForResource` REPORTS the tag map the rule the `Arn` names holds — the same
//!   map `TagResource` left there and `DescribeNotificationRule` reports — as an empty map
//!   when the rule holds no tags, and it changes nothing a later caller sees;
//! * `UntagResource` removes exactly the keys the request names from that rule: a key the
//!   rule carries leaves it, a key it does not carry is nothing to remove, and every other
//!   key stays;
//! * a tag key the service keeps for itself may not be NAMED by a caller on any path that
//!   takes tag keys, so naming one for removal is HTTP 400 `ValidationException` in the
//!   service's one text for the class — the sentence the paths that supply keys to apply
//!   state — and removes nothing;
//! * both address the rule by ARN, so a value outside the notification-rule ARN form is
//!   HTTP 403 `AccessDeniedException` and a well-formed ARN this account and region holds
//!   no rule for is HTTP 404 `ResourceNotFoundException` over the whole submitted ARN —
//!   the answers every other ARN-addressed operation of this service gives.
//!
//! Each suite asserts a rule over a TABLE whose rows differ in what it generalises over
//! (how many tags the rule holds, the shape of the key and the value, how many keys are
//! removed, whether they are held, which field of the ARN form a value breaks, the
//! region), rather than pinning one recorded request.
//!
//! The harness (`Emulator`, `error_code`, `message`, `string`, `tags_of`, …) is the one
//! `notification_rule_lifecycle` already builds: one shared engine behind the same
//! `MultiServiceRouter` dispatch the emulator serves production requests with.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use service_com_amazonaws_codestarnotifications_codestarnotifications_20191015 as codestar;

use crate::notification_rule_lifecycle::{error_code, message, string, tags_of, Emulator};
use crate::tag_resource::{over_tag_limit_message, reserved_message};

/// A well-formed `CreateNotificationRule` body, tagged with `tags`.
fn create_body(name: &str, tags: &[(&str, &str)]) -> Value {
    let mut body = json!({
        "Name": name,
        "Resource": "arn:aws:codecommit:us-east-1:123456789012:ListTagsRepo",
        "DetailType": "BASIC",
        "EventTypeIds": ["codecommit-repository-comments-on-commits"],
        "Targets": [],
    });
    if !tags.is_empty() {
        body["Tags"] = Value::Object(
            tags.iter()
                .map(|(key, value)| ((*key).to_string(), json!(value)))
                .collect(),
        );
    }
    body
}

/// A pair list as the comparable map a listing, a tagging answer and a describe are all
/// read into.
fn tag_map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// One value as a URI component: every byte outside the unreserved set travels as the
/// `%XX` of that byte, which is how an ARN's `:` and `/` stay inside ONE path segment
/// (`UntagResource` binds `Arn` to `@httpLabel` and `TagKeys` to `@httpQuery`).
fn encoded(value: &str) -> String {
    percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC).to_string()
}

/// The `UntagResource` request line for `arn` and `keys`.
///
/// `pub(crate)`: every suite of this test target that drives `UntagResource` builds the
/// request line through this ONE reading of the `@httpLabel` / `@httpQuery` encoding.
pub(crate) fn untag_path(arn: &str, keys: &[&str]) -> String {
    let query: Vec<String> = keys
        .iter()
        .map(|key| format!("tagKeys={}", encoded(key)))
        .collect();
    if query.is_empty() {
        format!("/untagResource/{}", encoded(arn))
    } else {
        format!("/untagResource/{}?{}", encoded(arn), query.join("&"))
    }
}

/// The 403 text: fixed either side of the ARN exactly as submitted.
fn not_authorized(arn: &str) -> String {
    format!(
        "You don't have sufficient permissions to perform operations on the following \
         resource: {arn}. For more information, see the notifications feature \
         documentation in the user guide for the Developer Tools console."
    )
}

/// The 404 text the TAGGING paths state: the whole submitted ARN, which is how they
/// address the resource.
fn no_resource(arn: &str) -> String {
    format!(
        "The following resource ARN was not found: {arn}. Make sure that the resource ARN \
         is correct and then try again."
    )
}

/// RULE: the listing reports the tag map the rule holds — the map the create and the
/// tagging calls left on it, and the map a describe reports — as an empty map for a rule
/// that holds none.
///
/// The rows differ in the tags the rule is created with, the tags later merged in, and so
/// in the count and the shape of what the listing must report: no tags at all, one, several,
/// a key already held taking a new value, an empty value (`TagValue` is length 0..256) and
/// a key carrying the characters `TagKey`'s pattern allows.
#[tokio::test]
async fn the_listing_reports_the_tags_the_rule_holds() {
    // (case, tags at create, tags tagged on afterwards, the map the listing must report)
    type Row<'a> = (
        &'a str,
        &'a [(&'a str, &'a str)],
        &'a [(&'a str, &'a str)],
        &'a [(&'a str, &'a str)],
    );
    let rows: &[Row] = &[
        ("a rule with no tags at all", &[], &[], &[]),
        (
            "a rule tagged at create only",
            &[("team", "dev")],
            &[],
            &[("team", "dev")],
        ),
        (
            "a rule tagged after create only",
            &[],
            &[("env", "prod")],
            &[("env", "prod")],
        ),
        (
            "several tags from both paths",
            &[("team", "dev")],
            &[("env", "prod"), ("owner", "platform")],
            &[("env", "prod"), ("owner", "platform"), ("team", "dev")],
        ),
        (
            "a key the rule already held, re-tagged",
            &[("team", "dev")],
            &[("team", "platform")],
            &[("team", "platform")],
        ),
        (
            "a tag with an empty value",
            &[],
            &[("marker", "")],
            &[("marker", "")],
        ),
        (
            "a key carrying the characters TagKey's pattern allows",
            &[("cost.center/eu=1", "finance@example")],
            &[("unit name", "platform team")],
            &[
                ("cost.center/eu=1", "finance@example"),
                ("unit name", "platform team"),
            ],
        ),
    ];

    let emulator = Emulator::new();

    for (index, (case, initial, added, expected)) in rows.iter().enumerate() {
        let created = emulator
            .ok(
                case,
                "/createNotificationRule",
                &create_body(&format!("listed-{index}"), initial),
            )
            .await;
        let arn = string(&created, "Arn");

        if !added.is_empty() {
            emulator
                .ok(
                    case,
                    "/tagResource",
                    &json!({
                        "Arn": arn,
                        "Tags": Value::Object(
                            added
                                .iter()
                                .map(|(key, value)| ((*key).to_string(), json!(value)))
                                .collect(),
                        ),
                    }),
                )
                .await;
        }

        let want = tag_map(expected);
        let listed = emulator
            .ok(case, "/listTagsForResource", &json!({ "Arn": arn }))
            .await;
        assert_eq!(
            tags_of(&listed),
            want,
            "case {case:?}: expected the listing to report {want:?}, got {listed}"
        );
        assert!(
            listed.get("Tags").is_some(),
            "case {case:?}: Tags is an empty map rather than an absent member, got {listed}"
        );

        // The listing and the describe report ONE map: both read the same stored rule.
        let described = emulator
            .ok(case, "/describeNotificationRule", &json!({ "Arn": arn }))
            .await;
        assert_eq!(
            tags_of(&listed),
            tags_of(&described),
            "case {case:?}: the describe reports {described}, the listing {listed}"
        );
    }
}

/// RULE: the listing is a REPORT — reading it leaves the rule, and what every later caller
/// sees, exactly as it was.
///
/// The rows differ in how many tags the rule holds, so nothing about the invariant is keyed
/// to one map.
#[tokio::test]
async fn listing_the_tags_changes_nothing_a_later_caller_sees() {
    let emulator = Emulator::new();

    for (case, tags) in [
        ("an untagged rule", &[][..]),
        ("one tag", &[("team", "dev")][..]),
        (
            "several tags",
            &[("team", "dev"), ("env", "prod"), ("release", "1")][..],
        ),
    ] {
        let created = emulator
            .ok(
                case,
                "/createNotificationRule",
                &create_body(&format!("stable-{}", tags.len()), tags),
            )
            .await;
        let arn = string(&created, "Arn");
        let before = emulator
            .ok(case, "/describeNotificationRule", &json!({ "Arn": arn }))
            .await;

        let mut seen = Vec::new();
        for _ in 0..3 {
            let listed = emulator
                .ok(case, "/listTagsForResource", &json!({ "Arn": arn }))
                .await;
            seen.push(tags_of(&listed));
        }
        let want = tag_map(tags);
        for (round, reported) in seen.iter().enumerate() {
            assert_eq!(
                *reported, want,
                "case {case:?}: listing {round} must report {want:?}, got {reported:?}"
            );
        }

        let after = emulator
            .ok(case, "/describeNotificationRule", &json!({ "Arn": arn }))
            .await;
        assert_eq!(
            after, before,
            "case {case:?}: the rule must be unchanged by a listing, got {after} after {before}"
        );
    }
}

/// RULE: `UntagResource` removes exactly the keys the request names and leaves every other
/// key — so the map the listing then reports is what is left, and a repeated call reaches
/// the same state.
///
/// The rows differ in how many keys are removed, whether the rule holds them, and whether
/// anything is left: one of several, several at once, every key, a key the rule never held,
/// a key named twice in one call, and a key of a shape `TagKey`'s pattern allows.
#[tokio::test]
async fn untagging_removes_only_the_named_keys() {
    // (case, the tags the rule holds, the keys removed, the map expected afterwards)
    type Row<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [&'a str], &'a [(&'a str, &'a str)]);
    let rows: &[Row] = &[
        (
            "one key of several",
            &[("team", "dev"), ("env", "prod")],
            &["team"],
            &[("env", "prod")],
        ),
        (
            "several keys at once",
            &[("team", "dev"), ("env", "prod"), ("release", "1")],
            &["team", "release"],
            &[("env", "prod")],
        ),
        (
            "every key the rule holds",
            &[("team", "dev"), ("env", "prod")],
            &["team", "env"],
            &[],
        ),
        (
            "a key the rule never held",
            &[("team", "dev")],
            &["absent"],
            &[("team", "dev")],
        ),
        (
            "a held key beside one the rule never held",
            &[("team", "dev"), ("env", "prod")],
            &["env", "absent"],
            &[("team", "dev")],
        ),
        (
            "the same key named twice in one call",
            &[("team", "dev"), ("env", "prod")],
            &["team", "team"],
            &[("env", "prod")],
        ),
        (
            "a key carrying the characters TagKey's pattern allows",
            &[("cost.center/eu=1", "finance@example"), ("team", "dev")],
            &["cost.center/eu=1"],
            &[("team", "dev")],
        ),
        (
            "an untagged rule",
            &[],
            &["team"],
            &[],
        ),
    ];

    let emulator = Emulator::new();

    for (index, (case, held, removed, expected)) in rows.iter().enumerate() {
        let created = emulator
            .ok(
                case,
                "/createNotificationRule",
                &create_body(&format!("untagged-{index}"), held),
            )
            .await;
        let arn = string(&created, "Arn");

        let want = tag_map(expected);
        // The same request twice: removal is by key, so the second call reaches the state
        // the first one left.
        for round in 0..2 {
            let (status, body) = emulator
                .post(&untag_path(&arn, removed), &json!({}))
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: untag round {round} expected 200, got {status} with {body}"
            );

            let listed = emulator
                .ok(case, "/listTagsForResource", &json!({ "Arn": arn }))
                .await;
            assert_eq!(
                tags_of(&listed),
                want,
                "case {case:?}: after untag round {round} expected {want:?}, got {listed}"
            );
            let described = emulator
                .ok(case, "/describeNotificationRule", &json!({ "Arn": arn }))
                .await;
            assert_eq!(
                tags_of(&described),
                want,
                "case {case:?}: the describe must report {want:?}, got {described}"
            );
        }
    }
}

/// RULE: untagging is addressed at ONE rule, so it leaves every other rule's tags alone —
/// and a key removed can be tagged back on.
#[tokio::test]
async fn untagging_one_rule_leaves_every_other_rule_alone() {
    let emulator = Emulator::new();

    let mut arns = Vec::new();
    for index in 0..3 {
        let created = emulator
            .ok(
                "neighbour",
                "/createNotificationRule",
                &create_body(
                    &format!("untag-neighbour-{index}"),
                    &[("team", "dev"), ("env", "prod")],
                ),
            )
            .await;
        arns.push(string(&created, "Arn"));
    }

    let (status, body) = emulator
        .post(&untag_path(&arns[1], &["team"]), &json!({}))
        .await;
    assert_eq!(status, 200, "the untag must succeed, got {status} with {body}");

    for (index, arn) in arns.iter().enumerate() {
        let listed = emulator
            .ok("neighbour", "/listTagsForResource", &json!({ "Arn": arn }))
            .await;
        let expected = if index == 1 {
            tag_map(&[("env", "prod")])
        } else {
            tag_map(&[("env", "prod"), ("team", "dev")])
        };
        assert_eq!(
            tags_of(&listed),
            expected,
            "case {index}: expected {expected:?}, got {listed}"
        );
    }

    // A removed key is tagged back on, and the listing reports it again.
    emulator
        .ok(
            "re-tag",
            "/tagResource",
            &json!({ "Arn": arns[1], "Tags": { "team": "platform" } }),
        )
        .await;
    let listed = emulator
        .ok("re-tag", "/listTagsForResource", &json!({ "Arn": arns[1] }))
        .await;
    assert_eq!(
        tags_of(&listed),
        tag_map(&[("env", "prod"), ("team", "platform")]),
        "a removed key is tagged back on, got {listed}"
    );
}

/// RULE: a rule is addressed through the endpoint of the region that holds it — so its own
/// region lists and untags it, and another region reports it absent.
#[tokio::test]
async fn a_rule_is_listed_and_untagged_through_its_own_region() {
    let emulator = Emulator::new();

    for (case, home, other) in [
        ("created in eu-west-1", "eu-west-1", "us-east-1"),
        ("created in ap-south-1", "ap-south-1", "us-west-2"),
    ] {
        let (status, created) = emulator
            .post_in(
                home,
                "/createNotificationRule",
                // The name carries the region: a rule name is taken for the whole
                // account, so the next row cannot re-use this one's.
                &create_body(
                    &format!("regional-tags-{home}"),
                    &[("team", "dev"), ("env", "prod")],
                ),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the create must succeed, got {status} with {created}"
        );
        let arn = string(&created, "Arn");

        let (status, listed) = emulator
            .post_in(home, "/listTagsForResource", &json!({ "Arn": arn }))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the home region lists it, got {status} with {listed}"
        );
        assert_eq!(
            tags_of(&listed),
            tag_map(&[("env", "prod"), ("team", "dev")]),
            "case {case:?}: got {listed}"
        );

        for (operation, path, body) in [
            ("ListTagsForResource", "/listTagsForResource".to_string(), json!({ "Arn": arn })),
            ("UntagResource", untag_path(&arn, &["team"]), json!({})),
        ] {
            let (status, refused) = emulator.post_in(other, &path, &body).await;
            assert_eq!(
                status, 404,
                "case {case:?}: {operation} from {other} reports it absent, got {status} with {refused}"
            );
            assert_eq!(
                error_code(&refused),
                "ResourceNotFoundException",
                "case {case:?}: {operation}: got {refused}"
            );
            let stated = message(&refused);
            let expected = no_resource(&arn);
            assert_eq!(
                stated, expected,
                "case {case:?}: {operation}: expected {expected:?}, got {stated:?}"
            );
        }

        // Neither refused call touched the rule the other region holds.
        let (status, listed) = emulator
            .post_in(home, "/listTagsForResource", &json!({ "Arn": arn }))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the home region still lists it, got {status} with {listed}"
        );
        assert_eq!(
            tags_of(&listed),
            tag_map(&[("env", "prod"), ("team", "dev")]),
            "case {case:?}: a refused call must change nothing, got {listed}"
        );
    }
}

/// RULE: a rule holds a bounded number of tags, so a request naming more keys than that
/// names keys no rule can hold and is refused with the `LimitExceededException` the model
/// declares for the class — and a refused call removes nothing.
///
/// The rows are the bound itself, one under it and two beyond it, taken from the constant
/// rather than from a literal.
#[tokio::test]
async fn untagging_more_keys_than_a_rule_holds_is_refused() {
    let emulator = Emulator::new();
    let max = codestar::state::MAX_TAGS_PER_RULE;

    for (case, count, accepted) in [
        ("one under the bound", max - 1, true),
        ("exactly the bound", max, true),
        ("one over the bound", max + 1, false),
        ("far over the bound", max * 4, false),
    ] {
        let created = emulator
            .ok(
                case,
                "/createNotificationRule",
                &create_body(&format!("untag-bound-{count}"), &[("kept", "yes")]),
            )
            .await;
        let arn = string(&created, "Arn");

        let keys: Vec<String> = (0..count).map(|index| format!("key-{index}")).collect();
        let borrowed: Vec<&str> = keys.iter().map(String::as_str).collect();
        let (status, body) = emulator
            .post(&untag_path(&arn, &borrowed), &json!({}))
            .await;
        if accepted {
            assert_eq!(
                status, 200,
                "case {case:?}: {count} keys must be accepted, got {status} with {body}"
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: {count} keys must be refused, got {status} with {body}"
            );
            assert_eq!(
                error_code(&body),
                "LimitExceededException",
                "case {case:?}: got {body}"
            );
        }

        // Either way the key the rule really holds is still there: none of the keys above
        // names it.
        let listed = emulator
            .ok(case, "/listTagsForResource", &json!({ "Arn": arn }))
            .await;
        assert_eq!(
            tags_of(&listed),
            tag_map(&[("kept", "yes")]),
            "case {case:?}: expected the rule's own tag to remain, got {listed}"
        );
    }
}

/// RULE: a well-formed rule ARN this account and region holds no rule for is HTTP 404
/// `ResourceNotFoundException` over the WHOLE submitted ARN — the sentence every tagging
/// path of this service states.
///
/// The rows differ in why the rule is absent (deleted, never created) and in the form of
/// the rule id, so the answer cannot be keyed to one value.
#[tokio::test]
async fn an_absent_rule_is_a_404_over_the_submitted_arn() {
    let emulator = Emulator::new();

    let created = emulator
        .ok(
            "deleted",
            "/createNotificationRule",
            &create_body("tags-to-delete", &[("team", "dev")]),
        )
        .await;
    let deleted_arn = string(&created, "Arn");
    emulator
        .ok(
            "deleted",
            "/deleteNotificationRule",
            &json!({ "Arn": deleted_arn }),
        )
        .await;

    let mut rows: Vec<(String, String)> =
        vec![("a rule that was deleted".to_string(), deleted_arn.clone())];
    for id in [
        "11111111-1111-4111-8111-111111111111",
        "r1",
        "a-notification-rule-id-of-some-length",
        "abcdef0123456789",
    ] {
        rows.push((
            format!("a rule that never existed ({id})"),
            format!("arn:aws:codestar-notifications:us-east-1:000000000000:notificationrule/{id}"),
        ));
    }

    for (case, arn) in &rows {
        for (operation, path, body) in [
            (
                "ListTagsForResource",
                "/listTagsForResource".to_string(),
                json!({ "Arn": arn }),
            ),
            ("UntagResource", untag_path(arn, &["team"]), json!({})),
        ] {
            let (status, refused) = emulator.post(&path, &body).await;
            assert_eq!(
                status, 404,
                "case {case:?}: {operation} expected 404, got {status} with {refused}"
            );
            assert_eq!(
                error_code(&refused),
                "ResourceNotFoundException",
                "case {case:?}: {operation}: got {refused}"
            );
            let stated = message(&refused);
            let expected = no_resource(arn);
            assert_eq!(
                stated, expected,
                "case {case:?}: {operation}: expected {expected:?}, got {stated:?}"
            );
        }
    }
}

/// RULE: a value outside the notification-rule ARN form names no resource of this service,
/// so nothing can authorize the caller for it: HTTP 403 `AccessDeniedException` over the
/// fixed text either side of the value exactly as submitted — the same answer every other
/// ARN-addressed operation of this service gives, and distinct from the 404 above.
///
/// The rows differ in WHICH field of the form the value breaks (the resource type, the
/// service namespace, the partition, the region, the account, the resource prefix, no ARN
/// at all).
#[tokio::test]
async fn an_arn_outside_the_rule_form_is_not_authorized() {
    let emulator = Emulator::new();

    // A rule that really exists, so a refusal cannot be mistaken for absence.
    let created = emulator
        .ok(
            "seed",
            "/createNotificationRule",
            &create_body("tags-authz-seed", &[("team", "dev")]),
        )
        .await;
    let arn = string(&created, "Arn");
    let id = arn
        .rsplit_once('/')
        .map(|(_, id)| id.to_string())
        .expect("a rule ARN carries its id");

    let malformed = [
        (
            "the resource-type segment is not notificationrule",
            format!("arn:aws:codestar-notifications:us-east-1:000000000000:wrongsegment/{id}"),
        ),
        (
            "another service's namespace",
            format!("arn:aws:codepipeline:us-east-1:000000000000:notificationrule/{id}"),
        ),
        (
            "a partition that is not an aws one",
            format!("arn:notaws:codestar-notifications:us-east-1:000000000000:notificationrule/{id}"),
        ),
        (
            "an empty region",
            format!("arn:aws:codestar-notifications::000000000000:notificationrule/{id}"),
        ),
        (
            "an account that is not twelve digits",
            format!("arn:aws:codestar-notifications:us-east-1:12345:notificationrule/{id}"),
        ),
        (
            "no resource prefix at all",
            format!("arn:aws:codestar-notifications:us-east-1:000000000000:{id}"),
        ),
        ("not an ARN at all", "not-an-arn".to_string()),
    ];

    for (form, value) in &malformed {
        for (operation, path, body) in [
            (
                "ListTagsForResource",
                "/listTagsForResource".to_string(),
                json!({ "Arn": value }),
            ),
            ("UntagResource", untag_path(value, &["team"]), json!({})),
        ] {
            let case = format!("{operation} with {form}");
            let (status, refused) = emulator.post(&path, &body).await;
            assert_eq!(
                status, 403,
                "case {case:?}: expected 403, got {status} with {refused}"
            );
            assert_eq!(
                error_code(&refused),
                "AccessDeniedException",
                "case {case:?}: got {refused}"
            );
            let stated = message(&refused);
            let expected = not_authorized(value);
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    // None of the refused calls touched the rule that exists.
    let listed = emulator
        .ok("seed", "/listTagsForResource", &json!({ "Arn": arn }))
        .await;
    assert_eq!(
        tags_of(&listed),
        tag_map(&[("team", "dev")]),
        "a refused call must not have changed the rule's tags, got {listed}"
    );
}

/// RULE: the reserved-prefix test belongs to a caller-supplied TAG KEY, not to one
/// operation, so NAMING a key that carries the prefix for removal is refused with HTTP 400
/// `ValidationException` stating the service's one text for the class — naming every
/// submitted key that carries the prefix, in key order — and the refused call removes
/// nothing.
///
/// The rows differ in how many submitted keys carry the prefix, how many ordinary keys
/// travel beside them, what follows the prefix, the casing of the prefix and whether the
/// same reserved key is named twice: the dimensions the refusal generalises over. A
/// reserved key is never a key the rule holds, because no path lets one be stored, so what
/// a refused call must leave alone is the ordinary keys travelling with it.
#[tokio::test]
async fn naming_a_reserved_tag_key_for_removal_is_refused_in_the_services_words() {
    // (case, the keys the request names, the keys the refusal must list)
    type Row<'a> = (&'a str, &'a [&'a str], &'a [&'a str]);
    let rows: &[Row] = &[
        ("one reserved key", &["aws:owner"], &["aws:owner"]),
        (
            "a reserved key naming an AWS-managed namespace",
            &["aws:cloudformation:stack-name"],
            &["aws:cloudformation:stack-name"],
        ),
        (
            "a reserved key beside a key the rule holds",
            &["aws:owner", "team"],
            &["aws:owner"],
        ),
        (
            "two reserved keys, listed in key order",
            &["aws:second", "aws:first"],
            &["aws:first", "aws:second"],
        ),
        (
            "three reserved keys beside two keys the rule holds",
            &["aws:c", "aws:a", "env", "aws:b", "team"],
            &["aws:a", "aws:b", "aws:c"],
        ),
        (
            "the prefix spelled in upper case",
            &["AWS:Owner"],
            &["AWS:Owner"],
        ),
        ("the prefix with nothing after it", &["aws:"], &["aws:"]),
        (
            "the same reserved key named twice in one call",
            &["aws:owner", "aws:owner"],
            &["aws:owner"],
        ),
    ];

    let emulator = Emulator::new();
    let held = &[("team", "dev"), ("env", "prod")][..];

    for (index, (case, named, listed)) in rows.iter().enumerate() {
        let created = emulator
            .ok(
                case,
                "/createNotificationRule",
                &create_body(&format!("untag-reserved-{index}"), held),
            )
            .await;
        let arn = string(&created, "Arn");

        let (status, body) = emulator.post(&untag_path(&arn, named), &json!({})).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: got {body}"
        );
        let stated = message(&body);
        let expected = reserved_message(listed);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );

        // The refused call removed NOTHING: not the reserved key, and not the ordinary
        // keys of the rule that travelled beside it.
        let remaining = emulator
            .ok(case, "/listTagsForResource", &json!({ "Arn": arn }))
            .await;
        let want = tag_map(held);
        assert_eq!(
            tags_of(&remaining),
            want,
            "case {case:?}: a refused untag must leave {want:?}, got {remaining}"
        );
    }
}

/// RULE: only the four characters `aws:` are reserved, so a key that begins with the
/// letters `aws` without the colon — or carries them anywhere but at the start — is an
/// ordinary key: it is stored by the create path and removed by this one.
///
/// The rows differ in where the letters sit in the key and in their casing. Each key stays
/// inside `TagKey` (`@length(min: 1, max: 128)`, pattern `^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$`).
#[tokio::test]
async fn a_tag_key_that_only_resembles_the_reserved_prefix_is_removed() {
    let keys = [
        "aws",
        "awsome",
        "AWSteam",
        "aws-owner",
        "aws.account",
        "aws/team",
        "team-aws",
        "lawsuit",
        "team:aws:owner",
    ];

    let emulator = Emulator::new();
    let tags: Vec<(&str, &str)> = keys.iter().map(|key| (*key, "ok")).collect();
    let created = emulator
        .ok(
            "resembling",
            "/createNotificationRule",
            &create_body("untag-resembling", &tags),
        )
        .await;
    let arn = string(&created, "Arn");

    let mut expected = tag_map(&tags);
    for key in keys {
        let (status, body) = emulator.post(&untag_path(&arn, &[key]), &json!({})).await;
        assert_eq!(
            status, 200,
            "case {key:?}: a key outside the reserved prefix is removed, got {status} with {body}"
        );
        expected.remove(key);
        let remaining = emulator
            .ok(key, "/listTagsForResource", &json!({ "Arn": arn }))
            .await;
        assert_eq!(
            tags_of(&remaining),
            expected,
            "case {key:?}: expected {expected:?}, got {remaining}"
        );
    }
}

/// The `tagKeys` entries a request names: every key in `keys`, each named `each` times,
/// with the repeats INTERLEAVED, so the multiplicity does not arrive as one run per key.
fn repeated_keys(keys: &[String], each: usize) -> Vec<String> {
    let mut entries = Vec::with_capacity(keys.len() * each);
    for _ in 0..each {
        entries.extend(keys.iter().cloned());
    }
    entries
}

/// RULE: the per-rule tag bound counts the DISTINCT keys a request names — a key named more
/// than once names one tag of the rule — so the multiplicity the request's own list happened
/// to carry never changes the answer. `TagKeys` declares no length of its own
/// (`smithy_query(query="shape",shape="TagKeys")` gives the constraints on its MEMBER only)
/// and is bound to the query string, so repeated entries reach the handler verbatim.
///
/// The rows differ in how the entries the request names relate to the distinct keys among
/// them: one key named once, the bound's worth of times, one past the bound and far past it;
/// the bound's worth of distinct keys each named twice (twice the bound in entries); and the
/// rows the bound really refuses, one and far more than one past the bound in DISTINCT keys.
/// Every count is taken from the constant rather than written as a literal.
#[tokio::test]
async fn the_tag_bound_counts_the_distinct_keys_the_request_names() {
    let max = codestar::state::MAX_TAGS_PER_RULE;

    // (case, distinct keys named beside the one the rule holds, times each is named, accepted)
    let rows: &[(&str, usize, usize, bool)] = &[
        ("the held key named once", 0, 1, true),
        ("the held key named the bound's worth of times", 0, max, true),
        ("the held key named one past the bound", 0, max + 1, true),
        ("the held key named far past the bound", 0, max * 4, true),
        (
            "the bound's worth of distinct keys, each named twice",
            max - 1,
            2,
            true,
        ),
        (
            "one distinct key past the bound, each named twice",
            max,
            2,
            false,
        ),
        ("one distinct key past the bound, named once", max, 1, false),
        ("far past the bound in distinct keys", max * 4, 1, false),
    ];

    let emulator = Emulator::new();

    for (index, (case, extra, each, accepted)) in rows.iter().enumerate() {
        let created = emulator
            .ok(
                case,
                "/createNotificationRule",
                &create_body(
                    &format!("untag-multiplicity-{index}"),
                    &[("team", "dev"), ("kept", "yes")],
                ),
            )
            .await;
        let arn = string(&created, "Arn");

        // The distinct keys: the one the rule holds, plus `extra` the rule does not.
        let mut distinct = vec!["team".to_string()];
        distinct.extend((0..*extra).map(|n| format!("key-{n}")));
        let entries = repeated_keys(&distinct, *each);
        let borrowed: Vec<&str> = entries.iter().map(String::as_str).collect();

        let (status, body) = emulator
            .post(&untag_path(&arn, &borrowed), &json!({}))
            .await;
        let remaining = if *accepted {
            assert_eq!(
                status,
                200,
                "case {case:?}: {} distinct keys in {} entries must be accepted, got {status} with {body}",
                distinct.len(),
                entries.len()
            );
            // The key the request named left the rule; the one it did not name stayed.
            tag_map(&[("kept", "yes")])
        } else {
            assert_eq!(
                status,
                400,
                "case {case:?}: {} distinct keys must be refused, got {status} with {body}",
                distinct.len()
            );
            assert_eq!(
                error_code(&body),
                "LimitExceededException",
                "case {case:?}: got {body}"
            );
            let stated = message(&body);
            let expected = over_tag_limit_message();
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
            // A refused call removes nothing.
            tag_map(&[("kept", "yes"), ("team", "dev")])
        };

        let listed = emulator
            .ok(case, "/listTagsForResource", &json!({ "Arn": arn }))
            .await;
        assert_eq!(
            tags_of(&listed),
            remaining,
            "case {case:?}: expected {remaining:?}, got {listed}"
        );
    }
}

/// RULE: both tests a submitted set of tag keys is subject to are applied over that same
/// distinct set, in the one order — the count bound first, the reserved-prefix test after —
/// so the repeats a request carries cannot turn one refusal into the other: a request whose
/// entries are all one reserved key is the `ValidationException` for that key, and a request
/// naming more distinct keys than a rule holds is the bound's `LimitExceededException` even
/// when a reserved key travels among them.
///
/// The rows differ in the distinct keys named, how often each is named, and so in which
/// condition the set breaks.
#[tokio::test]
async fn repeats_do_not_change_which_refusal_a_set_of_keys_gets() {
    let max = codestar::state::MAX_TAGS_PER_RULE;

    // (case, distinct keys named, times each is named, the error code expected)
    let mut rows: Vec<(String, Vec<String>, usize, &str)> = vec![
        (
            "one reserved key named far past the bound".to_string(),
            vec!["aws:cost".to_string()],
            max + 1,
            "ValidationException",
        ),
        (
            "two reserved keys, each named the bound's worth of times".to_string(),
            vec!["aws:owner".to_string(), "aws:cost".to_string()],
            max,
            "ValidationException",
        ),
        (
            "a reserved key beside an ordinary one, both repeated".to_string(),
            vec!["team".to_string(), "aws:cost".to_string()],
            3,
            "ValidationException",
        ),
    ];
    // One past the bound in distinct keys, one of them reserved: the count is tested first,
    // so this is the bound's refusal and not the reserved key's.
    let mut over: Vec<String> = (0..max).map(|n| format!("key-{n}")).collect();
    over.push("aws:cost".to_string());
    rows.push((
        format!("{} distinct keys, one of them reserved", over.len()),
        over,
        1,
        "LimitExceededException",
    ));

    let emulator = Emulator::new();

    for (index, (case, distinct, each, expected_code)) in rows.iter().enumerate() {
        let created = emulator
            .ok(
                case,
                "/createNotificationRule",
                &create_body(&format!("untag-order-{index}"), &[("team", "dev")]),
            )
            .await;
        let arn = string(&created, "Arn");

        let entries = repeated_keys(distinct, *each);
        let borrowed: Vec<&str> = entries.iter().map(String::as_str).collect();
        let (status, body) = emulator
            .post(&untag_path(&arn, &borrowed), &json!({}))
            .await;

        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            *expected_code,
            "case {case:?}: expected {expected_code}, got {body}"
        );
        // The reserved refusal lists the submitted reserved keys in key order, without
        // repeats; the bound's refusal names nothing of the request.
        let expected = if *expected_code == "LimitExceededException" {
            over_tag_limit_message()
        } else {
            let mut listed: Vec<&str> = distinct
                .iter()
                .map(String::as_str)
                .filter(|key| key.starts_with("aws:"))
                .collect();
            listed.sort_unstable();
            reserved_message(&listed)
        };
        let stated = message(&body);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );

        // A refused call removes nothing.
        let listed = emulator
            .ok(case, "/listTagsForResource", &json!({ "Arn": arn }))
            .await;
        let want = tag_map(&[("team", "dev")]);
        assert_eq!(
            tags_of(&listed),
            want,
            "case {case:?}: a refused untag must leave {want:?}, got {listed}"
        );
    }
}
