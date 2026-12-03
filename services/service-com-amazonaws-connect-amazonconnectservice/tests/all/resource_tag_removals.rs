// SPDX-License-Identifier: CC0-1.0

//! `UntagResource` end to end over HTTP through the same `MultiServiceRouter` the emulator
//! serves with.
//!
//! RULE under test: the call REMOVES the keys its `tagKeys` names from the tags of the
//! resource its `resourceArn` names — whichever kind of Connect resource that ARN names —
//! and changes nothing else: a key the resource carries is dropped with the value it held,
//! a key it does not carry is not there to remove (so the call is served and stores the
//! same map), and a key the request does not name keeps the value it had. The map left
//! behind is what every later read of that resource reports, and removing every key leaves
//! an untagged resource rather than no resource. An ARN no stored resource carries names
//! nothing to untag, so it is refused with this service's single not-found error and
//! nothing is written.
//!
//! Every suite asserts that rule over a TABLE rather than one recorded call. The rows
//! differ along what the rule generalises over: the KIND of resource the ARN names (the
//! instance, a queue, a flow, an hours of operation and an integration association inside
//! it, a claimed phone number), the relation between the stored keys and the requested
//! ones (disjoint, a subset, all of them, a repeat of the same call, a key differing only
//! in case), the COUNT and FORM of the keys (one key, a duplicate of one key, the modelled
//! maximum of 50, a key using the punctuation its modelled pattern allows), and the reason
//! an ARN resolves to nothing.

use std::collections::BTreeMap;

use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde_json::{json, Value};

use super::harness::{
    connect_managed, expected, label, queue_with_tags, tag_map, tag_map_keys, tag_map_want,
    tags_of, Answer, Connect, ABSENT_ID, FLOW_CONTENT, RESOURCE_NOT_FOUND, TAG_MAP_MAXIMUM,
};

/// A key made only of the punctuation `TagKey`'s pattern admits: letters, numbers, spaces
/// and `_.:/=+-@` (`smithy_query(query="shape",shape="TagKey")`).
const PUNCTUATED_KEY: &str = "cost.center/eu=west_1:a+b-c@d";

/// One `tagKeys` value as a query component: everything outside the alphanumerics travels
/// percent-encoded, so a key carrying `+`, `=`, `/` or `:` reaches the handler spelled as
/// the caller wrote it rather than as the query grammar would read it.
fn query_value(value: &str) -> String {
    utf8_percent_encode(value, NON_ALPHANUMERIC).to_string()
}

impl Connect {
    /// `UntagResource`: `DELETE /tags/{resourceArn}`, whose modelled `tagKeys` list travels
    /// as one repetition of the `tagKeys` query parameter per key.
    async fn untag_resource(&self, resource_arn: &str, tag_keys: &[&str]) -> Answer {
        let query = tag_keys
            .iter()
            .map(|key| format!("tagKeys={}", query_value(key)))
            .collect::<Vec<_>>()
            .join("&");
        self.send_answer(
            "DELETE",
            &format!("/tags/{}?{query}", label(resource_arn)),
            None,
        )
        .await
    }

    /// `UntagResource`, asserting the call was served.
    async fn untag_resource_ok(&self, case: &str, resource_arn: &str, tag_keys: &[&str]) {
        let answer = self.untag_resource(resource_arn, tag_keys).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200 from UntagResource {tag_keys:?}, got {} {}",
            answer.status, answer.body
        );
    }

    /// The tags `ListTagsForResource` reports for an ARN, as a plain map — `None` when the
    /// resource exists and carries no tags at all.
    async fn tags_now(&self, case: &str, resource_arn: &str) -> Option<BTreeMap<String, String>> {
        let listed = self.list_tags_for_resource(resource_arn).await;
        assert_eq!(
            listed.status, 200,
            "case {case:?}: expected HTTP 200 from ListTagsForResource, got {} {}",
            listed.status, listed.body
        );
        tags_of(&listed)
    }
}

/// One row of the resource-kind table: the case, the ARN of the resource it names, the
/// keys the call removes, and the map a later read should then report (`None` for a
/// resource left untagged).
type KindRow<'a> = (
    &'a str,
    &'a String,
    Vec<&'a str>,
    Option<BTreeMap<String, String>>,
);

/// RULE: the keys the call removes are gone from every later read of that resource, and the
/// keys it does not name are still there — for every kind of resource an ARN can name.
///
/// The rows cross the resource kinds with the forms of the removal: one key of several, the
/// punctuated key beside an empty value, every key a resource carries (the modelled list
/// maximum of 50 at once), and a key the resource never carried.
#[tokio::test]
async fn the_keys_removed_are_gone_from_every_later_read() {
    let connect = Connect::new();
    let (instance_id, instance_arn) = connect
        .create_instance(json!({
            "IdentityManagementType": "CONNECT_MANAGED",
            "InstanceAlias": "tag-removals",
            "InboundCallsEnabled": true,
            "OutboundCallsEnabled": true,
            "Tags": { "env": "prod", "team": "voice" },
        }))
        .await;

    let queue_arn = connect
        .queue_arn(
            &instance_id,
            queue_with_tags(
                "support",
                json!({ "env": "prod", "team": "voice", "tier": "gold" }),
            ),
        )
        .await;
    let flow_arn = connect
        .contact_flow_arn(
            &instance_id,
            json!({
                "Name": "greeting",
                "Type": "CONTACT_FLOW",
                "Content": FLOW_CONTENT,
                "Tags": { "owner": "", PUNCTUATED_KEY: "1" },
            }),
        )
        .await;
    let hours_arn = connect
        .hours_of_operation_arn(
            &instance_id,
            json!({
                "Name": "always",
                "TimeZone": "UTC",
                "Config": [{
                    "Day": "MONDAY",
                    "StartTime": { "Hours": 0, "Minutes": 0 },
                    "EndTime": { "Hours": 23, "Minutes": 59 },
                }],
                "Tags": tag_map(TAG_MAP_MAXIMUM),
            }),
        )
        .await;
    let number_arn = connect
        .claimed_phone_number_arn(&instance_id, json!({ "line": "main" }))
        .await;
    let association = connect
        .send_answer(
            "PUT",
            &format!("/instance/{instance_id}/integration-associations"),
            Some(json!({
                "IntegrationType": "VOICE_ID",
                "IntegrationArn": "arn:aws:voiceid:us-east-1:000000000000:domain/EXAMPLE1234567890",
                "Tags": { "env": "staging", "team": "voice" },
            })),
        )
        .await;
    assert_eq!(
        association.status, 200,
        "CreateIntegrationAssociation: got {} {}",
        association.status, association.body
    );
    let association_arn = association.body["IntegrationAssociationArn"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "CreateIntegrationAssociation answers an IntegrationAssociationArn, got {}",
                association.body
            )
        })
        .to_string();

    // The whole map of a resource carrying the modelled maximum, removed in one call: 50
    // is also the maximum the modelled `TagKeyList` admits.
    let every_key = tag_map_keys(TAG_MAP_MAXIMUM);
    let every_key: Vec<&str> = every_key.iter().map(String::as_str).collect();

    let rows: Vec<KindRow<'_>> = vec![
        (
            "the instance itself, one of its two keys removed",
            &instance_arn,
            vec!["team"],
            Some(expected(&[("env", "prod")])),
        ),
        (
            "a queue, two of its three keys removed",
            &queue_arn,
            vec!["env", "tier"],
            Some(expected(&[("team", "voice")])),
        ),
        (
            "a flow, the punctuated key removed beside an empty value kept",
            &flow_arn,
            vec![PUNCTUATED_KEY],
            Some(expected(&[("owner", "")])),
        ),
        (
            "an hours of operation, the modelled maximum removed in one call",
            &hours_arn,
            every_key,
            None,
        ),
        (
            "a claimed phone number, a key it never carried removed",
            &number_arn,
            vec!["absent"],
            Some(expected(&[("line", "main")])),
        ),
        (
            "an integration association, one of its two keys removed",
            &association_arn,
            vec!["env"],
            Some(expected(&[("team", "voice")])),
        ),
    ];

    for (case, arn, keys, _) in &rows {
        connect.untag_resource_ok(case, arn, keys).await;
    }

    // Every resource is untagged before anything is read back, so a row also shows that
    // untagging one resource leaves the others alone.
    for (case, arn, _, want) in &rows {
        let actual = connect.tags_now(case, arn).await;
        assert_eq!(
            actual.as_ref(),
            want.as_ref(),
            "case {case:?}: expected {want:?}, got {actual:?}"
        );
    }

    // The resources' OWN readers report the same tags: the tagging plane edits the one map
    // each record carries, not a second copy beside it.
    let instance = connect
        .send_answer("GET", &format!("/instance/{instance_id}"), None)
        .await;
    assert_eq!(
        instance.body["Instance"]["Tags"],
        json!({ "env": "prod" }),
        "DescribeInstance reports the tags UntagResource left, got {}",
        instance.body
    );
    let queue_id = queue_arn
        .rsplit('/')
        .next()
        .expect("a queue ARN ends in its id")
        .to_string();
    let queue = connect
        .send_answer("GET", &format!("/queues/{instance_id}/{queue_id}"), None)
        .await;
    assert_eq!(
        queue.body["Queue"]["Tags"],
        json!({ "team": "voice" }),
        "DescribeQueue reports the tags UntagResource left, got {}",
        queue.body
    );
    // A resource whose every key was removed is an UNTAGGED resource, not a gone one: its
    // own reader reports no `Tags` member, the same way a resource created without tags does.
    let hours_id = hours_arn
        .rsplit('/')
        .next()
        .expect("an hours-of-operation ARN ends in its id")
        .to_string();
    let hours = connect
        .send_answer(
            "GET",
            &format!("/hours-of-operations/{instance_id}/{hours_id}"),
            None,
        )
        .await;
    assert_eq!(
        hours.status, 200,
        "DescribeHoursOfOperation still resolves the untagged resource, got {} {}",
        hours.status, hours.body
    );
    assert_eq!(
        hours.body["HoursOfOperation"].get("Tags"),
        None,
        "a resource whose every key was removed reports no Tags member, got {}",
        hours.body
    );
}

/// One row of the removal table: the case, the map the queue is created with, the keys the
/// call names, and the map a later read should then report (`None` for an untagged one).
type RemovalRow<'a> = (
    &'a str,
    Value,
    Vec<String>,
    Option<BTreeMap<String, String>>,
);

/// RULE (the removal itself): the call removes exactly the keys it names. A key the
/// resource carries is dropped, a key it does not carry is not there to remove, a key the
/// request does not name is left as it was — so repeating the same call leaves exactly the
/// same tags stored.
///
/// Each row starts a queue of its own at the stored map it names, so the rows differ only
/// along the relation between that map and the requested keys: disjoint, a subset, all of
/// them, a key repeated inside one request, a key differing from a stored one only in case,
/// and the modelled maximum of 50 keys at once.
#[tokio::test]
async fn untagging_removes_exactly_the_keys_the_request_names() {
    let connect = Connect::new();
    let (instance_id, _) = connect.create_instance(connect_managed("removals")).await;

    let rows: Vec<RemovalRow<'_>> = vec![
        (
            "a key the resource does not carry removes nothing",
            json!({ "env": "prod" }),
            vec!["team".to_string()],
            Some(expected(&[("env", "prod")])),
        ),
        (
            "one key of several is dropped and the others stay",
            json!({ "env": "prod", "team": "voice", "owner": "ops" }),
            vec!["team".to_string()],
            Some(expected(&[("env", "prod"), ("owner", "ops")])),
        ),
        (
            "every key a resource carries leaves it untagged",
            json!({ "env": "prod", "team": "voice" }),
            vec!["env".to_string(), "team".to_string()],
            None,
        ),
        (
            "a mix of a stored key and one that was never stored",
            json!({ "env": "prod", "team": "voice" }),
            vec!["team".to_string(), "absent".to_string()],
            Some(expected(&[("env", "prod")])),
        ),
        (
            "the same key named twice in one request",
            json!({ "env": "prod", "team": "voice" }),
            vec!["team".to_string(), "team".to_string()],
            Some(expected(&[("env", "prod")])),
        ),
        (
            "a key differing from a stored one only in case leaves it alone",
            json!({ "env": "prod" }),
            vec!["Env".to_string(), "ENV".to_string()],
            Some(expected(&[("env", "prod")])),
        ),
        (
            "a punctuated key is removed as given",
            json!({ PUNCTUATED_KEY: "1", "env": "prod" }),
            vec![PUNCTUATED_KEY.to_string()],
            Some(expected(&[("env", "prod")])),
        ),
        (
            "the modelled maximum of keys, removed from the map that holds them",
            tag_map(TAG_MAP_MAXIMUM),
            tag_map_keys(TAG_MAP_MAXIMUM),
            None,
        ),
        (
            "the modelled maximum of keys, only the first of them stored",
            json!({ "key0": "value0", "env": "prod" }),
            tag_map_keys(TAG_MAP_MAXIMUM),
            Some(expected(&[("env", "prod")])),
        ),
        (
            "a single key removed from the modelled maximum",
            tag_map(TAG_MAP_MAXIMUM),
            vec!["key0".to_string()],
            Some(
                tag_map_want(TAG_MAP_MAXIMUM)
                    .into_iter()
                    .filter(|(key, _)| key != "key0")
                    .collect(),
            ),
        ),
    ];

    for (index, (case, stored, remove, want)) in rows.into_iter().enumerate() {
        let name = format!("removal-{index}");
        let arn = connect
            .queue_arn(&instance_id, queue_with_tags(&name, stored))
            .await;
        let keys: Vec<&str> = remove.iter().map(String::as_str).collect();

        connect.untag_resource_ok(case, &arn, &keys).await;
        let actual = connect.tags_now(case, &arn).await;
        assert_eq!(
            actual.as_ref(),
            want.as_ref(),
            "case {case:?}: expected {want:?}, got {actual:?}"
        );

        // Removing the same keys again is the same state: the call removes the keys it
        // names rather than failing for one that is already gone.
        connect.untag_resource_ok(case, &arn, &keys).await;
        let repeated = connect.tags_now(case, &arn).await;
        assert_eq!(
            repeated.as_ref(),
            want.as_ref(),
            "case {case:?}: repeating the call still expects {want:?}, got {repeated:?}"
        );
    }
}

/// RULE: an ARN no stored resource carries names nothing to untag, so the call is refused
/// with this service's one not-found error (HTTP 404, `ResourceNotFoundException`,
/// `Resource not found`) — whatever makes it resolve to nothing — and the refusal writes
/// nothing, for that ARN or for the resources that do exist.
#[tokio::test]
async fn untagging_an_arn_that_names_no_stored_resource_is_refused_as_not_found() {
    let connect = Connect::new();
    let (instance_id, instance_arn) = connect
        .create_instance(json!({
            "IdentityManagementType": "SAML",
            "InstanceAlias": "untag-refusals",
            "InboundCallsEnabled": true,
            "OutboundCallsEnabled": true,
            "Tags": { "env": "prod" },
        }))
        .await;

    // A queue that exists and is then deleted: its ARN named a resource until the delete
    // retired it, which is the same answer as one that never existed.
    let retired_queue = connect
        .queue_arn(
            &instance_id,
            queue_with_tags("retired", json!({ "env": "prod" })),
        )
        .await;
    let retired_id = retired_queue
        .rsplit('/')
        .next()
        .expect("a queue ARN ends in its id")
        .to_string();
    let deleted = connect
        .send_answer(
            "DELETE",
            &format!("/queues/{instance_id}/{retired_id}"),
            None,
        )
        .await;
    assert_eq!(
        deleted.status, 200,
        "DeleteQueue {retired_id}: got {} {}",
        deleted.status, deleted.body
    );

    let rows: Vec<(&str, String)> = vec![
        (
            "an instance ARN of an id never minted",
            format!("arn:aws:connect:us-east-1:000000000000:instance/{ABSENT_ID}"),
        ),
        (
            "a queue ARN under a live instance, with an unknown queue id",
            format!("{instance_arn}/queue/{ABSENT_ID}"),
        ),
        (
            "a flow ARN under a live instance, with an unknown flow id",
            format!("{instance_arn}/contact-flow/{ABSENT_ID}"),
        ),
        (
            "an hours-of-operation ARN under a live instance, unknown id",
            format!("{instance_arn}/operating-hours/{ABSENT_ID}"),
        ),
        (
            "a phone-number ARN this account never claimed",
            format!("arn:aws:connect:us-east-1:000000000000:phone-number/{ABSENT_ID}"),
        ),
        (
            "another service's ARN",
            format!("arn:aws:lex:us-east-1:000000000000:bot/{ABSENT_ID}"),
        ),
        (
            "the live instance's identifier rather than its ARN",
            instance_id.clone(),
        ),
        (
            "the live instance's ARN with another segment after it",
            format!("{instance_arn}/not-a-resource-kind/{ABSENT_ID}"),
        ),
        ("a queue a delete retired", retired_queue.clone()),
    ];

    for (case, arn) in &rows {
        assert_ne!(
            arn, &instance_arn,
            "case {case:?}: the row has to name a resource the store does not hold"
        );
        let answer = connect.untag_resource(arn, &["env"]).await;
        assert_eq!(
            answer.status, 404,
            "case {case:?}: expected HTTP 404, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code, "ResourceNotFoundException",
            "case {case:?}: expected error code ResourceNotFoundException, got {:?} {}",
            answer.error_code, answer.body
        );
        let message = answer.body["Message"].as_str().unwrap_or_default();
        assert_eq!(
            message, RESOURCE_NOT_FOUND,
            "case {case:?}: expected message {RESOURCE_NOT_FOUND:?}, got {message:?}"
        );
    }

    // A refused call stored nothing: the ARN it named still names nothing, and the
    // instance that IS there carries exactly the tags it was created with.
    for (case, arn) in &rows {
        let listed = connect.list_tags_for_resource(arn).await;
        assert_eq!(
            listed.status, 404,
            "case {case:?}: the refused ARN still names no resource, got {} {}",
            listed.status, listed.body
        );
    }
    let want = expected(&[("env", "prod")]);
    let actual = connect.tags_now("the live instance", &instance_arn).await;
    assert_eq!(
        actual.as_ref(),
        Some(&want),
        "the refusals left the live instance's tags alone: expected {want:?}, got {actual:?}"
    );
}
