// SPDX-License-Identifier: CC0-1.0

//! `ListNetworkConnectors` answers the account's CATALOG, so every connector the account
//! holds is a member of it.
//!
//! THE RULE: the listing reports one entry per network connector the account holds in the
//! Region the request names — a connector some earlier call created and no delete has
//! removed — and each entry carries that connector's own identity: the `Id` the service
//! assigned, the `Arn` whose resource segment names that same `Id`, its `Name`, its `Type`,
//! the `State` its record carries at the instant of the read and the `LastModified` instant
//! (`NetworkConnectorSummary`, `smithy_query(query="shape",shape="NetworkConnectorSummary")`).
//! The `State` filter selects among those entries and `MaxItems`/`Marker` page them, so an
//! answer carrying no entry for a connector the account holds is only ever possible when no
//! connector the account holds matches what the request asked for — an empty catalog means
//! the account has none.
//!
//! That last clause is what the rows below pin, because an empty 200 is indistinguishable
//! from "this account holds none": a client that enumerates before acting would conclude
//! nothing exists.
//!
//! The rows differ along what the rule generalises over: how the connector was created (how
//! many subnets and security groups its configuration names, which network protocol and
//! compute resource type, whether tags and a client token are present, and whether its
//! operator role is granted the interface actions inline or through an attached managed
//! policy), how many connectors the account holds, which state they are in, which `State`
//! the filter names, the page size and marker the walk uses, and the Region the request is
//! signed for.
//!
//! The first case drives the whole path the resource comes into being through: EC2 and IAM
//! are mounted beside this service on one engine ([`Wired`]), every subnet, group and role
//! it names exists only because EC2 or IAM answered for it, and the role's grant is
//! attached through IAM itself — so the catalog is read over a connector that was created
//! exactly as a client creates one.
//!
//! No case here is decided by how fast the host runs: a state a row states its rule over is
//! either the one the RECORD carries ([`recorded_state`]) or one looked for as a CONDITION
//! by the shared poll loop, never a span of the wall clock waited out between two calls.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_lambdacore_lambdacoreapiservice::state::service_state;
use smithy_server_runtime::MultiServiceRouter;

use crate::network_connector_lifecycle::{
    at, call_signed_for, create, delete, emulator, emulator_with_engine, expected_arn_in,
    forgotten, get, list, listed_names, minimal_create, poll_until, text, vpc_egress, Answer,
    PREFIX, REGION,
};
use crate::referenced_resources::{allowing, trust, Wired, ENI_ACTIONS, LAMBDA_PRINCIPAL};
use crate::timestamp_and_state_reason_wire::assert_iso8601;

/// The only value `NetworkConnectorType` declares, which is the type a
/// `VpcEgressConfiguration` selects ("`VPC_EGRESS` provides VPC egress connectivity",
/// `smithy_query(query="shape",shape="NetworkConnectorType")`).
const VPC_EGRESS: &str = "VPC_EGRESS";

/// Every value `NetworkConnectorState` declares
/// (`smithy_query(query="shape",shape="NetworkConnectorState")`) — what a `State` filter can
/// name, so the rows cover the states this emulator never puts a connector in as well as the
/// ones it does.
const EVERY_STATE: [&str; 6] = [
    "PENDING",
    "ACTIVE",
    "INACTIVE",
    "FAILED",
    "DELETING",
    "DELETE_FAILED",
];

/// The Regions the last case signs for: Regions of the one partition every emulated ARN
/// carries, spanning the Region-name shapes `NetworkConnectorArn`'s expression admits
/// (`smithy_query(query="shape",shape="NetworkConnectorArn")`).
const REGIONS: [&str; 4] = ["us-west-2", "eu-west-1", "ap-southeast-2", "us-east-1"];

/// How many pages a walk may fetch before the case gives up: a marker that never advances
/// would otherwise walk for ever, and no row here holds more connectors than this.
const PAGE_CEILING: usize = 64;

/// Assert `answer` is a served listing and answer it back.
fn served(case: &str, answer: Answer) -> Answer {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: ListNetworkConnectors must answer HTTP 200, got {} with {:?}",
        answer.status, answer.body
    );
    answer
}

/// Where in `answer`'s catalog the connector named `name` is reported.
///
/// Panics naming what the catalog DID report: a connector the account holds that the
/// listing has no entry for is exactly the defect these rows pin.
fn index_of(case: &str, answer: &Answer, name: &str) -> usize {
    let names = listed_names(answer);
    names
        .iter()
        .position(|listed| listed == name)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the catalog must report the connector {name:?} this account \
                 holds, got {names:?} in {:?}",
                answer.body
            )
        })
}

/// The member `member` of the catalog entry at `index`.
fn entry(answer: &Answer, index: usize, member: &str) -> Value {
    at(&answer.body, &format!("/NetworkConnectors/{index}/{member}"))
}

/// Assert the entry the catalog reports for `name` carries the connector's own identity:
/// the `Id` and `Arn` the create issued (the ARN's resource segment naming that Id), the
/// name it was created under, the type its configuration selects, `state`, and a
/// `LastModified` instant in the modelled wire form.
fn assert_identity(
    case: &str,
    listed: &Answer,
    region: &str,
    name: &str,
    id: &str,
    arn: &str,
    state: &str,
) {
    let index = index_of(case, listed, name);
    assert_eq!(
        entry(listed, index, "Id"),
        json!(id),
        "case {case:?}: the entry must carry the Id the create issued, got {:?}",
        entry(listed, index, "Id")
    );
    assert_eq!(
        entry(listed, index, "Arn"),
        json!(arn),
        "case {case:?}: the entry must carry the Arn the create issued, got {:?}",
        entry(listed, index, "Arn")
    );
    assert_eq!(
        arn,
        expected_arn_in(region, id),
        "case {case:?}: the connector's ARN names its own Id in the Region it was created \
         in, got {arn:?}"
    );
    assert_eq!(
        entry(listed, index, "Name"),
        json!(name),
        "case {case:?}: the entry must carry the name the connector was created under, got \
         {:?}",
        entry(listed, index, "Name")
    );
    assert_eq!(
        entry(listed, index, "Type"),
        json!(VPC_EGRESS),
        "case {case:?}: a VpcEgressConfiguration makes the connector type {VPC_EGRESS}, got \
         {:?}",
        entry(listed, index, "Type")
    );
    assert_eq!(
        entry(listed, index, "State"),
        json!(state),
        "case {case:?}: the entry must report the state the record carries, got {:?}",
        entry(listed, index, "State")
    );
    assert_iso8601(
        case,
        &listed.body,
        &format!("/NetworkConnectors/{index}/LastModified"),
    );
}

/// Walk the whole catalog at `max_items` per page, filtered by `state` when one is given,
/// and answer the names it reported in the order it reported them.
///
/// Asserts what the pagination contract says of each page: no page exceeds the requested
/// size, and a page announcing more results to come is a FULL page — `NextMarker` "is null
/// when there are no more results".
async fn walk(
    router: &MultiServiceRouter,
    case: &str,
    max_items: usize,
    state: Option<&str>,
) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut marker: Option<String> = None;
    for _ in 0..PAGE_CEILING {
        let mut query = format!("?MaxItems={max_items}");
        if let Some(state) = state {
            query.push_str(&format!("&State={state}"));
        }
        if let Some(marker) = &marker {
            query.push_str(&format!("&Marker={marker}"));
        }
        let page = served(case, list(router, &query).await);
        let names = listed_names(&page);
        assert!(
            names.len() <= max_items,
            "case {case:?}: a page may not exceed the MaxItems it was asked for, got {names:?}"
        );
        let next = page.body["NextMarker"].as_str().map(str::to_string);
        if next.is_some() {
            assert_eq!(
                names.len(),
                max_items,
                "case {case:?}: a page that announces more results to come is a full page, \
                 got {names:?}"
            );
        }
        seen.extend(names);
        match next {
            Some(next) => marker = Some(next),
            None => return seen,
        }
    }
    panic!("case {case:?}: the walk never reached a page without a NextMarker, saw {seen:?}");
}

/// `names`, sorted — the order the catalog reports a page in is one stable total order, so a
/// walk's result is compared against the whole held set in that order.
fn sorted(names: &[&str]) -> Vec<String> {
    let mut sorted: Vec<String> = names.iter().map(|name| (*name).to_string()).collect();
    sorted.sort();
    sorted
}

/// One row of the first case: a connector, the configuration it was created with and the
/// operator role that create named.
struct Held {
    case: &'static str,
    name: &'static str,
    request: Value,
    /// The `Id` the create issued, filled in once it answered.
    id: String,
    /// The `Arn` the create issued.
    arn: String,
}

/// RULE: a connector created through the whole path a client creates one through — its
/// subnets and security groups held by EC2, its operator role held by IAM and granted the
/// interface actions — is a member of the catalog, reported with its own identity; and a
/// connector whose deletion has completed is the only one that stops being one.
#[tokio::test]
async fn the_catalog_reports_every_connector_this_account_holds() {
    let wired = Wired::new();
    let subnets = wired.subnets().await;
    assert!(
        !subnets.is_empty(),
        "setup: EC2 must answer for at least one subnet, got {subnets:?}"
    );
    let groups = wired.security_groups().await;
    assert!(
        !groups.is_empty(),
        "setup: EC2 must answer for at least one security group, got {groups:?}"
    );
    let placements: Vec<&str> = subnets.iter().take(2).map(String::as_str).collect();

    // The grant forms: one role carrying the interface actions inline, one granted them
    // through a customer-managed policy IAM attached to it.
    let inline_role = wired.usable_role("catalog-inline-operator").await;
    let attached_role = wired
        .role("catalog-attached-operator", "/", &trust(LAMBDA_PRINCIPAL), None)
        .await;
    wired
        .attach_managed(
            "CatalogEniOperations",
            "catalog-attached-operator",
            allowing(&ENI_ACTIONS),
        )
        .await;

    // Nothing has been created yet, so the catalog is empty — the ONE thing an empty
    // catalog is allowed to mean.
    let before = served("an account holding no connector", list(&wired.router, "").await);
    assert_eq!(
        listed_names(&before),
        Vec::<String>::new(),
        "case {:?}: an empty catalog means the account holds none, got {:?}",
        "an account holding no connector",
        before.body
    );

    let mut rows = vec![
        Held {
            case: "one subnet, no security group, an inline grant",
            name: "catalog-minimal",
            request: json!({
                "Name": "catalog-minimal",
                "Configuration": vpc_egress(&placements[..1], &[], None, None),
                "OperatorRole": inline_role,
            }),
            id: String::new(),
            arn: String::new(),
        },
        Held {
            case: "every placement the account holds, IPv4, MicroVm, an attached grant",
            name: "catalog-many-placements",
            request: json!({
                "Name": "catalog-many-placements",
                "Configuration": vpc_egress(
                    &placements,
                    &[groups[0].as_str()],
                    Some("IPv4"),
                    Some("MicroVm"),
                ),
                "OperatorRole": attached_role,
            }),
            id: String::new(),
            arn: String::new(),
        },
        Held {
            case: "dual-stack for a web function, with tags and a client token",
            name: "catalog_tagged",
            request: json!({
                "Name": "catalog_tagged",
                "Configuration": vpc_egress(
                    &placements[..1],
                    &[groups[0].as_str()],
                    Some("DualStack"),
                    Some("WebFunction"),
                ),
                "OperatorRole": inline_role,
                "Tags": { "env": "test" },
                "ClientToken": "catalog-token-1",
            }),
            id: String::new(),
            arn: String::new(),
        },
    ];

    for row in &mut rows {
        let case = row.case;
        let created = create(&wired.router, row.request.clone()).await;
        assert_eq!(
            created.status, 202,
            "case {case:?}: creating {:?} must be accepted, got {} with {:?}",
            row.name, created.status, created.body
        );
        row.id = text(&created.body, "/Id");
        row.arn = text(&created.body, "/Arn");
        assert!(
            !row.id.is_empty() && !row.arn.is_empty(),
            "case {case:?}: the create must issue an Id and an Arn, got {:?}",
            created.body
        );
    }

    // Each connector is a member of the catalog, and the state each entry reports is the one
    // the clock owes it: the poll looks for that CONDITION, in the catalog itself.
    let router = &wired.router;
    for row in &rows {
        let case = row.case;
        let name = row.name;
        let listed = poll_until(
            &format!("the catalog reports {name:?} as ACTIVE"),
            move || list(router, ""),
            |answer| {
                answer.status == 200
                    && answer.body["NetworkConnectors"]
                        .as_array()
                        .is_some_and(|entries| {
                            entries.iter().any(|summary| {
                                summary["Name"] == json!(name) && summary["State"] == json!("ACTIVE")
                            })
                        })
            },
        )
        .await;
        assert_identity(case, &listed, REGION, name, &row.id, &row.arn, "ACTIVE");

        let index = index_of(case, &listed, name);
        assert_eq!(
            entry(&listed, index, "LatestVersion"),
            json!(1),
            "case {case:?}: the entry reports the connector's latest version, got {:?}",
            entry(&listed, index, "LatestVersion")
        );
        assert_eq!(
            entry(&listed, index, "LatestVersionArn"),
            json!(format!("{}:1", row.arn)),
            "case {case:?}: the entry's LatestVersionArn qualifies the connector's own ARN, \
             got {:?}",
            entry(&listed, index, "LatestVersionArn")
        );

        // The catalog entry and the connector's own read describe one record.
        let fetched = get(router, name).await;
        assert_eq!(
            fetched.status, 200,
            "case {case:?}: the connector must read back, got {} with {:?}",
            fetched.status, fetched.body
        );
        for member in ["Id", "Arn", "Name", "State"] {
            assert_eq!(
                entry(&listed, index, member),
                at(&fetched.body, &format!("/{member}")),
                "case {case:?}: the catalog entry's {member} must be the one \
                 GetNetworkConnector reports"
            );
        }
    }

    let everything: Vec<&str> = rows.iter().map(|row| row.name).collect();
    let listed = served("every connector the account holds", list(router, "").await);
    assert_eq!(
        listed_names(&listed),
        sorted(&everything),
        "case {:?}: the catalog reports every connector the account holds, got {:?}",
        "every connector the account holds",
        listed.body
    );

    // A connector stops being a member only once its deletion has completed; the others are
    // untouched by it, each still carrying its own identity.
    let removed = rows.remove(0);
    let accepted = delete(router, removed.name).await;
    assert_eq!(
        accepted.status, 202,
        "case {:?}: deleting {:?} must be accepted, got {} with {:?}",
        removed.case, removed.name, accepted.status, accepted.body
    );
    forgotten(router, removed.name).await;

    let remaining: Vec<&str> = rows.iter().map(|row| row.name).collect();
    let after = served("the catalog after one deletion completed", list(router, "").await);
    assert_eq!(
        listed_names(&after),
        sorted(&remaining),
        "case {:?}: a completed deletion removes exactly its own connector, got {:?}",
        "the catalog after one deletion completed",
        after.body
    );
    for row in &rows {
        assert_identity(
            row.case,
            &after,
            REGION,
            row.name,
            &row.id,
            &row.arn,
            "ACTIVE",
        );
    }
}

/// Record the connector `name` as being in `state`, with nothing the clock still owes it.
///
/// The filter rows are stated over the state the RECORD carries, and that state is a field
/// of the record: arranging it here is what lets one row name a `NetworkConnectorState` this
/// control plane's own lifecycle never passes through, and keeps every row decided by the
/// record rather than by how fast the host runs.
fn recorded_state(engine: &Arc<engine::InMemoryEngine>, name: &str, state: &str) {
    let store = service_state(&**engine).expect("the shared engine holds this service's store");
    let mut store = store.lock();
    let connector = store
        .connectors
        .get_mut(name)
        .unwrap_or_else(|| panic!("the service stored a connector named {name:?}"));
    connector.pending = None;
    connector.state = state.to_string();
}

/// RULE: `MaxItems`, `Marker` and the `State` filter select and PAGE the catalog, they never
/// drop a connector out of it — so a walk at any page size reports every connector whose
/// state the filter names, exactly once, and a filter no held connector matches is the only
/// way a page comes back empty.
///
/// Two halves: the state the connectors settle in on their own, found as a CONDITION, and
/// then one state per record, spanning every `NetworkConnectorState` the filter can name —
/// one no connector is in (the empty page), ones exactly one connector is in, and one two
/// are in (a filtered walk that itself has to page).
#[tokio::test]
async fn paging_and_the_state_filter_select_the_catalog_without_dropping_anything() {
    let names = ["echo", "alpha", "delta", "bravo", "charlie", "foxtrot"];

    let (router, engine) = emulator_with_engine();
    for name in names {
        let created = create(&router, minimal_create(name)).await;
        assert_eq!(
            created.status, 202,
            "setup: creating {name:?} must be accepted, got {} with {:?}",
            created.status, created.body
        );
    }

    // The state every one of them settles in, with no call of this case bringing the
    // transition forward: the poll looks for the CONDITION in the catalog itself.
    poll_until(
        "every connector in the catalog reports the state the clock owes it",
        || list(&router, ""),
        |answer| {
            answer.status == 200
                && answer.body["NetworkConnectors"]
                    .as_array()
                    .is_some_and(|entries| {
                        entries.len() == names.len()
                            && entries
                                .iter()
                                .all(|summary| summary["State"] == json!("ACTIVE"))
                    })
        },
    )
    .await;

    // Every page size from one item to more than the account holds, unfiltered and filtered
    // by the state they all settled in.
    for max_items in [1_usize, 2, 3, names.len(), names.len() + 5] {
        for filter in [None, Some("ACTIVE")] {
            let case = format!(
                "six settled connectors: MaxItems={max_items}, State={}",
                filter.unwrap_or("<unfiltered>")
            );
            assert_eq!(
                walk(&router, &case, max_items, filter).await,
                sorted(&names),
                "case {case:?}: the walk must report every connector the filter matches, \
                 exactly once, in one stable order"
            );
        }
    }

    // One state per record now, so the rows span the whole value set a `State` filter can
    // name: `DELETE_FAILED` is the one no connector is in, `ACTIVE` the one two are in.
    let arranged = [
        ("alpha", "PENDING"),
        ("bravo", "ACTIVE"),
        ("charlie", "ACTIVE"),
        ("delta", "INACTIVE"),
        ("echo", "FAILED"),
        ("foxtrot", "DELETING"),
    ];
    for (name, state) in arranged {
        recorded_state(&engine, name, state);
    }

    for wanted in EVERY_STATE {
        let expected: Vec<&str> = arranged
            .iter()
            .filter(|(_, state)| *state == wanted)
            .map(|(name, _)| *name)
            .collect();
        for max_items in [1_usize, 2, names.len()] {
            let case = format!(
                "the {} connector(s) recorded as {wanted}: MaxItems={max_items}",
                expected.len()
            );
            assert_eq!(
                walk(&router, &case, max_items, Some(wanted)).await,
                sorted(&expected),
                "case {case:?}: the State filter reports exactly the connectors whose record \
                 carries that state"
            );
        }
    }

    // And the unfiltered catalog is unchanged by having been filtered: every connector the
    // account holds, whatever state each is in.
    for max_items in [1_usize, names.len()] {
        let case = format!("six connectors in six states: MaxItems={max_items}");
        assert_eq!(
            walk(&router, &case, max_items, None).await,
            sorted(&names),
            "case {case:?}: the unfiltered catalog reports every connector the account holds"
        );
    }
}

/// RULE, the half a single-Region case cannot see: the catalog reports a connector in the
/// Region it was created in, with the ARN of that Region — the one the create issued — so the
/// same connector created in four Regions is reported with four different ARNs, each
/// differing only in that segment.
#[tokio::test]
async fn a_held_connector_is_reported_in_the_region_it_was_created_in() {
    const NAME: &str = "catalog-regional";

    let mut answered: Vec<String> = Vec::new();
    for region in REGIONS {
        // One emulator per row, so nothing is carried over from another Region's store.
        let router = emulator();
        let created =
            call_signed_for(&router, region, "POST", PREFIX, Some(minimal_create(NAME))).await;
        assert_eq!(
            created.status, 202,
            "case {region}: creating {NAME:?} must be accepted, got {} with {:?}",
            created.status, created.body
        );
        let id = text(&created.body, "/Id");
        let arn = text(&created.body, "/Arn");

        // The provisioning the create started is the clock's to settle; the poll looks for
        // the catalog of that Region reporting it, and never for a span.
        let listed = poll_until(
            &format!("the catalog of {region} reports {NAME:?} as ACTIVE"),
            || call_signed_for(&router, region, "GET", PREFIX, None),
            |answer| {
                answer.status == 200
                    && answer.body["NetworkConnectors"]
                        .as_array()
                        .is_some_and(|entries| {
                            entries
                                .iter()
                                .any(|summary| summary["State"] == json!("ACTIVE"))
                        })
            },
        )
        .await;

        assert_identity(region, &listed, region, NAME, &id, &arn, "ACTIVE");
        answered.push(arn);
    }

    let distinct = {
        let mut sorted = answered.clone();
        sorted.sort();
        sorted.dedup();
        sorted.len()
    };
    assert_eq!(
        distinct,
        REGIONS.len(),
        "case {:?}: each Region's catalog names its own ARN, got {answered:?}",
        "one connector created in every Region"
    );
}
