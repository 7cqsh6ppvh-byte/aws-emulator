// SPDX-License-Identifier: CC0-1.0

//! End-to-end suite for `ListAttachPoints`, driven over the wire through the shared
//! `crate::emulator` harness (Interconnect and Direct Connect on one engine, as the
//! assembled emulator mounts them).
//!
//! One form of attach point is a Direct Connect gateway of the account, so every row
//! below creates its gateways through Direct Connect and then reads them back here. Each
//! assertion is about a RULE, checked over a table built from the LIVE seeded
//! Environment catalog and from the LIVE gateways rather than from a copy of either: a
//! row differs in the environment, the provider kind, the gateway's name and ASN, how
//! many gateways the account holds, the page size, and the shape of the identifier the
//! caller sends. The other form — an attach point naming a Connection of the account by
//! ARN — has its own suite (`crate::arn_attach_points_are_listed`).

use std::collections::BTreeSet;

use serde_json::{json, Map, Value};

use service_com_amazonaws_interconnect_interconnect::state::{
    attach_point_descriptor, is_attach_point_identifier_text,
};

use crate::emulator::{
    attach_point_of, available_bandwidths, carries_connections, creatable_environments, identifiers,
    of_type, remote_account_for, text, Emulator, ATTACH_POINT_TYPE, ATTACH_POINT_TYPE_ARN,
    CONNECTION_READY_STATE, DEFAULT_SIGNING_REGION,
};

/// `MaxResults` is modelled `@range(min: 1, max: 100)`, so these are the published
/// bounds a page size may take, and 0 / 101 are the first values past them.
const MAX_RESULTS_BOUNDS: [i64; 2] = [1, 100];
const MAX_RESULTS_PAST_BOUNDS: [i64; 2] = [0, 101];

/// The gateway rows every suite below builds its account state from: the name's shape
/// and the `amazonSideAsn` differ per row (absent, and one from each private range
/// `CreateDirectConnectGatewayRequest$amazonSideAsn` documents), so no assertion can be
/// keyed to one form of gateway.
const GATEWAY_ROWS: [(&str, Option<i64>); 3] = [
    ("ic-attach-default-asn", None),
    ("ic attach spaced name", Some(64_512)),
    ("ic-attach-32bit-asn", Some(4_200_000_000)),
];

/// `DirectConnectGatewayAttachPoint`: length exactly 36 and
/// `^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$`.
fn is_dxgw_identifier(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    value.len() == 36
        && groups.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&groups)
            .all(|(len, group)| group.len() == *len)
        && groups
            .iter()
            .all(|group| group.chars().all(|c| c.is_ascii_hexdigit()))
}

// ---------------------------------------------------------------------------
// The attach points an Environment offers
// ---------------------------------------------------------------------------

/// RULE: `ListAttachPoints` reports the Direct Connect gateways the ACCOUNT holds that
/// are valid for the Environment asked about — nothing while it holds none, and nothing
/// at all for an Environment that can carry no Connection — each with every member
/// `AttachPointDescriptor` requires, and reading it changes nothing a later caller sees.
#[tokio::test]
async fn an_environment_reports_the_accounts_gateways_it_can_carry_a_connection_on() {
    let emulator = Emulator::new();
    let catalog = emulator.environments().await;
    assert!(
        !catalog.is_empty(),
        "case \"catalog\": expected the seeded Environment catalog to be non-empty, got {catalog:?}"
    );

    // An account that holds no gateway has nothing to attach a Connection to, so every
    // environment reports an EMPTY listing rather than a descriptor for a gateway that
    // does not exist.
    for environment in &catalog {
        let id = text(environment, "environmentId");
        let empty = emulator.attach_points(&id).await;
        assert!(
            empty.is_empty(),
            "case {id:?}: expected no attach point while the account holds no gateway, got {empty:?}"
        );
    }

    let gateways = emulator.ready_gateways(&GATEWAY_ROWS).await;
    let owned: BTreeSet<String> = gateways.iter().cloned().collect();

    // One row per environment: they differ in the provider kind, the location and the
    // state. An environment that can carry a Connection reports the account-owned
    // gateways; one that can carry none reports no attach point, because an attach point
    // is where a Connection on THAT environment would logically connect.
    for environment in &catalog {
        let id = text(environment, "environmentId");
        let expected = if carries_connections(environment) {
            owned.clone()
        } else {
            BTreeSet::new()
        };
        let listed = emulator.attach_points(&id).await;
        assert_eq!(
            identifiers(&listed),
            expected,
            "case {id:?}: expected the attach points valid for this environment, got {listed:?}"
        );

        // The largest page a caller may ask for is the last one: `nextToken` comes back
        // only when results remain, so at `MaxResults`' published ceiling there is none
        // and the single page is the whole listing.
        let one_page = emulator
            .ic_ok(
                "ListAttachPoints",
                json!({ "environmentId": id, "maxResults": MAX_RESULTS_BOUNDS[1] }),
            )
            .await;
        assert!(
            one_page["nextToken"].is_null(),
            "case {id:?}: expected the largest page to be the last one, got {one_page:?}"
        );
        assert_eq!(
            one_page["attachPoints"].as_array().cloned().unwrap_or_default(),
            listed,
            "case {id:?}: expected the largest page to carry the whole listing, got {:?}",
            one_page["attachPoints"]
        );

        let mut seen = BTreeSet::new();
        for descriptor in &listed {
            assert_eq!(
                text(descriptor, "type"),
                ATTACH_POINT_TYPE,
                "case {id:?}: expected the only modelled AttachPointType, got {:?}",
                descriptor["type"]
            );
            let identifier = text(descriptor, "identifier");
            assert!(
                is_dxgw_identifier(&identifier),
                "case {id:?}: expected a DirectConnectGateway UUID identifier, got {identifier:?}"
            );
            assert!(
                !text(descriptor, "name").is_empty(),
                "case {id:?}: expected a descriptive name, got {:?}",
                descriptor["name"]
            );
            assert!(
                seen.insert(identifier.clone()),
                "case {id:?}: expected distinct identifiers, got {identifier:?} twice"
            );
        }

        // A read must not change what a later caller sees: the second call reports
        // byte-identical descriptors in the same order.
        let again = emulator.attach_points(&id).await;
        assert_eq!(
            again, listed,
            "case {id:?}: expected a repeated read to report the same attach points, got {again:?}"
        );
    }

    // Each descriptor's `name` is the gateway's own, as Direct Connect reports it — so
    // the two services agree about what the attach point is called.
    let described = emulator
        .dx_ok("DescribeDirectConnectGateways", json!({}))
        .await;
    let names: Vec<(String, String)> = described["directConnectGateways"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|gateway| {
            (
                text(gateway, "directConnectGatewayId"),
                text(gateway, "directConnectGatewayName"),
            )
        })
        .collect();
    let first_environment = catalog
        .iter()
        .find(|environment| carries_connections(environment))
        .map(|environment| text(environment, "environmentId"))
        .expect("the seeded catalog offers an environment that carries connections");
    for descriptor in emulator.attach_points(&first_environment).await {
        let identifier = text(&descriptor, "identifier");
        let expected = names
            .iter()
            .find(|(id, _)| *id == identifier)
            .map(|(_, name)| name.clone());
        let expected = expected.unwrap_or_else(|| {
            panic!("case {identifier:?}: expected Direct Connect to hold the listed gateway, it reports {names:?}")
        });
        assert_eq!(
            text(&descriptor, "name"),
            expected,
            "case {identifier:?}: expected the gateway's own name, got {:?}",
            descriptor["name"]
        );
    }
}

/// RULE: a paged walk, at any page size, yields exactly the unpaged listing in the
/// same order, and a `nextToken` comes back exactly when results remain.
#[tokio::test]
async fn attach_point_pages_walk_each_environment_without_repeats_or_gaps() {
    let emulator = Emulator::new();
    emulator.ready_gateways(&GATEWAY_ROWS).await;

    for environment in emulator.environments().await {
        let id = text(&environment, "environmentId");
        let all = emulator.attach_points(&id).await;
        let expected_len = if carries_connections(&environment) {
            GATEWAY_ROWS.len()
        } else {
            0
        };
        assert_eq!(
            all.len(),
            expected_len,
            "case {id:?}: expected {expected_len} attach points valid for this environment, got {all:?}"
        );

        // Rows differ in page size: every size from one item to one past the whole
        // listing, so both the "exactly fits" and the "one page only" cases are
        // covered however many attach points the account holds.
        for page_size in 1..=(all.len() + 1) {
            let mut walked: Vec<Value> = Vec::new();
            let mut token: Option<String> = None;
            let mut pages = 0;
            loop {
                let mut request = Map::new();
                request.insert("environmentId".to_string(), json!(id));
                request.insert("maxResults".to_string(), json!(page_size));
                if let Some(token) = &token {
                    request.insert("nextToken".to_string(), json!(token));
                }
                let listed = emulator
                    .ic_ok("ListAttachPoints", Value::Object(request))
                    .await;
                let page = listed["attachPoints"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                assert!(
                    page.len() <= page_size,
                    "case {id:?}/page size {page_size}: expected at most {page_size} per page, got {}",
                    page.len()
                );
                walked.extend(page);
                token = listed["nextToken"].as_str().map(str::to_string);
                pages += 1;
                assert!(
                    pages <= all.len() + 2,
                    "case {id:?}/page size {page_size}: expected the walk to terminate, got {pages} pages"
                );
                if token.is_none() {
                    break;
                }
            }
            assert_eq!(
                walked, all,
                "case {id:?}/page size {page_size}: expected the paged walk to equal the unpaged listing, got {walked:?}"
            );
        }

        // Each published `MaxResults` bound is accepted; the first value past either
        // bound is refused by the modelled range rather than silently clamped. A page is
        // as long as the listing allows, which is nothing at all on an environment that
        // carries no Connection.
        for max_results in MAX_RESULTS_BOUNDS {
            let listed = emulator
                .ic_ok(
                    "ListAttachPoints",
                    json!({ "environmentId": id, "maxResults": max_results }),
                )
                .await;
            let page = listed["attachPoints"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert!(
                page.len() == all.len().min(max_results as usize),
                "case {id:?}/maxResults {max_results}: expected a page of {}, got {}",
                all.len().min(max_results as usize),
                page.len()
            );
        }
        for max_results in MAX_RESULTS_PAST_BOUNDS {
            let (status, body) = emulator
                .ic(
                    "ListAttachPoints",
                    json!({ "environmentId": id, "maxResults": max_results }),
                )
                .await;
            assert_eq!(
                status, 400,
                "case {id:?}/maxResults {max_results}: expected HTTP 400 for a page size outside the modelled range, got {status} with {body:?}"
            );
        }

        // A cursor this operation did not issue is refused, not answered with an
        // empty page: a hand-made token, a bare identifier, the other list
        // operations' cursors, and this operation's own tag with no key.
        for token in [
            "not-a-cursor",
            id.as_str(),
            "env:env-csp-azure-us-east-1",
            "conn:mcc-00000000",
            "ap:",
        ] {
            let (status, body) = emulator
                .ic(
                    "ListAttachPoints",
                    json!({ "environmentId": id, "nextToken": token }),
                )
                .await;
            assert_eq!(
                status, 400,
                "case {id:?}/token {token:?}: expected HTTP 400 for a cursor ListAttachPoints never issued, got {status} with {body:?}"
            );
            assert!(
                text(&body, "__type").contains("InterconnectValidationException"),
                "case {id:?}/token {token:?}: expected InterconnectValidationException, got {body:?}"
            );
        }
    }
}

/// RULE: attach points are listed FOR an Environment, so an `environmentId` the
/// catalog does not hold is refused — `InterconnectClientException` (HTTP 400), the
/// same classification `GetEnvironment` gives that id — never an empty page.
#[tokio::test]
async fn unknown_environment_is_refused_rather_than_answered_empty() {
    let emulator = Emulator::new();
    let catalog = emulator.environments().await;
    let known = text(&catalog[0], "environmentId");

    // Rows differ in the SHAPE of the absent id: unrelated, a prefix of a real one, a
    // real one with a suffix, a case variant, and the longest id the member allows
    // (`EnvironmentId` is `@length(min: 1, max: 64)`).
    let mut cases: Vec<String> = vec![
        "env-does-not-exist".to_string(),
        known[..known.len() - 1].to_string(),
        format!("{known}-extra"),
        known.to_ascii_uppercase(),
        "e".repeat(64),
        "e".to_string(),
    ];
    cases.retain(|candidate| *candidate != known);

    for case in cases {
        let (status, body) = emulator
            .ic("ListAttachPoints", json!({ "environmentId": case }))
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for an environment the catalog does not hold, got {status} with {body:?}"
        );
        assert!(
            text(&body, "__type").contains("InterconnectClientException"),
            "case {case:?}: expected InterconnectClientException, got {body:?}"
        );
        // And the same id is still refused by GetEnvironment, so the two reads agree.
        let (get_status, get_body) = emulator
            .ic("GetEnvironment", json!({ "id": case }))
            .await;
        assert_eq!(
            get_status, 400,
            "case {case:?}: expected GetEnvironment to agree the environment is absent, got {get_status} with {get_body:?}"
        );
    }

    // An id outside the member's length is refused by the modelled constraint
    // (`@length(min: 1, max: 64)`), one past each published bound.
    for case in ["".to_string(), "e".repeat(65)] {
        let (status, body) = emulator
            .ic("ListAttachPoints", json!({ "environmentId": case }))
            .await;
        assert_eq!(
            status, 400,
            "case {:?}: expected HTTP 400 for an environmentId outside the modelled length, got {status} with {body:?}",
            case.len()
        );
    }
}

/// RULE: every attach point `ListAttachPoints` reports for an Environment is usable as
/// that Environment's `CreateConnection$attachPoint` — in whichever member of the union
/// its `type` names — and the stored connection reports the attach point it was created
/// with, so the listing and the connection agree.
#[tokio::test]
async fn a_listed_attach_point_creates_a_connection_that_reports_it_back() {
    let emulator = Emulator::new();
    emulator.ready_gateways(&GATEWAY_ROWS).await;

    let mut rows = 0;
    for environment in emulator.environments().await {
        let id = text(&environment, "environmentId");
        // `Environment$bandwidths.available` is "the list of currently available
        // bandwidths": an environment offering none (the `unavailable` state) takes no
        // new connections, so there is nothing to round-trip there.
        let available: Vec<String> = environment["bandwidths"]["available"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|bandwidth| bandwidth.as_str().unwrap_or_default().to_string())
            .collect();
        if available.is_empty() {
            continue;
        }

        let before = emulator.attach_points(&id).await;

        // One row per (attach point, bandwidth) pair the environment offers.
        for (index, descriptor) in before.iter().enumerate() {
            let identifier = text(descriptor, "identifier");
            let bandwidth = &available[index % available.len()];
            // The member the descriptor's own `type` names: it "will dictate the syntax
            // of the identifier", so a listed attach point is offered back in the form
            // the listing reported it in.
            let attach_point = attach_point_of(descriptor);
            let mut request = Map::new();
            request.insert("environmentId".to_string(), json!(id));
            request.insert("bandwidth".to_string(), json!(bandwidth));
            request.insert("attachPoint".to_string(), attach_point.clone());
            if let Some(remote_account) = remote_account_for(&environment) {
                request.insert("remoteAccount".to_string(), remote_account);
            }
            let created = emulator
                .ic_ok("CreateConnection", Value::Object(request))
                .await;
            let connection = &created["connection"];
            let case = format!("{id} / {identifier} / {bandwidth}");
            assert_eq!(
                connection["attachPoint"], attach_point,
                "case {case:?}: expected the listed attach point on the created connection, got {:?}",
                connection["attachPoint"]
            );

            // Round trip: the reader reports the same attach point the listing gave.
            let fetched = emulator
                .ic_ok(
                    "GetConnection",
                    json!({ "identifier": text(connection, "id") }),
                )
                .await;
            assert_eq!(
                fetched["connection"]["attachPoint"], attach_point,
                "case {case:?}: expected GetConnection to report the same attach point, got {:?}",
                fetched["connection"]["attachPoint"]
            );

            // And the connection is found by filtering on that attach point, so one
            // record backs the listing, the get and the filter.
            let filtered = emulator
                .ic_ok(
                    "ListConnections",
                    json!({ "environmentId": id, "attachPoint": attach_point }),
                )
                .await;
            let ids: Vec<String> = filtered["connections"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|summary| text(summary, "id"))
                .collect();
            assert!(
                ids.contains(&text(connection, "id")),
                "case {case:?}: expected the connection among the ones filtered on its attach point, got {ids:?}"
            );
            rows += 1;
        }

        // A Connection does not consume an attach point: the account's gateways are the
        // same descriptors in the same order after the creates as before them. What the
        // creates CAN add is an ARN attach point of their own, once the clock has carried
        // a new connection to `available` — so every descriptor the listing offered is
        // still offered, and anything new is one of those.
        let after = emulator.attach_points(&id).await;
        assert_eq!(
            of_type(&after, ATTACH_POINT_TYPE),
            of_type(&before, ATTACH_POINT_TYPE),
            "case {id:?}: expected the gateway attach points to be unchanged by creates, got {after:?}"
        );
        for descriptor in &before {
            assert!(
                after.contains(descriptor),
                "case {id:?}: expected the listing still to offer {descriptor:?}, got {after:?}"
            );
        }
        let provisioned: BTreeSet<String> = provisioned_arns(&emulator).await;
        for descriptor in of_type(&after, ATTACH_POINT_TYPE_ARN) {
            assert!(
                provisioned.contains(&text(&descriptor, "identifier")),
                "case {id:?}: expected an ARN attach point to name a fully provisioned connection of the account, got {descriptor:?} with {provisioned:?}"
            );
        }
    }
    assert!(
        rows >= 2,
        "case \"coverage\": expected the table to span at least two attach points, got {rows}"
    );
}

/// The `arn`s of the connections the default Region's endpoint reports in the state the
/// model documents as fully provisioned — which is the set an ARN attach point names one
/// of.
async fn provisioned_arns(emulator: &Emulator) -> BTreeSet<String> {
    let listed = emulator
        .ic_ok(
            "ListConnections",
            json!({ "state": CONNECTION_READY_STATE, "maxResults": 100 }),
        )
        .await;
    listed["connections"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|summary| text(summary, "arn"))
        .collect()
}

// ---------------------------------------------------------------------------
// What a descriptor may publish at all
// ---------------------------------------------------------------------------

/// The account every ARN this emulator mints carries, and so the account field a
/// well-formed row carries.
const ACCOUNT_ID: &str = engine::EMULATOR_ACCOUNT_ID;

/// A `ConnectionId` spelled the way `ConnectionId`'s `^(mcc|lmcc)-[a-z0-9]{8}$` pattern
/// spells one, which is the resource field `AttachPoint$arn`'s pattern ends in.
const CONNECTION_ID: &str = "mcc-00000000";

/// The `@length` the model gives `AttachPoint$arn`
/// (`smithy_query(query="shape",shape="AttachPoint")`).
const ARN_LENGTH: (usize, usize) = (59, 150);

/// The `@length` the model gives `AttachPoint$directConnectGateway` — one value, because
/// the member is modelled `@length(36, 36)`.
const GATEWAY_LENGTH: usize = 36;

/// A connection ARN carrying `region`, `account` and `id`, spelled the way
/// `AttachPoint$arn`'s pattern spells one:
/// `^arn:aws[a-z-]*:interconnect:[^:]+:[0-9]{12}:connection/(mcc|lmcc)-[a-z0-9]{8}$`
/// (`smithy_query(query="shape",shape="AttachPoint")`).
fn connection_arn(region: &str, account: &str, id: &str) -> String {
    format!("arn:aws:interconnect:{region}:{account}:connection/{id}")
}

/// An otherwise well-formed connection ARN of exactly `length` characters.
///
/// Every field but the Region is fixed, and the pattern lets the Region field be any run
/// of non-colon characters, so the length a row wants is reached by padding that field
/// alone.
fn arn_of_length(length: usize) -> String {
    let fixed = connection_arn("", ACCOUNT_ID, CONNECTION_ID).chars().count();
    connection_arn(
        &"r".repeat(length.saturating_sub(fixed)),
        ACCOUNT_ID,
        CONNECTION_ID,
    )
}

/// A hyphenated gateway id of `length` characters: the modelled spelling with its last
/// group shortened or lengthened, so only the LENGTH differs from a well-formed one.
fn gateway_of_length(length: usize) -> String {
    let head = "00000000-0000-4000-8000-";
    format!(
        "{head}{}",
        "0".repeat(length.saturating_sub(head.chars().count()))
    )
}

/// One row of the table below: what the reader was handed, and what the listing may
/// publish for it — `None` when it may publish no descriptor at all.
struct DescriptorRow {
    case: String,
    attach_point_type: &'static str,
    identifier: String,
    name: Option<&'static str>,
    published_name: Option<String>,
}

fn row(
    case: &str,
    attach_point_type: &'static str,
    identifier: &str,
    name: Option<&'static str>,
    published_name: Option<&str>,
) -> DescriptorRow {
    DescriptorRow {
        case: case.to_string(),
        attach_point_type,
        identifier: identifier.to_string(),
        name,
        published_name: published_name.map(str::to_string),
    }
}

/// RULE: a descriptor is published only for an identifier the `AttachPoint` member its
/// `type` names may CARRY — the two writers of a connection's attach point hold the value
/// they are given to that member's own modelled `@length`/`@pattern` first and refuse one
/// outside them as invalid input, so a resource whose identifier those constraints exclude
/// is no attach point the listing can offer — and its required `name`, "the descriptive
/// name of the identifier attach point", is never blank: a resource reporting no
/// descriptive name of its own is named by its own identifier.
///
/// Rows differ along what the rule generalises over: the FORM of the attach point (both
/// the types `AttachPointDescriptor$type` documents, and one it documents neither of), the
/// way an identifier leaves its member's constraints (its length at and one past each
/// published bound, its field structure, its alphabet, its case), and the descriptive name
/// the resource reported (absent, empty, whitespace only, one of its own).
#[test]
fn a_descriptor_is_published_only_for_what_a_writer_accepts_and_never_unnamed() {
    let well_formed_gateway = "00000000-0000-4000-8000-000000000000";
    // Mixed-case hex, which the member's pattern allows and no row of the suites beside
    // this one carries.
    let hex_gateway = "A1b2C3d4-E5f6-4a7B-8C9d-0e1F2a3B4c5D";
    let well_formed_arn = connection_arn("us-east-1", ACCOUNT_ID, CONNECTION_ID);

    let rows = vec![
        // The gateway form: what its name may be.
        row(
            "a ready gateway that reports a name of its own",
            ATTACH_POINT_TYPE,
            well_formed_gateway,
            Some("ic-named-gateway"),
            Some("ic-named-gateway"),
        ),
        row(
            "a ready gateway that reports no name at all",
            ATTACH_POINT_TYPE,
            well_formed_gateway,
            None,
            Some(well_formed_gateway),
        ),
        row(
            "a ready gateway that reports an empty name",
            ATTACH_POINT_TYPE,
            well_formed_gateway,
            Some(""),
            Some(well_formed_gateway),
        ),
        row(
            "a ready gateway whose name is nothing but whitespace",
            ATTACH_POINT_TYPE,
            hex_gateway,
            Some("  \t "),
            Some(hex_gateway),
        ),
        row(
            "a ready gateway whose name is padded",
            ATTACH_POINT_TYPE,
            hex_gateway,
            Some(" ic-padded-name "),
            Some(" ic-padded-name "),
        ),
        // The gateway form: what its identifier may be.
        row(
            "a gateway id that is not a UUID at all",
            ATTACH_POINT_TYPE,
            "abc",
            Some("ic-malformed"),
            None,
        ),
        row(
            "an empty gateway id",
            ATTACH_POINT_TYPE,
            "",
            Some("ic-malformed"),
            None,
        ),
        row(
            "a gateway id with a character outside the hex alphabet",
            ATTACH_POINT_TYPE,
            "0000000g-0000-4000-8000-000000000000",
            Some("ic-malformed"),
            None,
        ),
        row(
            "a gateway id of the modelled length with its hyphens in the wrong places",
            ATTACH_POINT_TYPE,
            "000000000-000-4000-8000-000000000000",
            Some("ic-malformed"),
            None,
        ),
        row(
            "a gateway id with its hyphens stripped",
            ATTACH_POINT_TYPE,
            &well_formed_gateway.replace('-', ""),
            Some("ic-malformed"),
            None,
        ),
        row(
            "a gateway id wrapped in braces",
            ATTACH_POINT_TYPE,
            &format!("{{{well_formed_gateway}}}"),
            Some("ic-malformed"),
            None,
        ),
        row(
            "a gateway id at the modelled length",
            ATTACH_POINT_TYPE,
            &gateway_of_length(GATEWAY_LENGTH),
            Some("ic-at-the-bound"),
            Some("ic-at-the-bound"),
        ),
        row(
            "a gateway id one character short of the modelled length",
            ATTACH_POINT_TYPE,
            &gateway_of_length(GATEWAY_LENGTH - 1),
            Some("ic-past-the-bound"),
            None,
        ),
        row(
            "a gateway id one character past the modelled length",
            ATTACH_POINT_TYPE,
            &gateway_of_length(GATEWAY_LENGTH + 1),
            Some("ic-past-the-bound"),
            None,
        ),
        // The ARN form: the same two guarantees on the member whose resource this
        // service owns itself.
        row(
            "a provisioned connection that describes itself",
            ATTACH_POINT_TYPE_ARN,
            &well_formed_arn,
            Some("an arn attach point"),
            Some("an arn attach point"),
        ),
        row(
            "a provisioned connection whose description is nothing but spaces",
            ATTACH_POINT_TYPE_ARN,
            &well_formed_arn,
            Some("   "),
            Some(&well_formed_arn),
        ),
        row(
            "an arn at the modelled length floor",
            ATTACH_POINT_TYPE_ARN,
            &arn_of_length(ARN_LENGTH.0),
            Some("at the floor"),
            Some("at the floor"),
        ),
        row(
            "an arn at the modelled length ceiling",
            ATTACH_POINT_TYPE_ARN,
            &arn_of_length(ARN_LENGTH.1),
            None,
            Some(&arn_of_length(ARN_LENGTH.1)),
        ),
        row(
            "an arn one character below the modelled length floor",
            ATTACH_POINT_TYPE_ARN,
            &arn_of_length(ARN_LENGTH.0 - 1),
            Some("below the floor"),
            None,
        ),
        row(
            "an arn one character past the modelled length ceiling",
            ATTACH_POINT_TYPE_ARN,
            &arn_of_length(ARN_LENGTH.1 + 1),
            Some("past the ceiling"),
            None,
        ),
        row(
            "an arn of another service's resource",
            ATTACH_POINT_TYPE_ARN,
            &well_formed_arn.replace("interconnect", "directconnect"),
            Some("another service"),
            None,
        ),
        row(
            "an arn whose account field is not twelve digits",
            ATTACH_POINT_TYPE_ARN,
            &connection_arn("us-east-1", "12345", CONNECTION_ID),
            Some("short account"),
            None,
        ),
        row(
            "an arn whose id prefix is neither the pattern allows",
            ATTACH_POINT_TYPE_ARN,
            &connection_arn("us-east-1", ACCOUNT_ID, "xcc-00000000"),
            Some("unknown prefix"),
            None,
        ),
        row(
            "an arn that is not an ARN at all",
            ATTACH_POINT_TYPE_ARN,
            "not-an-arn",
            Some("not an arn"),
            None,
        ),
        // A type neither documented form names: the union has no member to carry its
        // identifier, so there is no value a writer would accept and nothing to publish.
        row(
            "the prose spelling of the gateway type",
            "DirectConnect Gateway",
            well_formed_gateway,
            Some("ic-prose-type"),
            None,
        ),
        row("an empty type", "", well_formed_gateway, Some("ic-no-type"), None),
    ];

    for DescriptorRow {
        case,
        attach_point_type,
        identifier,
        name,
        published_name,
    } in &rows
    {
        let case = format!("{attach_point_type} / {case}");
        let minted = attach_point_descriptor(attach_point_type, identifier, *name);
        let Some(expected_name) = published_name else {
            assert!(
                minted.is_none(),
                "case {case:?}: expected no descriptor for an identifier the member cannot carry, got {minted:?}"
            );
            assert!(
                !is_attach_point_identifier_text(attach_point_type, identifier),
                "case {case:?}: expected {identifier:?} not to be a value the member may carry"
            );
            continue;
        };
        let descriptor = minted.unwrap_or_else(|| {
            panic!("case {case:?}: expected a descriptor for {identifier:?}, got none")
        });
        assert_eq!(
            descriptor.r#type, *attach_point_type,
            "case {case:?}: expected the type the descriptor was minted for, got {:?}",
            descriptor.r#type
        );
        assert_eq!(
            descriptor.identifier, *identifier,
            "case {case:?}: expected the identifier published verbatim, got {:?}",
            descriptor.identifier
        );
        assert_eq!(
            descriptor.name, *expected_name,
            "case {case:?}: expected the descriptive name, got {:?}",
            descriptor.name
        );
        assert!(
            !descriptor.name.trim().is_empty(),
            "case {case:?}: expected the required name never to be blank, got {:?}",
            descriptor.name
        );
        assert!(
            is_attach_point_identifier_text(attach_point_type, &descriptor.identifier),
            "case {case:?}: expected the published identifier to be one the member may carry, got {:?}",
            descriptor.identifier
        );
    }
}

/// RULE, over the wire: every descriptor `ListAttachPoints` publishes is one both writers
/// of a connection's attach point accept — its identifier is a value the member its `type`
/// names may carry, so it is never answered as a malformed request — and its `name`
/// describes it, whatever the resource behind it reported for itself.
#[tokio::test]
async fn every_descriptor_the_listing_publishes_is_one_a_create_accepts() {
    let emulator = Emulator::new();
    let gateway = emulator.attach_point().await;
    let catalog = emulator.environments().await;
    let environment = creatable_environments(&catalog)
        .first()
        .cloned()
        .expect("the seeded catalog offers an environment that carries connections");
    let environment_id = text(&environment, "environmentId");
    let bandwidths = available_bandwidths(&environment);

    // Rows differ in the `description` the connection behind an ARN carries, which is
    // what its descriptor is named by: one that describes it, one that is a single space
    // and one that is several — every character of them is one `ConnectionDescription`'s
    // `^[-a-zA-Z0-9_ ]+$` allows, and none of them describes the connection — and in the
    // bandwidth it was provisioned at.
    for (index, description) in ["an arn attach point", " ", "   "].iter().enumerate() {
        let bandwidth = &bandwidths[index % bandwidths.len()];
        let case = format!("{bandwidth} / description {description:?}");
        let created = emulator
            .create_connection(&environment_id, bandwidth, &gateway, description)
            .await;
        let provisioned = emulator
            .provisioned_connection(DEFAULT_SIGNING_REGION, &text(&created, "id"))
            .await;
        let arn = text(&provisioned, "arn");

        let listed = emulator.attach_points(&environment_id).await;
        let descriptor = listed
            .iter()
            .find(|descriptor| text(descriptor, "identifier") == arn)
            .cloned()
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected the provisioned connection to be offered as {arn:?}, got {listed:?}")
            });
        let published = text(&descriptor, "name");
        assert!(
            !published.trim().is_empty(),
            "case {case:?}: expected a descriptive name for the attach point, got {:?}",
            descriptor["name"]
        );
        let expected = if description.trim().is_empty() {
            arn.clone()
        } else {
            (*description).to_string()
        };
        assert_eq!(
            published, expected,
            "case {case:?}: expected the name a connection describing itself that way is offered under, got {published:?}"
        );
    }

    // Both forms are on the page now, and every descriptor of it is one a create accepts:
    // the identifier is a value the member its own `type` names may carry, so the writers
    // that read this very listing answer none of them as a malformed request.
    let listed = emulator.attach_points(&environment_id).await;
    assert!(
        !of_type(&listed, ATTACH_POINT_TYPE).is_empty()
            && of_type(&listed, ATTACH_POINT_TYPE_ARN).len() >= 3,
        "case \"the page\": expected both forms of attach point to be offered, got {listed:?}"
    );
    for descriptor in &listed {
        let identifier = text(descriptor, "identifier");
        let descriptor_type = text(descriptor, "type");
        let case = format!("{descriptor_type} / {identifier}");
        assert!(
            is_attach_point_identifier_text(&descriptor_type, &identifier),
            "case {case:?}: expected an identifier the member this type names may carry, got {descriptor:?}"
        );
        assert!(
            !text(descriptor, "name").trim().is_empty(),
            "case {case:?}: expected a descriptive name, got {:?}",
            descriptor["name"]
        );

        let attach_point = attach_point_of(descriptor);
        let mut request = Map::new();
        request.insert("environmentId".to_string(), json!(environment_id));
        request.insert("bandwidth".to_string(), json!(bandwidths[0]));
        request.insert("attachPoint".to_string(), attach_point);
        request.insert("description".to_string(), json!("offered back to a create"));
        if let Some(remote_account) = remote_account_for(&environment) {
            request.insert("remoteAccount".to_string(), remote_account);
        }
        let (status, body) = emulator
            .ic("CreateConnection", Value::Object(request))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the writers to accept what the listing offered, got {status} with {body:?}"
        );
    }
}
