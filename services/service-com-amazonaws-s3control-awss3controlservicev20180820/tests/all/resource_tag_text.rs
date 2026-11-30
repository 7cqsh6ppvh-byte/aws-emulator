// SPDX-License-Identifier: CC0-1.0

//! The TEXT a user-defined tag of an S3 resource may carry, driven end to end over HTTP.
//!
//! The rule under test: **a tag key or value this service is asked to SET is held to the
//! character class and the length limits a tag's text is published with — Unicode letters,
//! separators and digits plus `+ - = . _ : / @`, a key of 1 to 128 characters and a value
//! of up to 256 — and a request carrying one outside them is refused with the error code
//! `InvalidTag` at HTTP 400 and the fixed invalid-tag sentence, with nothing written: not
//! the tag itself, not the tags beside it in the same request, and not the tag set the
//! resource already carried.** Source:
//! `smithy_query(query="shape",shape="Tag,TagKeyString,TagValueString")` — `Tag$Key`
//! targets `TagKeyString` (`@length` 1..128) and `Tag$Value` targets `TagValueString`
//! (`@length` 0..256), both under the one `@pattern`
//! `^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$`.
//!
//! The rows span what the rule generalises over: WHICH HALF of the tag carries the text
//! (key, value), WHY it is outside the rules (a character the class does not list, a
//! character that is a symbol rather than a letter, no characters at all, one character
//! past the limit), the SCRIPT the text is written in, and — for the accepted rows — every
//! punctuation mark the class lists, a separator inside the text, an empty value and text
//! exactly AT each published limit. Each row runs against two resources whose tag sets
//! live in two different stores (a general purpose bucket, whose tags are Amazon S3's own,
//! and a Storage Lens group, whose tags are this service's), so what the rows pin is the
//! surface's rule rather than one store's.
//!
//! The same rule is read by the CREATES that record a tag set with the resource they
//! create, which the second test drives over two of them: a create carrying a tag this
//! surface will not take is refused the same way and creates nothing. The third test sends
//! the same two calls to every address the modelled `{AccountId}.` host prefix builds — the
//! published endpoint, a loopback authority with and without a port, a name of an
//! operator's own, and the bare authority — because that prefix is how a client addresses
//! this service, and which form it used is addressing alone.
//!
//! Every assertion goes through the same front door a client uses: a buffered
//! `http::Request` dispatched by the multi-service router, which deserializes it per the
//! Smithy model, runs the handler and serializes the restXml response.

use crate::access_point_lifecycle::{
    call_at_authority, Emulator, Reply, ACCOUNT, NO_CONTENT, REGION, XMLNS,
};
use crate::storage_lens_configuration::{reported_tags, tags_xml};
use crate::storage_lens_group::{create_group, get_group, groups};

/// The code a client branches on for a tag that does not pass input validation, and the
/// status it arrives with. Spelled out here rather than read from the implementation's own
/// constants, so a change to them fails this suite.
const INVALID_TAG_CODE: &str = "InvalidTag";
const INVALID_TAG_STATUS: u16 = 400;

/// The sentence S3 states for such a tag: fixed text, naming the character class and both
/// published limits and echoing no value of the request.
const INVALID_TAG_MESSAGE: &str = "This request contains a tag key or value that isn't \
     valid. Valid characters include the following: [a-zA-Z+-=._:/]. Tag keys can contain \
     up to 128 characters. Tag values can contain up to 256 characters.";

/// The published limits that sentence spells, in Unicode characters: `TagKeyString` is
/// `@length` 1..128 and `TagValueString` `@length` 0..256. Spelled out for the same reason
/// as the code.
const MAX_TAG_KEY_CHARS: usize = 128;
const MAX_TAG_VALUE_CHARS: usize = 256;

/// The general purpose bucket one resource of every row is, whose tag set is the one
/// Amazon S3's own bucket tagging reads and writes.
const BUCKET: &str = "tag-text-bucket";

/// The Storage Lens group the other is, whose tag set this service holds itself.
const GROUP: &str = "tag-text-group";

/// The `<TagResourceRequest>` body carrying exactly `pairs`.
fn tag_resource_body(pairs: &[(String, String)]) -> String {
    format!(
        "<TagResourceRequest xmlns=\"{XMLNS}\">{}</TagResourceRequest>",
        tags_xml(Some(pairs))
    )
}

/// `POST /v20180820/tags/<arn>` carrying exactly `pairs`.
async fn tag_resource(
    emulator: &Emulator,
    resource_arn: &str,
    pairs: &[(String, String)],
) -> Reply {
    emulator
        .call(
            "POST",
            &format!("/v20180820/tags/{resource_arn}"),
            ACCOUNT,
            &tag_resource_body(pairs),
        )
        .await
}

/// The tag set `GET /v20180820/tags/<arn>` reports, sorted: a tag set is a set, so no
/// member order is part of the contract.
async fn sorted_tags(emulator: &Emulator, resource_arn: &str) -> Vec<(String, String)> {
    let read = emulator
        .call(
            "GET",
            &format!("/v20180820/tags/{resource_arn}"),
            ACCOUNT,
            "",
        )
        .await;
    assert_eq!(
        read.status, 200,
        "a tag set must be readable back, got {} {}",
        read.status, read.body
    );
    let mut found = reported_tags(&read.body);
    found.sort();
    found
}

/// Assert `reply` is the invalid-tag refusal: the code a client branches on, the status
/// and the fixed sentence.
fn assert_invalid_tag(case: &str, reply: &Reply) {
    assert_eq!(
        (reply.status, reply.code().as_str()),
        (INVALID_TAG_STATUS, INVALID_TAG_CODE),
        "case {case:?}: expected {INVALID_TAG_STATUS} {INVALID_TAG_CODE}, got {} with body {}",
        reply.status,
        reply.body
    );
    assert_eq!(
        reply.text("Message").as_deref(),
        Some(INVALID_TAG_MESSAGE),
        "case {case:?}: expected the fixed invalid-tag sentence, got body {}",
        reply.body
    );
}

/// One row of the text table: the case, the tag's key and value, and whether a request
/// carrying it is one this surface takes.
struct Row {
    case: &'static str,
    key: String,
    value: String,
    taken: bool,
}

/// Every row the rule is read over. The accepted rows carry keys distinct from one
/// another, so one row's tag never re-values another's.
fn rows() -> Vec<Row> {
    let row = |case: &'static str, key: String, value: String, taken: bool| Row {
        case,
        key,
        value,
        taken,
    };
    vec![
        row("letters alone", "Team".into(), "platform".into(), true),
        // Every punctuation mark the published class lists, across the two halves.
        row(
            "the punctuation the class lists",
            "good.key:1".into(),
            "a+b-c=d._e:/f@g".into(),
            true,
        ),
        row(
            "a separator inside the text",
            "cost center".into(),
            "unit 7".into(),
            true,
        ),
        row("digits", "7".into(), "11".into(), true),
        row(
            "letters of another script",
            "Ключ".into(),
            "значение".into(),
            true,
        ),
        row("an empty value", "EmptyValued".into(), String::new(), true),
        row(
            "a key at the published limit",
            "k".repeat(MAX_TAG_KEY_CHARS),
            "at-the-key-limit".into(),
            true,
        ),
        row(
            "a value at the published limit",
            "ValueAtLimit".into(),
            "v".repeat(MAX_TAG_VALUE_CHARS),
            true,
        ),
        row(
            "a character the class does not list, in the key",
            "bad#key".into(),
            "x".into(),
            false,
        ),
        row(
            "a character the class does not list, in the value",
            "BadValued".into(),
            "bad#value".into(),
            false,
        ),
        row(
            "a symbol rather than a letter, in the key",
            "key(1)".into(),
            "x".into(),
            false,
        ),
        row(
            "a symbol rather than a letter, in the value",
            "SymbolValued".into(),
            "100%".into(),
            false,
        ),
        row(
            "no characters at all in the key",
            String::new(),
            "x".into(),
            false,
        ),
        row(
            "a key one character past the published limit",
            "k".repeat(MAX_TAG_KEY_CHARS + 1),
            "x".into(),
            false,
        ),
        row(
            "a value one character past the published limit",
            "ValuePastLimit".into(),
            "v".repeat(MAX_TAG_VALUE_CHARS + 1),
            false,
        ),
    ]
}

/// Which resource a pass of the table tags.
#[derive(Debug, Clone, Copy)]
enum Resource {
    /// A general purpose bucket: its tag set lives in Amazon S3's bucket store.
    Bucket,
    /// A Storage Lens group: its tag set lives on this service's own record.
    StorageLensGroup,
}

/// Stand `resource` up in a fresh emulator and answer the emulator and the ARN the generic
/// tagging surface addresses it by.
async fn provision(resource: Resource) -> (Emulator, String) {
    let emulator = Emulator::start();
    let arn = match resource {
        Resource::Bucket => {
            emulator.provision_bucket("the tagged bucket", BUCKET);
            format!("arn:aws:s3:::{BUCKET}")
        }
        Resource::StorageLensGroup => {
            let created = create_group(&emulator, ACCOUNT, GROUP, &groups()[0], None).await;
            assert_eq!(
                created.status, NO_CONTENT,
                "setup: the Storage Lens group must be created, got {} {}",
                created.status, created.body
            );
            let read = get_group(&emulator, ACCOUNT, GROUP).await;
            read.text("StorageLensGroupArn")
                .unwrap_or_else(|| panic!("setup: a StorageLensGroupArn in {}", read.body))
        }
    };
    (emulator, arn)
}

#[tokio::test]
async fn a_tag_outside_the_published_text_rules_is_refused_and_lands_nothing() {
    for resource in [Resource::Bucket, Resource::StorageLensGroup] {
        // A fresh emulator per resource: the resource the rows tag is the only one in the
        // store, so a reported tag can only have come from the call that wrote it.
        let (emulator, arn) = provision(resource).await;

        // The tag the resource already carries, which a refused call must leave exactly
        // as it is.
        let held = ("Held".to_string(), "before".to_string());
        let seeded = tag_resource(&emulator, &arn, std::slice::from_ref(&held)).await;
        assert_eq!(
            seeded.status, NO_CONTENT,
            "setup on {resource:?}: the held tag must be stored, got {} {}",
            seeded.status, seeded.body
        );

        let mut expected = vec![held];
        for Row {
            case,
            key,
            value,
            taken,
        } in rows()
        {
            let case = format!("{case} on {resource:?}");
            let pair = (key, value);
            let answered = tag_resource(&emulator, &arn, std::slice::from_ref(&pair)).await;
            if taken {
                assert_eq!(
                    answered.status, NO_CONTENT,
                    "case {case:?}: expected the tag stored with {NO_CONTENT}, got {} {}",
                    answered.status, answered.body
                );
                expected.push(pair);
            } else {
                assert_invalid_tag(&case, &answered);
            }
            expected.sort();
            assert_eq!(
                sorted_tags(&emulator, &arn).await,
                expected,
                "case {case:?}: expected exactly the tags the accepted calls wrote"
            );
        }

        // A set carrying ONE tag outside the rules is refused whole: the tag beside it,
        // which this surface would take on its own, does not land either.
        let case = format!("a set with one tag outside the rules on {resource:?}");
        let mixed = vec![
            ("Alongside".to_string(), "kept-out".to_string()),
            ("bad#key".to_string(), "x".to_string()),
        ];
        let refused = tag_resource(&emulator, &arn, &mixed).await;
        assert_invalid_tag(&case, &refused);
        assert_eq!(
            sorted_tags(&emulator, &arn).await,
            expected,
            "case {case:?}: the refused call wrote a tag"
        );
    }
}

/// Every form of the address a client sends a tagging request to.
///
/// A client builds the host it sends to by prepending the modelled `{AccountId}.` prefix to
/// WHATEVER endpoint authority it resolved (`TagResource`'s `endpoint.hostPrefix` is
/// `{AccountId}.` and `AccountId` is its `@hostLabel`, per
/// `smithy_query(query="operation",operation="TagResource")`), so the rows are that prefix
/// ahead of the published regional endpoint, ahead of a loopback address with and without a
/// port, ahead of a name of an operator's own — and the bare authority, which carries no
/// prefix and names the account in the header alone.
fn authorities() -> Vec<(&'static str, String)> {
    vec![
        (
            "the prefixed published regional endpoint",
            format!("{ACCOUNT}.s3-control.{REGION}.amazonaws.com"),
        ),
        (
            "a prefixed loopback address with a port",
            format!("{ACCOUNT}.127.0.0.1:9297"),
        ),
        (
            "a prefixed loopback address with no port",
            format!("{ACCOUNT}.127.0.0.1"),
        ),
        (
            "a prefixed name of an operator's own",
            format!("{ACCOUNT}.emulator.test:9297"),
        ),
        (
            "the bare authority, the account in the header alone",
            "127.0.0.1:9297".to_string(),
        ),
    ]
}

/// `POST /v20180820/tags/<arn>` sent to `authority` — the endpoint the request states it
/// was sent to — carrying exactly `pairs`.
async fn tag_resource_at(
    emulator: &Emulator,
    authority: &str,
    resource_arn: &str,
    pairs: &[(String, String)],
) -> Reply {
    call_at_authority(
        &emulator.router,
        REGION,
        authority,
        false,
        "POST",
        &format!("/v20180820/tags/{resource_arn}"),
        Some(ACCOUNT),
        &tag_resource_body(pairs),
    )
    .await
}

#[tokio::test]
async fn the_rule_is_the_same_at_every_address_the_account_prefix_builds() {
    let (emulator, arn) = provision(Resource::StorageLensGroup).await;
    let mut expected: Vec<(String, String)> = Vec::new();

    for (index, (case, authority)) in authorities().into_iter().enumerate() {
        // The address a request used is addressing alone, so the tag this surface will not
        // take is refused identically at each of them, and nothing lands.
        let refused = tag_resource_at(
            &emulator,
            &authority,
            &arn,
            &[("bad#key".to_string(), "x".to_string())],
        )
        .await;
        assert_invalid_tag(&format!("{case}: an invalid tag"), &refused);
        assert_eq!(
            sorted_tags(&emulator, &arn).await,
            expected,
            "case {case:?} at {authority:?}: the refused call wrote a tag"
        );

        // And the tag it does take is stored and read back, whichever address it was sent
        // to — one key per row, so a row's tag is its own.
        let taken = (format!("good.key:{index}"), "ok".to_string());
        let answered =
            tag_resource_at(&emulator, &authority, &arn, std::slice::from_ref(&taken)).await;
        assert_eq!(
            answered.status, NO_CONTENT,
            "case {case:?} at {authority:?}: expected the tag stored with {NO_CONTENT}, got \
             {} {}",
            answered.status, answered.body
        );
        expected.push(taken);
        expected.sort();
        assert_eq!(
            sorted_tags(&emulator, &arn).await,
            expected,
            "case {case:?} at {authority:?}: expected the tags every accepted call wrote"
        );
    }
}

#[tokio::test]
async fn a_create_carrying_a_tag_outside_the_published_text_rules_records_nothing() {
    let emulator = Emulator::start();
    let group = &groups()[0];

    // (case, the ONE tag the create carries, whether the create is served)
    let cases: Vec<(&str, (String, String), bool)> = vec![
        (
            "a tag the published class admits",
            ("good.key:1".to_string(), "value".to_string()),
            true,
        ),
        (
            "a key outside the published class",
            ("bad#key".to_string(), "x".to_string()),
            false,
        ),
        (
            "a value one character past the published limit",
            ("Overlong".to_string(), "v".repeat(MAX_TAG_VALUE_CHARS + 1)),
            false,
        ),
    ];

    for (index, (case, tag, served)) in cases.into_iter().enumerate() {
        // A Storage Lens group create, which records the tag set its request carries.
        let name = format!("created-group-{index}");
        let created = create_group(
            &emulator,
            ACCOUNT,
            &name,
            group,
            Some(std::slice::from_ref(&tag)),
        )
        .await;
        let read = get_group(&emulator, ACCOUNT, &name).await;
        if served {
            assert_eq!(
                created.status, NO_CONTENT,
                "case {case:?}: expected the create to be served, got {} {}",
                created.status, created.body
            );
            let arn = read.text("StorageLensGroupArn").unwrap_or_else(|| {
                panic!("case {case:?}: a StorageLensGroupArn in {}", read.body)
            });
            assert_eq!(
                sorted_tags(&emulator, &arn).await,
                vec![tag.clone()],
                "case {case:?}: expected the create's tag to be readable back"
            );
        } else {
            assert_invalid_tag(&format!("{case}, creating a Storage Lens group"), &created);
            assert_eq!(
                read.status, 404,
                "case {case:?}: the refused create recorded a group, answered {} {}",
                read.status, read.body
            );
        }

        // An access point create, whose tag set is recorded with the access point: the
        // same rule, on another resource's create.
        let point = format!("created-point-{index}");
        emulator.provision_bucket(case, &format!("{point}-bucket"));
        let created = emulator
            .call(
                "PUT",
                &format!("/v20180820/accesspoint/{point}"),
                ACCOUNT,
                &format!(
                    "<CreateAccessPointRequest xmlns=\"{XMLNS}\">\
                     <Bucket>{point}-bucket</Bucket>{}</CreateAccessPointRequest>",
                    tags_xml(Some(std::slice::from_ref(&tag)))
                ),
            )
            .await;
        let read = emulator
            .call(
                "GET",
                &format!("/v20180820/accesspoint/{point}"),
                ACCOUNT,
                "",
            )
            .await;
        if served {
            assert_eq!(
                created.status, 200,
                "case {case:?}: expected the access point create to be served, got {} {}",
                created.status, created.body
            );
            let arn = created.text("AccessPointArn").unwrap_or_else(|| {
                panic!("case {case:?}: an AccessPointArn in {}", created.body)
            });
            assert_eq!(
                sorted_tags(&emulator, &arn).await,
                vec![tag.clone()],
                "case {case:?}: expected the access point create's tag to be readable back"
            );
        } else {
            assert_invalid_tag(&format!("{case}, creating an access point"), &created);
            assert_eq!(
                read.status, 404,
                "case {case:?}: the refused create recorded an access point, answered {} {}",
                read.status, read.body
            );
        }
    }
}
