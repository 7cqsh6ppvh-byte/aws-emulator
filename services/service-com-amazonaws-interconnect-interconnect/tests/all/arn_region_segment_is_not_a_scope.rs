// SPDX-License-Identifier: CC0-1.0

//! End-to-end suite for the Region segment of an `AmazonResourceName` carried by the
//! operations whose `arn` member IS the resource they act on, driven over the wire
//! through the shared [`crate::emulator`] harness.
//!
//! RULE under test: the Region segment of an ARN-addressed `arn` is a value the member
//! leaves unconstrained, so it addresses no scope of its own — the resource is the one
//! the ARN's resource segment names among those the Region the REQUEST is signed for
//! holds, and the scope judged against the request is the ARN's partition and account
//! alone. An `arn` of that scope which resolves to no resource is therefore not a
//! malformed request: the two tag WRITES refuse it as this service's own client fault,
//! worded with a fixed sentence that reproduces nothing of the ARN, and the `@readonly`
//! tag LISTING answers HTTP 200 with the empty tag set, because nothing was ever tagged.
//!
//! Every assertion is about that rule over a TABLE whose rows differ in the Region
//! segment the ARN carries (another continent's Region, a Region this emulator holds
//! nothing in, a Region name no partition publishes, a one-character Region, and one
//! long enough to take the ARN to its modelled length ceiling), in the Region the
//! request is signed for, in the resource segment (both id prefixes, an id that was
//! never allocated, an id of a live connection and one whose delete has settled), in
//! the environment and bandwidth the live resource sits on, and in the field that does
//! put an ARN outside the request's scope (account, partition) — crossed with every
//! operation whose input addresses its resource by `AmazonResourceName`
//! (`smithy_query(query="operation",operation="ListTagsForResource,TagResource,UntagResource")`:
//! each takes `arn` -> `AmazonResourceName`, `@length 59..150`, `@pattern
//! ^arn:aws[a-z-]*:interconnect:[^:]+:[0-9]{12}:connection/(mcc|lmcc)-[a-z0-9]{8}$`,
//! whose Region segment is `[^:]+`).
//!
//! The suite's last two cases are the MINTING side of that same segment, which is the
//! service's own to write rather than the caller's: a server-owned identifier is derived
//! from a Region LABEL — non-empty, at most `service_common::arn::MAX_REGION_LENGTH`
//! characters, `[a-z0-9-]` only — so the `arn` a create hands back always satisfies
//! `AmazonResourceName`'s own `@length`/`@pattern` and is addressable by every operation
//! above, whatever text the request's SigV4 credential scope carried in its region
//! field. Those rows differ along the only part of a minted ARN a request can influence:
//! that region text — its length (at the published bound and one past it), its charset
//! (a colon the ARN's own Region field cannot hold, an underscore, a dot) and its case.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use service_com_amazonaws_interconnect_interconnect::state::{
    connection_arn as mint_connection_arn, parse_connection_arn, DEFAULT_REGION,
};

use crate::arn_scope_refusals::{arn_operations, assert_answers_fault, Fault, TAG_READER};
use crate::emulator::{
    attach_point_of, create_with_tags_in, identifiers, message, of_type, placements_in,
    remote_account_for, tags_of, text, Emulator, ATTACH_POINT_TYPE_ARN, DEFAULT_SIGNING_REGION,
    SIGNING_NAME,
};

/// The account id every ARN this emulator mints carries, and so the account every
/// request it serves is for.
const ACCOUNT_ID: &str = engine::EMULATOR_ACCOUNT_ID;

/// The partition every ARN this emulator mints carries.
const PARTITION: &str = "aws";

/// `AmazonResourceName` is modelled `@length(min: 59, max: 150)`
/// (`smithy_query(query="shape",shape="AmazonResourceName")`), so an ARN at either end
/// of that span is one the boundary validator hands to the handler.
const ARN_LENGTH: (usize, usize) = (59, 150);

/// The sentence this service words for an ARN-addressed refusal of a resource that is
/// not there, spelled out here rather than taken from the helper the handlers build it
/// with: entirely FIXED text, carrying no ARN, id, Region or resource type, so a
/// reworded helper fails this suite instead of passing it.
const RESOURCE_ABSENT_MESSAGE: &str = "Unable to process request: Resource does not exist or is deleted";

/// The Regions the rows sign their requests for, so no row's answer depends on the
/// harness default Region.
const CALLER_REGIONS: [&str; 2] = [DEFAULT_SIGNING_REGION, "ap-southeast-2"];

/// `ConnectionId`s no create ever allocates, one per prefix the id's pattern allows
/// (`^(mcc|lmcc)-[a-z0-9]{8}$`).
const NEVER_ALLOCATED_IDS: [&str; 2] = ["mcc-00000000", "lmcc-zzzzzzzz"];

/// The terminal `ConnectionState` a completed `DeleteConnection` settles into
/// (`smithy_query(query="shape",shape="ConnectionState")` -> values include
/// "deleted"), which a row waits for by POLLING the record's state.
const SETTLED_DELETE_STATE: &str = "deleted";

/// A connection ARN with the fields a row wants, built the way the member's pattern
/// writes them: `arn:<partition>:interconnect:<region>:<account>:connection/<id>`.
fn connection_arn(partition: &str, region: &str, account: &str, id: &str) -> String {
    format!("arn:{partition}:{SIGNING_NAME}:{region}:{account}:connection/{id}")
}

/// The Region segments a row's ARN carries, every one of them a value the member's
/// `[^:]+` Region segment admits: a Region on another continent, one this emulator
/// holds nothing in, a Region name no partition publishes, a single character, and one
/// long enough to take the ARN to its modelled length ceiling for `id`.
fn region_segments(id: &str) -> Vec<(String, String)> {
    let fixed = connection_arn(PARTITION, "", ACCOUNT_ID, id).len();
    let longest = "r".repeat(ARN_LENGTH.1 - fixed);
    let mut rows: Vec<(String, String)> = [
        "another continent's Region",
        "a Region holding nothing",
        "a Region name no partition publishes",
        "a one-character Region",
    ]
    .into_iter()
    .zip(["eu-west-1", "eu-central-1", "not-a-region-9", "r"])
    .map(|(name, segment)| (name.to_string(), segment.to_string()))
    .collect();
    rows.push(("a Region at the ARN length ceiling".to_string(), longest));
    for (name, segment) in &rows {
        let arn = connection_arn(PARTITION, segment, ACCOUNT_ID, id);
        assert!(
            arn.len() >= ARN_LENGTH.0 && arn.len() <= ARN_LENGTH.1,
            "case {name:?}: expected an ARN inside the modelled {ARN_LENGTH:?} length, got {} characters",
            arn.len()
        );
    }
    rows
}

/// Assert every ARN-addressed operation answers `arn` the way the rule answers an
/// `arn` of the request's scope that resolves to NO resource: the two writes with the
/// fixed client-fault refusal, the read with HTTP 200 and the empty tag set. The
/// shared judge ([`assert_answers_fault`]) owns the status, the code and the wording;
/// what is added here is that the refusal reproduces nothing of the ARN.
async fn assert_resolves_to_nothing(emulator: &Emulator, caller: &str, arn: &str, case: &str) {
    let parsed = parse_connection_arn(arn).expect("the row's ARN is a connection ARN");
    for (operation, body) in arn_operations() {
        let (status, answer) = emulator.ic_in(caller, operation, body(arn)).await;
        assert_answers_fault(case, operation, Fault::NoSuchConnection, arn, status, &answer);
        if operation == TAG_READER {
            assert_eq!(
                tags_of(&answer),
                BTreeMap::new(),
                "case {case:?} on {operation}: expected no tag at all, got {:?}",
                answer["tags"]
            );
            continue;
        }
        // The refusal's sentence is fixed text, asserted here as text rather than
        // through the helper the handler builds it with — so nothing the caller sent
        // appears in it, and a reworded helper fails this case. (The Region segment is
        // covered by the whole ARN: a row spelling it as one character would otherwise
        // match the sentence's own letters.)
        let reported = message(&answer);
        assert_eq!(
            reported, RESOURCE_ABSENT_MESSAGE,
            "case {case:?} on {operation}: expected the fixed not-found sentence, got {reported:?}"
        );
        for value in [arn, parsed.account, parsed.id] {
            assert!(
                !reported.contains(value),
                "case {case:?} on {operation}: expected the refusal to reproduce nothing of the ARN, got {reported:?} carrying {value:?}"
            );
        }
    }
}

/// RULE: an `arn` whose resource segment names no connection the called endpoint holds
/// resolves to nothing WHATEVER its Region segment spells — the writes answer the fixed
/// client-fault refusal, the read answers the empty tag set — and nothing is created
/// for it.
#[tokio::test]
async fn an_unallocated_id_resolves_to_nothing_whatever_region_the_arn_spells() {
    let emulator = Emulator::new();

    for caller in CALLER_REGIONS {
        for id in NEVER_ALLOCATED_IDS {
            // The Region the request itself addresses is a row too: the spelling makes
            // no difference, so the one that matches the endpoint answers the same.
            let mut segments = region_segments(id);
            segments.push(("the called Region itself".to_string(), caller.to_string()));
            for (name, segment) in segments {
                let arn = connection_arn(PARTITION, &segment, ACCOUNT_ID, id);
                let case = format!("{name} / {id} / signed for {caller}");
                assert_resolves_to_nothing(&emulator, caller, &arn, &case).await;
                // Nothing above brought a resource into existence: the read still
                // answers the empty set rather than a tag the refused write asked for.
                let listed = emulator
                    .ic_ok_in(caller, TAG_READER, json!({ "arn": arn }))
                    .await;
                assert_eq!(
                    tags_of(&listed),
                    BTreeMap::new(),
                    "case {case:?}: expected the refused writes to have stored nothing, got {:?}",
                    listed["tags"]
                );
            }
        }
    }
}

/// RULE: the resource an `arn` addresses is the one its resource segment names among
/// the connections the called endpoint holds, so a LIVE connection is reached through
/// its own endpoint whichever Region its ARN spells — the listing reports that
/// connection's tags, a write lands on that connection and the identifier-addressed
/// reader reads the result back.
#[tokio::test]
async fn a_live_connection_is_reached_whatever_region_its_arn_spells() {
    let emulator = Emulator::new();
    let initial: BTreeMap<String, String> = [("env", "test"), ("team", "network")]
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();

    for (seed, caller) in CALLER_REGIONS.into_iter().enumerate() {
        let places = placements_in(&emulator, caller).await;
        for (offset, (name, segment)) in region_segments(NEVER_ALLOCATED_IDS[0])
            .into_iter()
            .enumerate()
        {
            // One connection per row, on a placement of the Region the request
            // addresses, so the rows differ in the environment and bandwidth too.
            let placement = &places[(seed + offset) % places.len()];
            let live = create_with_tags_in(
                &emulator,
                caller,
                placement,
                3_000 + seed * 10 + offset,
                &initial,
            )
            .await;
            let id = text(&live, "id");
            let stored_arn = text(&live, "arn");
            let respelled = connection_arn(PARTITION, &segment, ACCOUNT_ID, &id);
            let case = format!("{name} / {id} / signed for {caller}");
            assert_ne!(
                respelled, stored_arn,
                "case {case:?}: expected the row's ARN to differ from the stored one in its Region segment"
            );

            // The listing: this connection's own tag set, through an ARN whose Region
            // segment is not the one the resource was created in.
            let listed = emulator
                .ic_ok_in(caller, TAG_READER, json!({ "arn": respelled }))
                .await;
            assert_eq!(
                tags_of(&listed),
                initial,
                "case {case:?}: expected the live connection's tags {initial:?}, got {:?}",
                listed["tags"]
            );

            // A write through the same ARN lands on the same connection, and the
            // identifier-addressed reader reads the result back.
            emulator
                .ic_ok_in(
                    caller,
                    "TagResource",
                    json!({ "arn": respelled, "tags": { "owner": "ops" } }),
                )
                .await;
            emulator
                .ic_ok_in(
                    caller,
                    "UntagResource",
                    json!({ "arn": respelled, "tagKeys": ["team"] }),
                )
                .await;
            let expected: BTreeMap<String, String> = [("env", "test"), ("owner", "ops")]
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect();
            let fetched = emulator
                .ic_ok_in(caller, "GetConnection", json!({ "identifier": id }))
                .await;
            assert_eq!(
                tags_of(&fetched["connection"]),
                expected,
                "case {case:?}: expected the writes to land on the connection the id names, got {:?}",
                fetched["connection"]["tags"]
            );
            // And the resource's own ARN reports the same set, so the two spellings
            // address one resource rather than two.
            let through_stored = emulator
                .ic_ok_in(caller, TAG_READER, json!({ "arn": stored_arn }))
                .await;
            assert_eq!(
                tags_of(&through_stored),
                expected,
                "case {case:?}: expected the stored ARN to report the same set, got {:?}",
                through_stored["tags"]
            );
        }
    }
}

/// RULE: the scope an ARN-addressed request IS judged against is the ARN's partition
/// and account — an ARN carrying either of another scope is a fault in the request
/// (`InterconnectValidationException`, HTTP 400) from every one of the three
/// operations, the READ included, whatever Region segment it spells.
#[tokio::test]
async fn an_arn_of_another_account_or_partition_is_a_request_fault() {
    let emulator = Emulator::new();

    for caller in CALLER_REGIONS {
        // Each row is out of the request's scope by exactly one field, and carries a
        // Region segment that is not the called one — so what refuses it is the field,
        // not the Region.
        let rows = vec![
            (
                "another account",
                connection_arn(PARTITION, "eu-west-1", "123456789012", NEVER_ALLOCATED_IDS[0]),
            ),
            (
                "an account differing in one digit",
                connection_arn(PARTITION, "eu-west-1", "000000000001", NEVER_ALLOCATED_IDS[1]),
            ),
            (
                "another partition",
                connection_arn("aws-cn", "eu-west-1", ACCOUNT_ID, NEVER_ALLOCATED_IDS[0]),
            ),
            (
                "the government partition",
                connection_arn("aws-us-gov", "eu-west-1", ACCOUNT_ID, NEVER_ALLOCATED_IDS[1]),
            ),
        ];

        for (name, arn) in &rows {
            for (operation, body) in arn_operations() {
                let case = format!("{name} / signed for {caller} / {operation}");
                let (status, answer) = emulator.ic_in(caller, operation, body(arn)).await;
                // The scope refusal's own sentence is judged through the shared judge
                // rather than as text: what this suite pins is that the field, and not
                // the Region segment, is what refuses the ARN.
                assert_answers_fault(
                    &case,
                    operation,
                    Fault::OutOfScope,
                    arn,
                    status,
                    &answer,
                );
                // The READ is refused too: an ARN of another scope is not an ARN this
                // request may read, which is a different answer from the empty tag set
                // an ARN of this scope resolving to nothing gets.
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected the refusal to reach the read as well, got {status} with {answer:?}"
                );
            }
        }
    }
}

/// RULE: the answer follows the resource for the two WRITES — a connection whose
/// delete the clock has settled into the terminal `deleted` state takes no tag write,
/// through every Region spelling of its ARN — while the READ follows the stored
/// RECORD: it reports the tag set that record still holds, through every spelling, for
/// as long as the store keeps it readable.
#[tokio::test]
async fn a_settled_delete_takes_no_write_whatever_region_its_arn_spells() {
    let emulator = Emulator::new();
    let caller = CALLER_REGIONS[1];
    let places = placements_in(&emulator, caller).await;
    let initial: BTreeMap<String, String> = [("env".to_string(), "test".to_string())]
        .into_iter()
        .collect();
    let doomed = create_with_tags_in(&emulator, caller, &places[0], 3_500, &initial).await;
    let id = text(&doomed, "id");
    let stored_arn = text(&doomed, "arn");
    let respelled = connection_arn(PARTITION, "eu-west-1", ACCOUNT_ID, &id);

    let deleted = emulator
        .ic_ok_in(caller, "DeleteConnection", json!({ "identifier": id }))
        .await;
    assert_eq!(
        text(&deleted["connection"], "state"),
        "deleting",
        "case \"straight after the delete\": expected the transient state, got {:?}",
        deleted["connection"]["state"]
    );
    // Still being torn down, so the record is still there to be addressed — through the
    // respelled ARN exactly as through the stored one.
    let listed = emulator
        .ic_ok_in(caller, TAG_READER, json!({ "arn": respelled }))
        .await;
    assert_eq!(
        tags_of(&listed),
        initial,
        "case \"while deleting\": expected the tags of a resource that still exists, got {:?}",
        listed["tags"]
    );

    // The terminal state is waited for by POLLING the record, never by sleeping a span.
    let settled = emulator
        .connection_in_state(caller, &id, SETTLED_DELETE_STATE)
        .await;
    assert_eq!(
        text(&settled, "state"),
        SETTLED_DELETE_STATE,
        "case \"after the delete settles\": expected the terminal state, got {:?}",
        settled["state"]
    );

    for (name, arn) in [
        ("its own ARN", stored_arn.clone()),
        ("another Region's spelling", respelled.clone()),
    ] {
        let case = format!("after the delete settles / {name}");
        for (operation, body) in arn_operations() {
            let (status, answer) = emulator.ic_in(caller, operation, body(&arn)).await;
            if operation == TAG_READER {
                assert_eq!(
                    status, 200,
                    "case {case:?} on {operation}: expected the record to stay readable, got {status} with {answer:?}"
                );
                assert_eq!(
                    tags_of(&answer),
                    tags_of(&settled),
                    "case {case:?} on {operation}: expected the record's own tag set {:?}, got {:?}",
                    settled["tags"],
                    answer["tags"]
                );
                continue;
            }
            assert_answers_fault(&case, operation, Fault::NoSuchConnection, &arn, status, &answer);
            let reported = message(&answer);
            assert_eq!(
                reported, RESOURCE_ABSENT_MESSAGE,
                "case {case:?} on {operation}: expected the fixed not-found sentence, got {reported:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The MINTING side: the Region segment the service writes itself
// ---------------------------------------------------------------------------

/// The longest a Region LABEL is, taken from the workspace's one statement of that
/// grammar (`service_common::arn::MAX_REGION_LENGTH`: every AWS model's `*Arn` pattern
/// bounds the field at `[a-z0-9-]{1,20}`), so the rows below can sit on the published
/// bound and one character past it without restating the figure.
const MAX_REGION_LABEL: usize = service_common::arn::MAX_REGION_LENGTH;

/// `EnvironmentId` is modelled `@length(min: 1, max: 64)`
/// (`smithy_query(query="shape",shape="EnvironmentId")`): the second identifier this
/// service derives from the Region a request is served in.
const ENVIRONMENT_ID_LENGTH: (usize, usize) = (1, 64);

/// The two prefixes `ConnectionId`'s `^(mcc|lmcc)-[a-z0-9]{8}$` pattern allows
/// (`smithy_query(query="shape",shape="ConnectionId")`), and the width of what follows
/// one — what the resource segment of a minted ARN is checked against.
const CONNECTION_ID_PREFIXES: [&str; 2] = ["mcc", "lmcc"];
const CONNECTION_ID_SUFFIX_WIDTH: usize = 8;

/// A Region label of exactly `length` characters, inside the `[a-z0-9-]` charset.
///
/// Shared with the suites whose rows sweep the WIDTH of a request's region text, so one
/// statement of the charset serves them all.
pub(crate) fn label_of_length(length: usize) -> String {
    let mut label = String::from("us-");
    while label.chars().count() < length {
        label.push('a');
    }
    label.truncate(length);
    label
}

/// One row: the case, the text the request's SigV4 credential scope carries in its
/// region field, and the Region the service must then serve that request in.
pub(crate) type SigningRegion = (&'static str, String, String);

/// The rows: what a request can be signed for, and the Region it is served in.
///
/// A credential scope's region field is the text between the date and the signing name,
/// which the framework bounds by nothing but "non-empty and carrying no `/`" — so these
/// are the forms it can take. Text inside the label grammar IS the Region the request
/// addresses; anything else names no Region an endpoint has, so the service's own
/// [`DEFAULT_REGION`] serves the request instead.
///
/// Shared with every suite whose rule is about a value DERIVED from that text, so the
/// forms a credential scope can carry are stated once rather than once per identifier
/// they travel in.
pub(crate) fn signing_regions() -> Vec<SigningRegion> {
    let default = DEFAULT_REGION.to_string();
    vec![
        (
            "a deployed Region label",
            "ap-southeast-2".to_string(),
            "ap-southeast-2".to_string(),
        ),
        (
            "a Region label this service's facility table does not name",
            "eu-north-2".to_string(),
            "eu-north-2".to_string(),
        ),
        ("a one-character label", "r".to_string(), "r".to_string()),
        (
            "a label at the published bound",
            label_of_length(MAX_REGION_LABEL),
            label_of_length(MAX_REGION_LABEL),
        ),
        (
            "one character past the published bound",
            label_of_length(MAX_REGION_LABEL + 1),
            default.clone(),
        ),
        (
            "a region field carrying a colon, which an ARN's Region field cannot hold",
            "us:east".to_string(),
            default.clone(),
        ),
        (
            "a region field long enough to push a minted ARN past its modelled length",
            "a".repeat(120),
            default.clone(),
        ),
        (
            "an upper-case region field",
            "US-EAST-1".to_string(),
            default.clone(),
        ),
        (
            "a region field carrying an underscore",
            "us_east_1".to_string(),
            default.clone(),
        ),
        (
            "a region field carrying a host label",
            "us-east-1.example.test".to_string(),
            default,
        ),
    ]
}

/// Assert `arn` is a value `AmazonResourceName` itself admits, carrying `region` in its
/// Region field: the fields the member's pattern spells out, a resource segment that is
/// a `ConnectionId`, and a length inside the modelled [`ARN_LENGTH`]. Checked
/// structurally, so the suite needs no regex engine, and through the crate's own parse,
/// which is what every ARN-addressed operation resolves the value with.
fn assert_minted_arn(case: &str, arn: &str, region: &str) {
    let prefix = format!("arn:{PARTITION}:{SIGNING_NAME}:{region}:{ACCOUNT_ID}:connection/");
    let Some(id) = arn.strip_prefix(prefix.as_str()) else {
        panic!("case {case:?}: expected a minted ARN starting {prefix:?}, got {arn:?}");
    };
    let (id_prefix, suffix) = id.split_once('-').unwrap_or((id, ""));
    assert!(
        CONNECTION_ID_PREFIXES.contains(&id_prefix)
            && suffix.chars().count() == CONNECTION_ID_SUFFIX_WIDTH
            && suffix
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()),
        "case {case:?}: expected a ConnectionId resource segment, got {id:?} in {arn:?}"
    );
    let length = arn.chars().count();
    assert!(
        (ARN_LENGTH.0..=ARN_LENGTH.1).contains(&length),
        "case {case:?}: AmazonResourceName is @length{ARN_LENGTH:?}, got {length} characters in {arn:?}"
    );
    let parsed = parse_connection_arn(arn).unwrap_or_else(|| {
        panic!("case {case:?}: expected the crate's own ARN parse to resolve {arn:?}")
    });
    assert_eq!(
        parsed.region, region,
        "case {case:?}: expected the Region field {region:?} in {arn:?}, got {:?}",
        parsed.region
    );
}

/// RULE: the Region segment of a MINTED `arn` is the Region the request is served in —
/// its credential scope's region field when that text is a Region label, the service's
/// own Region otherwise — so what a create hands back is always inside
/// `AmazonResourceName`'s own `@length`/`@pattern`, and every ARN-addressed operation
/// resolves it. The `environmentId` the same Region yields is checked beside it, because
/// it is the other identifier derived from that text and the model bounds it too.
#[tokio::test]
async fn a_minted_arn_is_inside_its_member_and_addressable_whatever_was_signed_for() {
    let emulator = Emulator::new();
    let initial: BTreeMap<String, String> = [("env".to_string(), "test".to_string())]
        .into_iter()
        .collect();
    let mut minted: Vec<String> = Vec::new();

    for (seed, (case, signed, served)) in signing_regions().into_iter().enumerate() {
        // The catalog the endpoint publishes is the SERVED Region's own, and its
        // `environmentId` is inside the length the model gives `EnvironmentId`.
        let places = placements_in(&emulator, &signed).await;
        let served_places = placements_in(&emulator, &served).await;
        assert_eq!(
            places, served_places,
            "case {case:?}: expected the catalog of {served:?}, got {places:?}"
        );
        for (environment_id, _) in &places {
            let length = environment_id.chars().count();
            assert!(
                (ENVIRONMENT_ID_LENGTH.0..=ENVIRONMENT_ID_LENGTH.1).contains(&length),
                "case {case:?}: EnvironmentId is @length{ENVIRONMENT_ID_LENGTH:?}, got {length} characters in {environment_id:?}"
            );
        }

        // One connection per row, on a placement of the catalog that endpoint publishes,
        // so the rows differ in the environment and the bandwidth too.
        let placement = &places[seed % places.len()];
        let created =
            create_with_tags_in(&emulator, &signed, placement, 4_000 + seed, &initial).await;
        let id = text(&created, "id");
        let arn = text(&created, "arn");
        assert_minted_arn(case, &arn, &served);
        minted.push(arn.clone());

        // The resource that ARN names is addressable by every operation whose input
        // member carries the same constraints: the reader reports this connection's own
        // tags, and both writes land on it.
        for (operation, body) in arn_operations() {
            let (status, answer) = emulator.ic_in(&signed, operation, body(&arn)).await;
            assert_eq!(
                status, 200,
                "case {case:?} on {operation}: expected the minted ARN to address its own connection, got {status} with {answer:?}"
            );
            if operation == TAG_READER {
                assert_eq!(
                    tags_of(&answer),
                    initial,
                    "case {case:?} on {operation}: expected the connection's own tags {initial:?}, got {:?}",
                    answer["tags"]
                );
            }
        }

        // The writes above tag `env` and then remove it, so the identifier-addressed
        // reader shows the empty set they left — a round trip through the minted ARN.
        let fetched = emulator
            .ic_ok_in(&signed, "GetConnection", json!({ "identifier": id }))
            .await;
        assert_eq!(
            tags_of(&fetched["connection"]),
            BTreeMap::new(),
            "case {case:?}: expected the writes through the minted ARN to have landed, got {:?}",
            fetched["connection"]["tags"]
        );
        assert_eq!(
            text(&fetched["connection"], "arn"),
            arn,
            "case {case:?}: expected the stored record to carry the minted ARN {arn:?}"
        );
    }

    let mut distinct = minted.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(
        distinct.len(),
        minted.len(),
        "each create must mint its own ARN, got {minted:?}"
    );
}

/// RULE: what the attach-point listing publishes is exactly what a create may send back,
/// so the `identifier` of an ARN attach point — a minted `Connection$arn` — is accepted
/// as `attachPoint.arn` on a later create through the same endpoint, whatever region text
/// the requests were signed for.
#[tokio::test]
async fn a_minted_arn_is_offered_back_as_an_attach_point_whatever_was_signed_for() {
    let emulator = Emulator::new();
    let untagged: BTreeMap<String, String> = BTreeMap::new();

    for (seed, (case, signed, served)) in signing_regions().into_iter().enumerate() {
        let places = placements_in(&emulator, &signed).await;
        let placement = &places[seed % places.len()];
        let created =
            create_with_tags_in(&emulator, &signed, placement, 4_500 + seed, &untagged).await;
        let id = text(&created, "id");
        let arn = text(&created, "arn");
        assert_minted_arn(case, &arn, &served);

        // The connectivity behind the handle has to BE there before the connection is an
        // attach point, so the state is POLLED rather than slept for.
        let provisioned = emulator.provisioned_connection(&signed, &id).await;
        assert_eq!(
            text(&provisioned, "arn"),
            arn,
            "case {case:?}: expected the provisioned record to carry the minted ARN {arn:?}"
        );

        let listed = emulator.attach_points_in(&signed, &placement.0).await;
        let offered = of_type(&listed, ATTACH_POINT_TYPE_ARN);
        let descriptor = offered
            .iter()
            .find(|descriptor| text(descriptor, "identifier") == arn)
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected the listing to offer {arn:?} as an attach point, got {:?}",
                    identifiers(&offered)
                )
            });

        // The identifier the listing published, sent straight back to a create.
        let mut request = Map::new();
        request.insert("environmentId".to_string(), json!(placement.0));
        request.insert("bandwidth".to_string(), json!(placement.1));
        request.insert("attachPoint".to_string(), attach_point_of(descriptor));
        request.insert(
            "description".to_string(),
            json!(format!("attach point case {seed}")),
        );
        if let Some(remote_account) =
            remote_account_for(&emulator.environment_in(&signed, &placement.0).await)
        {
            request.insert("remoteAccount".to_string(), remote_account);
        }
        let attached = emulator
            .ic_ok_in(&signed, "CreateConnection", Value::Object(request))
            .await;
        let connection = attached["connection"].clone();
        assert_eq!(
            connection["attachPoint"],
            json!({ "arn": arn }),
            "case {case:?}: expected the create to attach to the listed identifier, got {:?}",
            connection["attachPoint"]
        );
        assert_minted_arn(case, &text(&connection, "arn"), &served);
    }
}

/// RULE at the MINT itself: the ARN this service builds carries a Region LABEL whatever
/// text it is handed, so no request can take a minted ARN outside the member it travels
/// on. Swept over every region length a credential scope could carry — the one dimension
/// that decides whether the value still fits — and over both id prefixes, so the longest
/// resource segment is covered as well as the shortest.
#[test]
fn the_mint_bounds_the_region_segment_for_every_region_text() {
    for id in ["mcc-1a2b3c4d", "lmcc-0z9y8x7w"] {
        for length in 1..=200 {
            let candidate = label_of_length(length);
            let case = format!("a region field of {length} characters / {id}");
            let served = if length <= MAX_REGION_LABEL {
                candidate.as_str()
            } else {
                DEFAULT_REGION
            };
            assert_minted_arn(&case, &mint_connection_arn(&candidate, id), served);
        }
        // The same bound holds for text the charset rejects at any length.
        for candidate in [
            "us:east",
            "US-EAST-1",
            "us_east_1",
            "us-east-1.example.test",
            "us east 1",
            "us-east-1/",
            "",
        ] {
            let case = format!("the region field {candidate:?} / {id}");
            assert_minted_arn(&case, &mint_connection_arn(candidate, id), DEFAULT_REGION);
        }
    }
}
