// SPDX-License-Identifier: CC0-1.0

//! The tag-key namespace Amazon Connect keeps for its OWN tags, over every entry point of
//! this service that writes a caller-supplied tag map.
//!
//! RULE under test: a tag key the caller supplies may not lie in the namespace the modelled
//! `TagKey` excludes — the leading `aws:` of its `@pattern`'s negative lookahead
//! (`smithy_query(query="shape",shape="TagKey")` ->
//! `^(?!aws:)[\p{L}\p{Z}\p{N}_.:/=+\-@]*$`), matched without regard to case — so a request
//! naming one is refused WHOLE: HTTP 400 under the wire code the tagging tier answers
//! (`BadRequestException`) with one fixed sentence that quotes nothing the caller sent, and
//! not one key of that request is applied, not even the legal keys beside the reserved one.
//! A key that merely begins with those letters without the `:`, or that carries the prefix
//! somewhere other than at the start, is outside the namespace and is the caller's to use.
//!
//! Every suite asserts that rule over a TABLE rather than the one recorded call. The rows
//! differ along what the rule generalises over: the CASE the prefix is spelled in, what
//! follows it (nothing, a word, punctuation, a space), the POSITION of the reserved key in
//! the request's map and how many legal keys travel beside it, the near misses the prefix
//! test must not catch, and — for the all-or-nothing half — the ENTRY POINT the map arrives
//! through: `TagResource` and each implemented create that takes a `Tags` member.

use serde_json::{json, Map, Value};
use service_com_amazonaws_connect_amazonconnectservice::state as connect_state;

use super::harness::{label, tags_of, Answer, Connect, ABSENT_ID, FLOW_CONTENT};

/// The sentence a request naming a tag key in the reserved namespace is refused with: fixed
/// text, naming neither the key nor the member it arrived under. Written out here rather
/// than read back out of the implementation, so this suite pins the wording itself.
const RESERVED_KEY_WORDING: &str =
    "Invalid tag key. Customers cannot set tag keys starting with aws: (case insensitive)";

/// The wire error code that refusal travels under — a name this service's model declares for
/// no shape, which is why it is pinned here.
const RESERVED_KEY_CODE: &str = "BadRequestException";

/// The reserved prefix itself, as the rule's own sentence spells it.
const RESERVED_PREFIX: &str = "aws:";

/// A legal key that travels in the same request as a reserved one, so each row also shows
/// that the refusal is all-or-nothing: this key must never be stored.
const COMPANION_KEY: &str = "sim2real-companion";

/// A legal neighbour of the reserved prefix: it matches `TagKey`'s pattern, so it is the
/// caller's to use and is what the "same request, legal key" rows carry.
const NEIGHBOUR_KEY: &str = "awsx:stage";

/// Tag keys inside the reserved namespace, spanning what the rule generalises over: the case
/// spellings its own sentence says it ignores, and what follows the prefix (nothing, a word,
/// the punctuation `TagKey`'s pattern admits, a space — `\p{Z}` is in that pattern's
/// character class, so such a key breaks the namespace rule and nothing else). Every one is
/// inside `TagKey`'s `@length` (min 1, max 128), so a refusal of one is the namespace rule
/// rather than a bound.
fn reserved_keys() -> Vec<(&'static str, String)> {
    vec![
        ("the prefix alone", "aws:".to_string()),
        ("a key under the prefix", "aws:stage".to_string()),
        (
            "a key a generator would mint under it",
            "aws:cloudformation:stack-name".to_string(),
        ),
        ("the prefix in upper case", "AWS:stage".to_string()),
        ("the prefix in mixed case", "Aws:CreatedBy".to_string()),
        ("the prefix in alternating case", "aWs:stage".to_string()),
        (
            "the prefix followed by punctuation the pattern admits",
            "aws:cost.center/eu=west-1@acct".to_string(),
        ),
        ("the prefix followed by a space", "aws: stage".to_string()),
        (
            "the longest key the length maximum admits",
            format!("aws:{}", "k".repeat(124)),
        ),
    ]
}

/// Tag keys OUTSIDE that namespace which the prefix test must not catch: the prefix without
/// its colon, keys that merely begin with those letters, the prefix somewhere other than at
/// the start, the prefix behind a character, a key shorter than the prefix, one whose first
/// character is multi-byte (`\p{L}` admits those), and a key with no relation to it.
fn allowed_keys() -> Vec<(&'static str, &'static str)> {
    vec![
        ("the prefix without its colon", "aws"),
        ("the letters with another letter after them", NEIGHBOUR_KEY),
        ("a word beginning with those letters", "awsome"),
        ("that word in upper case", "AWSOME"),
        ("the prefix not at the start", "my-aws:thing"),
        ("the prefix behind one space", " aws:stage"),
        ("a key shorter than the prefix", "a"),
        ("a key whose first character is multi-byte", "日本aws:x"),
        ("a key with no relation to it", "owner"),
    ]
}

/// The maps a reserved key is sent in, spanning its POSITION and the company it keeps: the
/// reserved key alone, beside one legal key, and among several. The keys of a JSON object are
/// unordered on the wire, so what a row varies is how many legal keys the same request
/// carries — each of which must be left unapplied.
fn request_maps(reserved: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("the reserved key alone", json!({ reserved: "refused" })),
        (
            "the reserved key beside one legal key",
            json!({ COMPANION_KEY: "refused-with-it", reserved: "refused" }),
        ),
        (
            "the reserved key among several legal keys",
            json!({
                COMPANION_KEY: "refused-with-it",
                "env": "prod",
                "team": "voice",
                reserved: "refused",
            }),
        ),
    ]
}

/// A one-entry tag map, built without the `json!` macro so the key can be a value a row
/// computed.
fn one_tag(key: &str, value: &str) -> Value {
    let mut map = Map::new();
    map.insert(key.to_string(), json!(value));
    Value::Object(map)
}

/// `TagResource`: `POST /tags/{resourceArn}`, whose body carries the modelled `tags` map.
async fn tag_resource(connect: &Connect, resource_arn: &str, tags: Value) -> Answer {
    connect
        .send_answer(
            "POST",
            &format!("/tags/{}", label(resource_arn)),
            Some(json!({ "tags": tags })),
        )
        .await
}

/// The text of an answered failure, whichever of the two keys this service's stacks carry it
/// in.
fn sentence_of(answer: &Answer) -> String {
    answer
        .body
        .get("Message")
        .or_else(|| answer.body.get("message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Assert `answer` is the one refusal of this class: the status, the wire code, the fixed
/// sentence, and nothing of `key` beyond the prefix the sentence itself names.
fn assert_reserved_key_refusal(case: &str, key: &str, answer: &Answer) {
    assert_eq!(
        answer.status, 400,
        "case {case:?}: expected HTTP 400, got {} {}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code, RESERVED_KEY_CODE,
        "case {case:?}: expected the wire code {RESERVED_KEY_CODE:?}, got {:?} {}",
        answer.error_code, answer.body
    );
    let actual = sentence_of(answer);
    assert_eq!(
        actual, RESERVED_KEY_WORDING,
        "case {case:?}: expected {RESERVED_KEY_WORDING:?}, got {actual:?}"
    );
    // The sentence is fixed text: the offending key is not echoed. Everything after the
    // prefix is the caller's own, so none of it may appear in the answer.
    let beyond_the_prefix = key.get(RESERVED_PREFIX.len()..).unwrap_or_default();
    assert!(
        beyond_the_prefix.is_empty() || !answer.body.to_string().contains(beyond_the_prefix),
        "case {case:?}: the refusal quotes nothing the caller sent, got {}",
        answer.body
    );
}

/// RULE: a reserved key refuses the whole `TagResource` request — every case spelling, every
/// suffix, in every position and with any number of legal keys beside it — and the
/// resource's stored tags are exactly what they were before the call.
#[tokio::test]
async fn a_reserved_tag_key_refuses_the_whole_tag_request() {
    let connect = Connect::new();
    let (_, instance_arn) = connect
        .create_instance(json!({
            "IdentityManagementType": "CONNECT_MANAGED",
            "InstanceAlias": "reserved-tag-keys",
            "InboundCallsEnabled": true,
            "OutboundCallsEnabled": false,
            "Tags": { "sim2real": "instance-tag-prefix" },
        }))
        .await;

    // The legal neighbour of the reserved prefix, stored first: the baseline every refused
    // call below must leave untouched.
    let control = tag_resource(&connect, &instance_arn, one_tag(NEIGHBOUR_KEY, "control")).await;
    assert_eq!(
        control.status, 200,
        "{NEIGHBOUR_KEY} is outside the reserved namespace: got {} {}",
        control.status, control.body
    );
    let listed = connect.list_tags_for_resource(&instance_arn).await;
    let baseline = tags_of(&listed).expect("the instance carries the tags it was given");

    for (key_case, key) in reserved_keys() {
        for (map_case, tags) in request_maps(&key) {
            let case = format!("{key_case}, {map_case}");
            let answer = tag_resource(&connect, &instance_arn, tags).await;
            assert_reserved_key_refusal(&case, &key, &answer);

            // All or nothing: neither the reserved key nor the legal keys beside it landed.
            let listed = connect.list_tags_for_resource(&instance_arn).await;
            let stored = tags_of(&listed).expect("the instance still carries its tags");
            assert_eq!(
                stored, baseline,
                "case {case:?}: expected the stored tags to be unchanged ({baseline:?}), got \
                 {stored:?}"
            );
        }
    }
}

/// RULE (the other side of the same line): a key that is not in the reserved namespace is
/// the caller's to use, so it is stored and read back — including keys that merely begin
/// with those letters or carry the prefix away from the start.
#[tokio::test]
async fn a_key_outside_the_reserved_namespace_is_stored_and_read_back() {
    let connect = Connect::new();
    let (_, instance_arn) = connect
        .create_instance(json!({
            "IdentityManagementType": "CONNECT_MANAGED",
            "InstanceAlias": "allowed-tag-keys",
            "InboundCallsEnabled": true,
            "OutboundCallsEnabled": false,
        }))
        .await;

    let mut want: Vec<(&str, String)> = Vec::new();
    for (case, key) in allowed_keys() {
        let value = format!("value-for-{case}");
        let answer = tag_resource(&connect, &instance_arn, one_tag(key, &value)).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200 for the key {key:?}, got {} {}",
            answer.status, answer.body
        );
        want.push((key, value));

        // Every key stored so far is still stored: a later legal key does not displace one.
        let listed = connect.list_tags_for_resource(&instance_arn).await;
        let stored = tags_of(&listed).expect("the instance carries the tags it was given");
        for (stored_key, stored_value) in &want {
            let actual = stored.get(*stored_key);
            assert_eq!(
                actual.map(String::as_str),
                Some(stored_value.as_str()),
                "case {case:?}: expected {stored_key:?} to be stored as {stored_value:?}, got \
                 {actual:?}"
            );
        }
    }
}

/// How many records of each kind that carries a caller-supplied tag map the store holds,
/// counted through this service's own state so a refused create cannot hide a record behind
/// a reader that does not report it.
fn stored_record_counts(connect: &Connect, instance_id: &str) -> [usize; 6] {
    let state = connect_state::service_state(connect.engine())
        .expect("the shared in-memory engine carries this service's store");
    let store = state.lock();
    let instance = store
        .instances
        .get(instance_id)
        .unwrap_or_else(|| panic!("the store holds the instance {instance_id}"));
    [
        store.instances.len(),
        store.phone_numbers.len(),
        instance.queues.len(),
        instance.contact_flows.len(),
        instance.hours_of_operations.len(),
        instance.integration_associations.len(),
    ]
}

/// RULE (the same one, at every entry point): each implemented create that takes a
/// caller-supplied `Tags` member judges the reserved namespace the same way, and a request
/// naming a reserved key creates NOTHING.
///
/// The rows span the entry points rather than the key forms (the suites above span those):
/// the instance itself, a queue, a flow, an hours of operation and an integration
/// association inside it, and a claimed phone number — every kind of resource this service's
/// tagging plane resolves.
#[tokio::test]
async fn every_create_that_takes_a_tag_map_judges_the_same_reserved_namespace() {
    let connect = Connect::new();
    let (instance_id, _) = connect
        .create_instance(json!({
            "IdentityManagementType": "CONNECT_MANAGED",
            "InstanceAlias": "reserved-tag-keys-on-create",
            "InboundCallsEnabled": true,
            "OutboundCallsEnabled": false,
        }))
        .await;

    // A number the inventory advertises, so the `ClaimPhoneNumber` row is past every other
    // check its handler makes and reaches the tag-key rule on its own merits.
    let search = connect
        .send_answer(
            "POST",
            "/phone-number/search-available",
            Some(json!({
                "InstanceId": instance_id,
                "PhoneNumberCountryCode": "US",
                "PhoneNumberType": "TOLL_FREE",
            })),
        )
        .await;
    assert_eq!(
        search.status, 200,
        "SearchAvailablePhoneNumbers: got {} {}",
        search.status, search.body
    );
    let number = search.body["AvailableNumbersList"][0]["PhoneNumber"]
        .as_str()
        .unwrap_or_else(|| panic!("the search advertises a number, got {}", search.body))
        .to_string();

    let before = stored_record_counts(&connect, &instance_id);

    // `(the operation, its method, its path, its body apart from the tag map)`. Each body is
    // one the operation serves when its tags are legal — which the last loop below shows —
    // so a refusal here is the tag-key rule and nothing else about the request.
    let rows: Vec<(&str, &str, String, Value)> = vec![
        (
            "CreateInstance",
            "PUT",
            "/instance".to_string(),
            json!({
                "IdentityManagementType": "CONNECT_MANAGED",
                "InstanceAlias": "never-created",
                "InboundCallsEnabled": true,
                "OutboundCallsEnabled": false,
            }),
        ),
        (
            "CreateQueue",
            "PUT",
            format!("/queues/{instance_id}"),
            json!({ "Name": "never-created", "HoursOfOperationId": ABSENT_ID }),
        ),
        (
            "CreateContactFlow",
            "PUT",
            format!("/contact-flows/{instance_id}"),
            json!({ "Name": "never-created", "Type": "CONTACT_FLOW", "Content": FLOW_CONTENT }),
        ),
        (
            "CreateHoursOfOperation",
            "PUT",
            format!("/hours-of-operations/{instance_id}"),
            json!({
                "Name": "never-created",
                "TimeZone": "UTC",
                "Config": [{
                    "Day": "MONDAY",
                    "StartTime": { "Hours": 0, "Minutes": 0 },
                    "EndTime": { "Hours": 23, "Minutes": 59 },
                }],
            }),
        ),
        (
            "CreateIntegrationAssociation",
            "PUT",
            format!("/instance/{instance_id}/integration-associations"),
            json!({
                "IntegrationType": "MESSAGE_PROCESSOR",
                "IntegrationArn": "arn:aws:lambda:us-east-1:000000000000:function:never-created",
            }),
        ),
        (
            "ClaimPhoneNumber",
            "POST",
            "/phone-number/claim".to_string(),
            json!({ "InstanceId": instance_id, "PhoneNumber": number }),
        ),
    ];

    for (operation, method, path, base) in &rows {
        // One reserved key of each case spelling, so every entry point judges ONE rule
        // rather than a per-operation spelling of it.
        for (key_case, key) in [
            ("the prefix in lower case", "aws:stage"),
            ("the prefix in upper case", "AWS:stage"),
            ("the prefix in mixed case", "Aws:stage"),
        ] {
            let case = format!("{operation} with {key_case}");
            let mut body = base.clone();
            body.as_object_mut().expect("a body of members").insert(
                "Tags".to_string(),
                json!({ COMPANION_KEY: "refused-with-it", key: "refused" }),
            );
            let answer = connect.send_answer(method, path, Some(body)).await;
            assert_reserved_key_refusal(&case, key, &answer);

            let after = stored_record_counts(&connect, &instance_id);
            assert_eq!(
                after, before,
                "case {case:?}: a refused create stores nothing, expected the record counts \
                 {before:?}, got {after:?}"
            );
        }
    }

    // The same bodies carrying a key just OUTSIDE the namespace are served, so the rows
    // above were refused for their tag key and not for anything else they carry.
    for (operation, method, path, base) in &rows {
        let mut body = base.clone();
        body.as_object_mut()
            .expect("a body of members")
            .insert("Tags".to_string(), one_tag(NEIGHBOUR_KEY, "control"));
        let answer = connect.send_answer(method, path, Some(body)).await;
        assert_eq!(
            answer.status, 200,
            "case {operation:?}: the same body with a legal tag key is served, got {} {}",
            answer.status, answer.body
        );
    }
}
