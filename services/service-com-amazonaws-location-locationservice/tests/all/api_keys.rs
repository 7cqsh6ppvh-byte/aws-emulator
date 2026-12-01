// SPDX-License-Identifier: CC0-1.0

//! The API KEY plane of this service, end to end over the wire: `CreateKey`, `DescribeKey`
//! and `DeleteKey`.
//!
//! Every call goes through the shared harness (`crate::harness`), so each one is a separate
//! HTTP request against one shared engine: what a read reports was PERSISTED by the create,
//! not echoed back inside one handler.
//!
//! RULE under test: a create of a named control-plane resource persists the resource under
//! the `KeyName` the request states and mints the key's own secret VALUE, so the read of that
//! name reports back exactly what the create stored — the ARN built around the name, the
//! restrictions and the description it carried, its tags and the instants the create recorded
//! — a second create of the same name is a `ConflictException`, and the delete retires the
//! name so every later call that resolves it is refused with `ResourceNotFoundException`
//! (HTTP 404, the `x-amzn-errortype` header naming the shape).
//!
//! The table spans what the rule generalises over: the punctuation and the lengths
//! `ResourceName` admits (`@length 1..100`, `^[-._\w]+$`, so a single character and the
//! 100-character bound are both rows), which expiry form the request states (`ExpireTime`,
//! `NoExpiry`, or neither — a key that never expires), how broad the restrictions are, and
//! whether the key carries a description or tags.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, emulator, iso_millis, millis_of, wire_time, Answer, ACCOUNT, REGION};

/// Where the API keys of an account are bound (`CreateKey`'s own `@http` URI), and the
/// resource path the ARN built for one carries — the path this service's own state module
/// names, read off the member doc that documents the format
/// (`CreateKeyResponse$KeyArn`: "arn:aws:geo:region:account-id:key/ExampleKey").
const KEYS_PATH: &str = "/metadata/v0/keys";
const KEY_ARN_PATH: &str =
    service_com_amazonaws_location_locationservice::state::API_KEY_ARN_PATH;

/// The instant a key created with `NoExpiry` reports as its expiry: the last instant the ISO
/// 8601 `date-time` form this model's timestamps are rendered in can spell, which is what
/// `DescribeKeyResponse$ExpireTime` — a REQUIRED member — answers for a key that has none.
const NO_EXPIRY_INSTANT: &str = "9999-12-31T23:59:59Z";

/// How many characters a minted key value carries. The modelled `ApiKey` shape bounds the
/// value at 1000 characters and fixes no form for it, so the length is this emulator's, and
/// it is asserted so a value cut from a secret cannot silently become a short one.
const MINTED_KEY_CHARACTERS: usize = 64;

/// One row: the key a create states, and what the read must report back for it.
struct Case {
    case: &'static str,
    /// The name the row creates. `String` because one row is built to the published bound.
    name: String,
    /// The expiry the request states, as `(member, value)` — or `None` for a request that
    /// names no expiry at all.
    expiry: Option<(&'static str, Value)>,
    /// The instant the read must report as the key's expiry.
    expire_time: &'static str,
    /// The restrictions the request states, which the read must report back.
    restrictions: Value,
    /// The description the request states, or `None` for a key created without one.
    description: Option<&'static str>,
    /// The tags it is created with.
    tags: &'static [(&'static str, &'static str)],
}

/// The table. Each row differs from the others along the name's shape, the expiry form, the
/// breadth of the restrictions, and whether the key carries a description or tags.
fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "a key scoped to one map, with an expiry instant and tags",
            name: "browser-key.1".to_string(),
            expiry: Some(("ExpireTime", wire_time("2031-01-02T03:04:05.678Z"))),
            expire_time: "2031-01-02T03:04:05.678Z",
            restrictions: json!({
                "AllowActions": ["geo:GetMap*"],
                "AllowResources": [format!("arn:aws:geo:{REGION}:{ACCOUNT}:map/ExampleMap")],
            }),
            description: Some("the key a browser client presents"),
            tags: &[("env", "staging"), ("team", "maps")],
        },
        Case {
            case: "a key with no expiry at all, several actions and no tags",
            name: "A_b-c.2".to_string(),
            expiry: Some(("NoExpiry", json!(true))),
            expire_time: NO_EXPIRY_INSTANT,
            restrictions: json!({
                "AllowActions": [
                    "geo:SearchPlaceIndexForText",
                    "geo:SearchPlaceIndexForPosition",
                ],
                "AllowResources": [
                    format!("arn:aws:geo:{REGION}:{ACCOUNT}:place-index/ExampleIndex"),
                    format!("arn:aws:geo:{REGION}:{ACCOUNT}:place-index/OtherIndex"),
                ],
                "AllowReferers": ["https://example.com"],
            }),
            description: None,
            tags: &[],
        },
        Case {
            // `ResourceName` is `@length 1..100`: the shallow bound itself. The request
            // names NO expiry member at all, which is a key that never expires: a recorded
            // deployment of an `AWS::Location::APIKey` declaring neither member is served.
            case: "a key named by a single character, with no expiry member at all",
            name: "k".to_string(),
            expiry: None,
            expire_time: NO_EXPIRY_INSTANT,
            restrictions: json!({
                "AllowActions": ["geo:GetMapTile"],
                "AllowResources": [format!("arn:aws:geo:{REGION}:{ACCOUNT}:map/*")],
            }),
            description: Some(""),
            tags: &[("owner", "keys")],
        },
        Case {
            // `ResourceName` is `@length 1..100`: the published maximum.
            case: "a key named at the longest admitted length",
            name: "k".repeat(100),
            expiry: Some(("ExpireTime", wire_time("2030-06-01T00:00:00Z"))),
            expire_time: "2030-06-01T00:00:00Z",
            restrictions: json!({
                "AllowActions": ["geo-maps:GetTile"],
                "AllowResources": [format!("arn:aws:geo:{REGION}:{ACCOUNT}:map/ExampleMap*")],
            }),
            description: None,
            tags: &[],
        },
        Case {
            // RFC 3339 admits a numeric UTC OFFSET as well as `Z`, and that is what a
            // client writing `datetime.isoformat()` sends: the expiry is the instant the
            // text names, which is the same one the `Z` form of it names.
            case: "a key whose expiry carries a UTC offset rather than a Z",
            name: "offset-expiry.5".to_string(),
            expiry: Some(("ExpireTime", wire_time("2031-01-02T08:34:05.678+05:30"))),
            expire_time: "2031-01-02T03:04:05.678Z",
            restrictions: json!({
                "AllowActions": ["geo:GetMap*"],
                "AllowResources": [format!("arn:aws:geo:{REGION}:{ACCOUNT}:map/ExampleMap")],
            }),
            description: None,
            tags: &[],
        },
    ]
}

/// The `Tags` body a row's tag list is sent as — the tag MAP every create of this service
/// takes.
fn tags_body(tags: &[(&str, &str)]) -> Value {
    Value::Object(
        tags.iter()
            .map(|(key, value)| ((*key).to_string(), json!(value)))
            .collect(),
    )
}

/// The `CreateKey` request one row states.
fn create_body(row: &Case) -> Value {
    let mut body = json!({ "KeyName": row.name, "Restrictions": row.restrictions });
    if let Some((member, value)) = &row.expiry {
        body[*member] = value.clone();
    }
    if let Some(description) = row.description {
        body["Description"] = json!(description);
    }
    if !row.tags.is_empty() {
        body["Tags"] = tags_body(row.tags);
    }
    body
}

async fn create_key(router: &MultiServiceRouter, body: &Value) -> Answer {
    call(router, "POST", KEYS_PATH, Some(body.clone())).await
}

async fn describe_key(router: &MultiServiceRouter, name: &str) -> Answer {
    call(router, "GET", &format!("{KEYS_PATH}/{name}"), None).await
}

async fn delete_key(router: &MultiServiceRouter, name: &str) -> Answer {
    call(router, "DELETE", &format!("{KEYS_PATH}/{name}"), None).await
}

/// One member of an answer as text.
fn text(value: &Value, member: &str, case: &str) -> String {
    value
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected {member} in {value}"))
        .to_string()
}

/// Whether `reported` is an instant in the `date-time` form this model's timestamps carry: a
/// date, the `T`, a time, an optional fractional-second part, and the UTC designator — never
/// the epoch-seconds number the protocol defaults to.
fn is_rfc3339_instant(reported: &str) -> bool {
    let Some((date, time)) = reported.split_once('T') else {
        return false;
    };
    let Some(time) = time.strip_suffix('Z') else {
        return false;
    };
    // A whole second carries no fractional part at all, which stands in as a zero here so the
    // one check below covers both renderings.
    let (clock, fraction) = time.split_once('.').unwrap_or((time, "0"));
    let fields = |text: &str, separator: char, widths: &[usize]| {
        let parts: Vec<&str> = text.split(separator).collect();
        parts.len() == widths.len()
            && parts.iter().zip(widths).all(|(part, width)| {
                part.len() == *width && part.chars().all(|digit| digit.is_ascii_digit())
            })
    };
    fields(date, '-', &[4, 2, 2])
        && fields(clock, ':', &[2, 2, 2])
        && !fraction.is_empty()
        && fraction.chars().all(|digit| digit.is_ascii_digit())
}

/// RULE: the create persists the key and the read reports back exactly what it stored, under
/// the name the request stated.
#[tokio::test]
async fn a_created_api_key_reads_back_as_it_was_created() {
    let router = emulator();
    let mut minted: Vec<String> = Vec::new();
    for row in cases() {
        let case = row.case;
        let created = create_key(&router, &create_body(&row)).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: CreateKey must succeed, got {} {:?}",
            created.status, created.body
        );
        let created = created.json();
        let expected_arn = format!("arn:aws:geo:{REGION}:{ACCOUNT}:{KEY_ARN_PATH}/{}", row.name);
        assert_eq!(
            text(&created, "KeyName", case),
            row.name,
            "case {case:?}: expected the key to be created under the declared name, got \
             {created}"
        );
        assert_eq!(
            text(&created, "KeyArn", case),
            expected_arn,
            "case {case:?}: expected {expected_arn:?}, got {created}"
        );
        // The key's own secret value: minted per key, never derived from the request, so no
        // two keys carry one value. The value itself is never written into an assertion
        // message — only what is wrong with it.
        let value = text(&created, "Key", case);
        assert!(
            value.chars().count() == MINTED_KEY_CHARACTERS
                && value.chars().all(char::is_alphanumeric),
            "case {case:?}: expected a minted key value of {MINTED_KEY_CHARACTERS} \
             alphanumeric characters, got {} characters",
            value.chars().count()
        );
        assert!(
            !minted.contains(&value),
            "case {case:?}: expected each key its own value, got one it has already minted"
        );
        minted.push(value.clone());

        let read = describe_key(&router, &row.name).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: DescribeKey must succeed, got {} {:?}",
            read.status, read.body
        );
        let read = read.json();
        for member in ["KeyName", "KeyArn", "Key"] {
            assert_eq!(
                read.get(member),
                created.get(member),
                "case {case:?}: expected the read to report the created {member}, got {read}"
            );
        }
        assert_eq!(
            read.get("Restrictions"),
            Some(&row.restrictions),
            "case {case:?}: expected the restrictions the create stored, got {read}"
        );
        assert_eq!(
            read.get("Description").and_then(Value::as_str),
            row.description,
            "case {case:?}: expected the description the create stored, got {read}"
        );
        assert_eq!(
            read.get("Tags"),
            Some(&tags_body(row.tags)),
            "case {case:?}: expected the tags the create stored, got {read}"
        );
        // The instants: the one the create recorded, the same one as the key's last change,
        // and the expiry the request stated — or the one a key with none reports.
        assert_eq!(
            millis_of(&read, "CreateTime"),
            millis_of(&created, "CreateTime"),
            "case {case:?}: expected the instant the create recorded, got {read}"
        );
        assert_eq!(
            millis_of(&read, "UpdateTime"),
            millis_of(&created, "CreateTime"),
            "case {case:?}: expected an unchanged key's last change to be its creation, got \
             {read}"
        );
        assert_eq!(
            millis_of(&read, "ExpireTime"),
            iso_millis(row.expire_time),
            "case {case:?}: expected the expiry {:?}, got {read}",
            row.expire_time
        );
        // ...each reported as the `date-time` STRING this model's timestamps are carried as,
        // never as the epoch-seconds number the protocol defaults to.
        for member in ["CreateTime", "UpdateTime", "ExpireTime"] {
            let reported = text(&read, member, case);
            assert!(
                is_rfc3339_instant(&reported),
                "case {case:?}: expected {member} as an RFC 3339 date-time string, got \
                 {reported:?}"
            );
        }
    }
}

/// RULE: a name a key already holds is a `ConflictException` rather than a silent overwrite,
/// so the key the first create stored is the one the read still reports.
#[tokio::test]
async fn a_second_create_of_one_name_is_a_conflict() {
    let router = emulator();
    for row in cases() {
        let case = row.case;
        let body = create_body(&row);
        let first = create_key(&router, &body).await;
        assert_eq!(
            first.status, 200,
            "case {case:?}: the first CreateKey must succeed, got {} {:?}",
            first.status, first.body
        );
        let held = text(&first.json(), "Key", case);

        let second = create_key(&router, &body).await;
        assert_eq!(
            second.status, 409,
            "case {case:?}: expected HTTP 409 for a name already in use, got {} {:?}",
            second.status, second.body
        );
        assert_eq!(
            second.error_code(),
            "ConflictException",
            "case {case:?}: expected ConflictException, got {:?}",
            second.error_code()
        );
        let expected = format!("API key already exists: {}.", row.name);
        assert_eq!(
            second.message(),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            second.message()
        );
        // The refused create wrote nothing: the key the first one stored is untouched.
        let read = describe_key(&router, &row.name).await;
        assert_eq!(
            text(&read.json(), "Key", case),
            held,
            "case {case:?}: expected the stored key to be unchanged, got {:?}",
            read.body
        );
    }
}

/// RULE: the delete retires the name, so every later call that resolves it answers the
/// modelled 404 — and the name is free to create again.
#[tokio::test]
async fn a_deleted_api_key_stops_resolving_and_its_name_is_free_again() {
    let router = emulator();
    for row in cases() {
        let case = row.case;
        let created = create_key(&router, &create_body(&row)).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: CreateKey must succeed, got {} {:?}",
            created.status, created.body
        );
        let first_value = text(&created.json(), "Key", case);

        let deleted = delete_key(&router, &row.name).await;
        assert_eq!(
            deleted.status, 200,
            "case {case:?}: DeleteKey must succeed, got {} {:?}",
            deleted.status, deleted.body
        );

        let expected = format!("API key not found: {}.", row.name);
        for (reader, answer) in [
            ("DescribeKey", describe_key(&router, &row.name).await),
            ("DeleteKey", delete_key(&router, &row.name).await),
        ] {
            assert_eq!(
                answer.status, 404,
                "case {case:?}/{reader}: expected HTTP 404 after the delete, got {} {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.error_code(),
                "ResourceNotFoundException",
                "case {case:?}/{reader}: expected ResourceNotFoundException, got {:?}",
                answer.error_code()
            );
            assert_eq!(
                answer.message(),
                expected,
                "case {case:?}/{reader}: expected {expected:?}, got {:?}",
                answer.message()
            );
        }

        // The retired name is free to create again, and the new key is a new key: its value
        // is minted afresh rather than the retired one's.
        let again = create_key(&router, &create_body(&row)).await;
        assert_eq!(
            again.status, 200,
            "case {case:?}: expected the retired name to be free, got {} {:?}",
            again.status, again.body
        );
        assert_ne!(
            text(&again.json(), "Key", case),
            first_value,
            "case {case:?}: expected a freshly minted value for the new key"
        );
    }
}

/// RULE: a key the create gave no expiry NEVER stops authorizing calls, so the read reports
/// it at the farthest instant the wire's timestamp form can spell — whichever way the request
/// said so: `NoExpiry`, no expiry member at all, or `NoExpiry` stated false beside no instant.
///
/// The member docs state "One of NoExpiry or ExpireTime must be set", but a recorded
/// deployment of an `AWS::Location::APIKey` declaring neither is SERVED, so a request stating
/// neither creates a key rather than earning a refusal.
#[tokio::test]
async fn a_key_with_no_expiry_reports_the_farthest_instant() {
    let router = emulator();
    // The rows differ along HOW the request says the key has no expiry, and along what else
    // it carries beside that, so the rule is about the expiry rather than about one request.
    let rows: &[(&str, Value)] = &[
        (
            "no expiry member at all, with restrictions alone",
            json!({
                "KeyName": "no-expiry-stated.1",
                "Restrictions": {
                    "AllowActions": ["geo:GetMap*"],
                    "AllowResources": [format!("arn:aws:geo:{REGION}:{ACCOUNT}:map/ExampleMap")],
                },
            }),
        ),
        (
            "no expiry member, with a description and tags beside the restrictions",
            json!({
                "KeyName": "no-expiry-stated.2",
                "Description": "a key nobody gave an expiry",
                "Tags": { "env": "staging" },
                "Restrictions": {
                    "AllowActions": ["geo:SearchPlaceIndexForText"],
                    "AllowResources": [
                        format!("arn:aws:geo:{REGION}:{ACCOUNT}:place-index/ExampleIndex"),
                    ],
                },
            }),
        ),
        (
            "NoExpiry stated FALSE beside no instant at all",
            json!({
                "KeyName": "no-expiry-stated.3",
                "NoExpiry": false,
                "Restrictions": {
                    "AllowActions": ["geo:GetMapTile"],
                    "AllowResources": [format!("arn:aws:geo:{REGION}:{ACCOUNT}:map/*")],
                },
            }),
        ),
        (
            "NoExpiry stated TRUE, the member that asks for it",
            json!({
                "KeyName": "no-expiry-stated.4",
                "NoExpiry": true,
                "Restrictions": {
                    "AllowActions": ["geo:GetMapTile"],
                    "AllowResources": [format!("arn:aws:geo:{REGION}:{ACCOUNT}:map/*")],
                },
            }),
        ),
    ];
    for (case, body) in rows {
        let created = create_key(&router, body).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: CreateKey must succeed, got {} {:?}",
            created.status, created.body
        );
        let name = body
            .get("KeyName")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let read = describe_key(&router, name).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: DescribeKey must succeed, got {} {:?}",
            read.status, read.body
        );
        let read = read.json();
        assert_eq!(
            millis_of(&read, "ExpireTime"),
            iso_millis(NO_EXPIRY_INSTANT),
            "case {case:?}: expected a key that never expires to report \
             {NO_EXPIRY_INSTANT:?}, got {read}"
        );
    }
}
