// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `DescribeVpnConcentrators`, driven over the wire the service actually
//! speaks: `ec2Query`, an `application/x-www-form-urlencoded` POST whose body carries
//! `Action=…`, answered with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rules under test:
//!
//! 1. A DESCRIBE REPORTS THE CONCENTRATORS THE ACCOUNT HOLDS, MEMBER FOR MEMBER AND IN ID
//!    ORDER: what `CreateVpnConcentrator` wrote is what the describe answers — the id, the
//!    transit gateway, the attachment the concentrator aggregates through, the type and the
//!    tags — including the `pending` -> `available` move the clock owes it, which a reader
//!    applies without anybody writing.
//! 2. `VpnConcentratorIds` NARROWS THE REPORT TO THE IDS IT NAMES, and an id this account was
//!    never issued is refused with HTTP 400 `InvalidVpnConcentratorId.NotFound` naming it,
//!    whatever form that value takes — while an id a create here WAS answered with, whose
//!    concentrator a delete has since taken away, is served and reports no concentrator.
//! 3. A FILTER SELECTS ON THE MEMBERS THE REPORT CARRIES: the hyphenated spelling of each
//!    member of the reported record and the `tag:<key>` / `tag-key` / `tag-value` family, with
//!    EC2's wildcards, values joined with OR and filters joined with AND; a name no member
//!    answers is refused rather than read as "no results".
//! 4. THE REPORT IS PAGED IN ID ORDER: `MaxResults` bounds the page, `NextToken` resumes
//!    exactly after it and is answered only while a further concentrator follows, a page size
//!    outside the published range is refused at the boundary, and a token this service did not
//!    issue is refused rather than read as a cursor.
//! 5. `DryRun` REPORTS THE DRY RUN AND DESCRIBES NOTHING.
//!
//! Each table row is a distinct input along what those rules generalise over: how many
//! concentrators the account holds, which of them a request names, how many tags they carry,
//! which member a filter selects on and how its value is written, the page size, and the form
//! an unresolvable id takes. The concentrators a filtering or paging row needs are seeded
//! through the store's own insert — the way the delete suite seeds one
//! ([`super::delete_vpn_concentrator`]) — so a table spanning hundreds of them costs no
//! creates; the ROUND TRIP of rule 1 goes through `CreateVpnConcentrator` itself.

use std::time::{Duration, Instant};

use ec2::ops::types::{Tag, VPN_CONCENTRATOR_TYPE_VALUES, VpnConcentrator};
use ec2::state::{
    ComAmazonawsEc2Amazonec2State as Ec2State, DESCRIBED_VPN_CONCENTRATOR_ID_NOT_FOUND,
    DRY_RUN_OPERATION, INVALID_PAGINATION_TOKEN, INVALID_PARAMETER_VALUE, TRANSITION_DELAY,
    VPN_STATE_AVAILABLE, VPN_STATE_PENDING,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, error_code, error_message, filters, indexed};
use super::wire::{Param, child, child_text, document, param, set_items};

/// The Region every call here is signed for. This store holds the account's concentrators
/// rather than a Region's, so the Region only selects the ec2Query envelope.
const REGION: &str = "us-east-1";

/// The form field a request names one `VpnConcentratorIds` entry under: the member's own
/// `xmlName` (`smithy_query(query="operation",operation="DescribeVpnConcentrators")` reports
/// `VpnConcentratorId` for the list's member), which is the key an AWS client flattens the
/// list into.
const IDS_PARAM: &str = "VpnConcentratorId";

/// The only `VpnConcentratorType` the model publishes
/// (`smithy_query(query="shape",shape="VpnConcentratorType")`, as the generated
/// [`VPN_CONCENTRATOR_TYPE_VALUES`] catalog spells it).
fn concentrator_type() -> &'static str {
    VPN_CONCENTRATOR_TYPE_VALUES[0]
}

/// How long a poll below looks for a clock-owed move before giving up: a generous multiple of
/// the service's own transition span, so what a row asserts is the state the service reached
/// and never how fast the host runs.
fn poll_deadline() -> Duration {
    TRANSITION_DELAY * 30
}

/// How long a poll waits before looking AGAIN. Inside the loop and far below any span under
/// test: what the loop waits for is the condition, so a turn of it only costs a look.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One `action` call carrying `params`, as its HTTP status and XML body.
async fn invoke(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One `DescribeVpnConcentrators` call carrying `params` exactly as written.
async fn describe(router: &MultiServiceRouter, params: &[Param]) -> (u16, String) {
    invoke(router, "DescribeVpnConcentrators", params).await
}

/// One `DescribeVpnConcentrators` requiring HTTP 200, and the body it answered.
async fn describe_ok(case: &str, router: &MultiServiceRouter, params: &[Param]) -> String {
    let (status, body) = describe(router, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeVpnConcentrators, got {status} with body \
         {body}"
    );
    body
}

/// The `VpnConcentratorId`s a report carries, in the order it reported them.
fn reported_ids(body: &str) -> Vec<String> {
    elements(body, "vpnConcentratorId")
}

/// The ids a describe carrying `params` reports, requiring success.
async fn described_ids(case: &str, router: &MultiServiceRouter, params: &[Param]) -> Vec<String> {
    reported_ids(&describe_ok(case, router, params).await)
}

/// One reported concentrator, member by member — the shape of `VpnConcentrator`
/// (`smithy_query(query="shape",shape="VpnConcentrator")`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reported {
    /// `VpnConcentrator$VpnConcentratorId`.
    vpn_concentrator_id: String,
    /// `VpnConcentrator$State`.
    state: Option<String>,
    /// `VpnConcentrator$TransitGatewayId`.
    transit_gateway_id: Option<String>,
    /// `VpnConcentrator$TransitGatewayAttachmentId`.
    transit_gateway_attachment_id: Option<String>,
    /// `VpnConcentrator$Type`.
    concentrator_type: Option<String>,
    /// `VpnConcentrator$Tags`, as `(key, value)` pairs in the order they were reported.
    tags: Vec<(String, String)>,
}

/// Every concentrator `body` reports: each element that has a `vpnConcentratorId` child.
fn reported(case: &str, body: &str) -> Vec<Reported> {
    let parsed = document(case, body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && child(*node, "vpnConcentratorId").is_some())
        .map(|node| Reported {
            vpn_concentrator_id: child_text(node, "vpnConcentratorId").unwrap_or_default(),
            state: child_text(node, "state"),
            transit_gateway_id: child_text(node, "transitGatewayId"),
            transit_gateway_attachment_id: child_text(node, "transitGatewayAttachmentId"),
            concentrator_type: child_text(node, "type"),
            tags: set_items(node, "tagSet")
                .into_iter()
                .map(|item| {
                    (
                        child_text(item, "key").unwrap_or_default(),
                        child_text(item, "value").unwrap_or_default(),
                    )
                })
                .collect(),
        })
        .collect()
}

/// One concentrator as a row seeds it: the members a stored concentrator carries.
fn concentrator(
    state: &str,
    transit_gateway_id: Option<&str>,
    attachment_id: Option<&str>,
    tags: &[(&str, &str)],
) -> VpnConcentrator {
    VpnConcentrator {
        state: Some(state.to_string()),
        transit_gateway_id: transit_gateway_id.map(str::to_string),
        transit_gateway_attachment_id: attachment_id.map(str::to_string),
        r#type: Some(concentrator_type().to_string()),
        tags: Some(
            tags.iter()
                .map(|(key, value)| Tag {
                    key: Some((*key).to_string()),
                    value: Some((*value).to_string()),
                })
                .collect(),
        ),
        ..Default::default()
    }
}

/// Seed one concentrator and answer the `VpnConcentratorId` the store minted for it.
fn seed(
    engine: &engine::InMemoryEngine,
    state: &str,
    transit_gateway_id: Option<&str>,
    attachment_id: Option<&str>,
    tags: &[(&str, &str)],
) -> String {
    engine
        .state::<Ec2State>()
        .lock()
        .insert_vpn_concentrator(concentrator(state, transit_gateway_id, attachment_id, tags))
        .expect("the store holds the seeded VPN concentrator")
}

/// The text of the first element named `name` anywhere in `body`, or a panic naming the case.
fn first_text(case: &str, body: &str, name: &str) -> String {
    element(body, name).unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {body}"))
}

// ---------------------------------------------------------------------------
// RULE 1: what a describe reports for a concentrator a create wrote
// ---------------------------------------------------------------------------

/// The rows of the round trip: how many tags the create carried, which is the only part of a
/// created concentrator the request decides the size of.
fn round_trip_tag_rows() -> Vec<(&'static str, Vec<(&'static str, &'static str)>)> {
    vec![
        ("a create carrying no tags", vec![]),
        ("a create carrying one tag", vec![("Name", "head-office")]),
        (
            "a create carrying several tags",
            vec![("Name", "branch"), ("team", "network"), ("cost-centre", "42")],
        ),
    ]
}

#[tokio::test]
async fn a_describe_reports_the_concentrator_a_create_wrote_member_for_member() {
    for (case, tags) in round_trip_tag_rows() {
        let (router, _engine) = super::ec2_query::emulator();

        let (status, body) = invoke(&router, "CreateTransitGateway", &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateTransitGateway, got {status} with body \
             {body}"
        );
        let transit_gateway_id = first_text(case, &body, "transitGatewayId");

        let mut params = vec![
            param("Type", concentrator_type()),
            param("TransitGatewayId", &transit_gateway_id),
        ];
        if !tags.is_empty() {
            params.push(param(
                "TagSpecification.1.ResourceType",
                ec2::state::RESOURCE_TYPE_VPN_CONCENTRATOR,
            ));
            for (index, (key, value)) in tags.iter().enumerate() {
                params.push(param(
                    &format!("TagSpecification.1.Tag.{}.Key", index + 1),
                    key,
                ));
                params.push(param(
                    &format!("TagSpecification.1.Tag.{}.Value", index + 1),
                    value,
                ));
            }
        }
        let (status, body) = invoke(&router, "CreateVpnConcentrator", &params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateVpnConcentrator, got {status} with body \
             {body}"
        );
        let created = reported(case, &body);
        assert_eq!(
            created.len(),
            1,
            "case {case:?}: a create reports the one concentrator it made, got {created:?}"
        );
        let created = created[0].clone();

        // The describe of that one id answers the record the create wrote: every member but
        // the state, which the clock is free to have moved on already.
        let body = describe_ok(
            case,
            &router,
            &indexed(IDS_PARAM, &[&created.vpn_concentrator_id]),
        )
        .await;
        let described = reported(case, &body);
        assert_eq!(
            described.len(),
            1,
            "case {case:?}: expected the one concentrator the create made, got {described:?}"
        );
        let described = described[0].clone();
        assert_eq!(
            Reported {
                state: None,
                ..described.clone()
            },
            Reported {
                state: None,
                ..created.clone()
            },
            "case {case:?}: expected the describe to report the created concentrator, got \
             {described:?} for {created:?} in {body}"
        );
        assert_eq!(
            described.tags,
            tags.iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect::<Vec<(String, String)>>(),
            "case {case:?}: expected the tags the create carried, got {described:?}"
        );
        let state = described.state.clone().unwrap_or_default();
        assert!(
            state == VPN_STATE_PENDING || state == VPN_STATE_AVAILABLE,
            "case {case:?}: a created concentrator is reported coming up or in service, got \
             {state:?} in {body}"
        );

        // The move the clock owes a `pending` concentrator is applied by this very read: it
        // falls due whether or not anybody calls, so the report reaches `available` without
        // anything being written.
        let deadline = Instant::now() + poll_deadline();
        loop {
            let body = describe_ok(case, &router, &[]).await;
            let described = reported(case, &body);
            assert_eq!(
                described.len(),
                1,
                "case {case:?}: an unfiltered describe reports every concentrator the account \
                 holds, got {described:?}"
            );
            let state = described[0].state.clone().unwrap_or_default();
            if state == VPN_STATE_AVAILABLE {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected {} to reach {VPN_STATE_AVAILABLE:?}, last saw {state:?}",
                created.vpn_concentrator_id
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

// ---------------------------------------------------------------------------
// RULE 2: which concentrators the id list selects, and which ids are refused
// ---------------------------------------------------------------------------

/// The concentrators the selection and filtering tables are written against: they differ in
/// the state they are in, the transit gateway and attachment they name, how many tags they
/// carry and which keys and values those tags are under — which is what a selector selects on.
fn seeded_set(engine: &engine::InMemoryEngine) -> Vec<String> {
    vec![
        seed(
            engine,
            VPN_STATE_AVAILABLE,
            Some("tgw-0123456789abcdef0"),
            Some("tgw-attach-0123456789abcdef0"),
            &[("Name", "head-office"), ("team", "network")],
        ),
        seed(
            engine,
            VPN_STATE_PENDING,
            Some("tgw-0123456789abcdef0"),
            Some("tgw-attach-00112233445566778"),
            &[("Name", "branch")],
        ),
        seed(
            engine,
            VPN_STATE_AVAILABLE,
            Some("tgw-00112233445566778"),
            Some("tgw-attach-0fedcba9876543210"),
            &[("team", "network")],
        ),
        seed(engine, VPN_STATE_AVAILABLE, None, None, &[]),
    ]
}

#[tokio::test]
async fn the_id_list_narrows_the_report_to_the_concentrators_it_names() {
    let (router, engine) = super::ec2_query::emulator();
    let held = seeded_set(&engine);

    // Rows: how many ids the request names, and in which order it names them — the report is
    // in id order whatever order the request asked in.
    let rows: Vec<(&str, Vec<usize>)> = vec![
        ("no id at all", vec![]),
        ("one id", vec![1]),
        ("two ids", vec![0, 2]),
        ("the same ids in reverse", vec![2, 0]),
        ("one id twice", vec![3, 3]),
        ("every id the account holds", vec![0, 1, 2, 3]),
    ];
    for (case, selection) in rows {
        let named: Vec<&str> = selection.iter().map(|at| held[*at].as_str()).collect();
        let actual = described_ids(case, &router, &indexed(IDS_PARAM, &named)).await;

        let mut expected: Vec<String> = if selection.is_empty() {
            held.clone()
        } else {
            selection.iter().map(|at| held[*at].clone()).collect()
        };
        expected.sort();
        expected.dedup();
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the concentrators {expected:?} in id order, got {actual:?}"
        );
    }
}

/// One row of the refusal table: the value `VpnConcentratorIds` carries, in every form a value
/// this account was never issued can take.
fn never_issued_ids() -> Vec<(&'static str, &'static str)> {
    vec![
        ("a long-form id nothing was issued", "vcn-0ffffffffffffffff"),
        ("a short-form id nothing was issued", "vcn-0abcd123"),
        ("the all-zero placeholder", "vcn-00000000000000000"),
        ("an id of another resource kind", "tgw-0123456789abcdef0"),
        ("a value that is no id at all", "not-a-concentrator"),
    ]
}

#[tokio::test]
async fn an_id_this_account_was_never_issued_is_refused_naming_it() {
    let (router, engine) = super::ec2_query::emulator();
    let held = seeded_set(&engine);

    // The table is run against TWO stores of released ids: one that has forgotten nothing
    // because no concentrator has been deleted, and one that remembers a deletion — the record
    // of what this account was issued must never widen what the operation serves, so a value no
    // create was answered with is refused the same way either side of a delete.
    for record in ["nothing released yet", "one concentrator released"] {
        if record == "one concentrator released" {
            let (status, body) = invoke(
                &router,
                "DeleteVpnConcentrator",
                &[param("VpnConcentratorId", held[2].as_str())],
            )
            .await;
            assert_eq!(
                status, 200,
                "expected HTTP 200 from DeleteVpnConcentrator, got {status} with body {body}"
            );
        }
        for (row, value) in never_issued_ids() {
            let case = format!("{row} ({record})");
            // Alone, and beside an id the account does hold: the unresolvable id is what the
            // request is refused for either way.
            for named in [vec![value], vec![held[0].as_str(), value]] {
                let (status, body) = describe(&router, &indexed(IDS_PARAM, &named)).await;
                assert_eq!(
                    status, 400,
                    "case {case:?} ({named:?}): expected HTTP 400, got {status} with body {body}"
                );
                let code = error_code(&body);
                assert_eq!(
                    code, DESCRIBED_VPN_CONCENTRATOR_ID_NOT_FOUND,
                    "case {case:?} ({named:?}): expected the code \
                     {DESCRIBED_VPN_CONCENTRATOR_ID_NOT_FOUND}, got {code} in {body}"
                );
                let expected = format!("The VPN concentrator '{value}' does not exist");
                let message = error_message(&body);
                assert_eq!(
                    message, expected,
                    "case {case:?} ({named:?}): expected the message {expected:?}, got \
                     {message:?}"
                );
            }
        }
    }

    // Nothing was read away by a refusal: every concentrator the account still holds is
    // reported.
    let actual = described_ids("after the refusals", &router, &[]).await;
    let expected: Vec<String> = held
        .iter()
        .filter(|id| *id != &held[2])
        .cloned()
        .collect();
    assert_eq!(
        actual, expected,
        "a refused describe must leave the account's concentrators alone, got {actual:?}"
    );
}

#[tokio::test]
async fn an_id_whose_concentrator_was_deleted_is_served_and_reports_nothing() {
    let (router, engine) = super::ec2_query::emulator();
    let held = seeded_set(&engine);

    // Rows: the concentrator each one deletes, so the served-but-empty answer is not a fact
    // of one position in the store.
    for at in [0usize, 3] {
        let deleted = held[at].clone();
        let (status, body) = invoke(
            &router,
            "DeleteVpnConcentrator",
            &[param("VpnConcentratorId", &deleted)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {deleted:?}: expected HTTP 200 from DeleteVpnConcentrator, got {status} with \
             body {body}"
        );

        // The id is still one this account was issued, so the describe is SERVED — and it
        // reports no concentrator for it, because the account holds none.
        let actual = described_ids("a deleted id", &router, &indexed(IDS_PARAM, &[&deleted])).await;
        assert!(
            actual.is_empty(),
            "case {deleted:?}: expected no concentrator reported for a deleted id, got {actual:?}"
        );

        // Beside an id that still names one, only the concentrator the account holds is
        // reported: a deleted id narrows rather than refusing the whole request.
        let still_held = held[1].as_str();
        let actual = described_ids(
            "a deleted id beside a held one",
            &router,
            &indexed(IDS_PARAM, &[&deleted, still_held]),
        )
        .await;
        assert_eq!(
            actual,
            vec![still_held.to_string()],
            "case {deleted:?}: expected only {still_held} reported, got {actual:?}"
        );
    }
}

#[tokio::test]
async fn an_id_the_record_of_released_ids_has_had_to_forget_is_served_too() {
    let (router, engine) = super::ec2_query::emulator();

    // The record of ids this account was issued and no longer holds is bounded, so a caller
    // that creates and deletes in a loop drives it past its ceiling: one more than the
    // ceiling, so exactly the oldest id has been forgotten. Eviction takes the lowest id
    // first and the mint counts up, so an id below the oldest one still remembered is served
    // — reporting no concentrator — rather than refused as a value no create ever answered.
    let mut released: Vec<String> = Vec::new();
    for _ in 0..=ec2::state::MAX_RELEASED_VPN_CONCENTRATOR_IDS {
        let id = seed(&engine, VPN_STATE_AVAILABLE, None, None, &[]);
        engine
            .state::<Ec2State>()
            .lock()
            .remove_vpn_concentrator(&id)
            .expect("the concentrator just seeded is the one removed");
        released.push(id);
    }
    released.sort();
    let forgotten = released[0].as_str();
    let remembered = released[1].as_str();

    for (case, id) in [
        ("the oldest released id, now forgotten", forgotten),
        ("a released id the record still holds", remembered),
    ] {
        let actual = described_ids(case, &router, &indexed(IDS_PARAM, &[id])).await;
        assert!(
            actual.is_empty(),
            "case {case:?}: expected {id} to be served with no concentrator, got {actual:?}"
        );
    }

    // A value outside the form this store issues a concentrator id in, and one ABOVE every
    // identifier it has issued, are still refused: forgetting the oldest identifiers does not
    // widen what the operation serves.
    for (case, value) in never_issued_ids() {
        let (status, body) = describe(&router, &indexed(IDS_PARAM, &[value])).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for {value} after eviction, got {status} with body \
             {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, DESCRIBED_VPN_CONCENTRATOR_ID_NOT_FOUND,
            "case {case:?}: expected the code {DESCRIBED_VPN_CONCENTRATOR_ID_NOT_FOUND} for \
             {value}, got {code} in {body}"
        );
    }
}

// ---------------------------------------------------------------------------
// RULE 3: the filters a describe serves
// ---------------------------------------------------------------------------
/// One row of the filter table: what makes it a different input, the `Filters` entries the
/// request carries (each a name and its values), and the seeded concentrators the report must
/// then hold, by their position in [`seeded_set`].
type FilterRow<'a> = (&'a str, Vec<(&'a str, Vec<&'a str>)>, Vec<usize>);

#[tokio::test]
async fn a_filter_selects_on_the_members_the_report_carries() {
    let (router, engine) = super::ec2_query::emulator();
    let held = seeded_set(&engine);

    // Rows: the member the filter selects on, how its name is spelled (hyphenated and the
    // camelCase spelling EC2 serves beside it), how many values it carries, whether a value
    // is written with EC2's wildcards, and how many filters are joined.
    let rows: Vec<FilterRow> = vec![
        (
            "the reported id",
            vec![("vpn-concentrator-id", vec![held[2].as_str()])],
            vec![2],
        ),
        (
            "the state, one value",
            vec![("state", vec![VPN_STATE_PENDING])],
            vec![1],
        ),
        (
            "the state, two values joined with OR",
            vec![("state", vec![VPN_STATE_PENDING, VPN_STATE_AVAILABLE])],
            vec![0, 1, 2, 3],
        ),
        (
            "the transit gateway",
            vec![("transit-gateway-id", vec!["tgw-0123456789abcdef0"])],
            vec![0, 1],
        ),
        (
            "the transit gateway, camelCase",
            vec![("transitGatewayId", vec!["tgw-0123456789abcdef0"])],
            vec![0, 1],
        ),
        (
            "the attachment it aggregates through",
            vec![(
                "transit-gateway-attachment-id",
                vec!["tgw-attach-0fedcba9876543210"],
            )],
            vec![2],
        ),
        (
            "the type, which every concentrator shares",
            vec![("type", vec![concentrator_type()])],
            vec![0, 1, 2, 3],
        ),
        (
            "a type no concentrator carries",
            vec![("type", vec!["ipsec.2"])],
            vec![],
        ),
        (
            "a wildcard over the transit gateway",
            vec![("transit-gateway-id", vec!["tgw-0*"])],
            vec![0, 1, 2],
        ),
        (
            "a wildcard that holds of one gateway only",
            vec![("transit-gateway-id", vec!["tgw-01*"])],
            vec![0, 1],
        ),
        (
            "a single-character wildcard over the state",
            vec![("state", vec!["pendin?"])],
            vec![1],
        ),
        (
            "one tag key's value",
            vec![("tag:Name", vec!["branch"])],
            vec![1],
        ),
        (
            "a wildcard over one tag key's value",
            vec![("tag:Name", vec!["*office"])],
            vec![0],
        ),
        (
            "the keys a concentrator carries",
            vec![("tag-key", vec!["team"])],
            vec![0, 2],
        ),
        (
            "the values a concentrator carries, whatever key",
            vec![("tag-value", vec!["network"])],
            vec![0, 2],
        ),
        (
            "two filters joined with AND",
            vec![
                ("state", vec![VPN_STATE_AVAILABLE]),
                ("tag-key", vec!["team"]),
            ],
            vec![0, 2],
        ),
        (
            "two filters nothing satisfies both of",
            vec![
                ("state", vec![VPN_STATE_PENDING]),
                ("tag-key", vec!["team"]),
            ],
            vec![],
        ),
        (
            "a filter carrying no value at all",
            vec![("state", Vec::new())],
            vec![],
        ),
    ];
    for (case, entries, selection) in rows {
        let entries: Vec<(&str, &[&str])> = entries
            .iter()
            .map(|(name, values)| (*name, values.as_slice()))
            .collect();
        let actual = described_ids(case, &router, &filters(&entries)).await;
        let expected: Vec<String> = selection.iter().map(|at| held[*at].clone()).collect();
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the concentrators {expected:?}, got {actual:?}"
        );
    }
}

#[tokio::test]
async fn a_filter_name_no_reported_member_answers_is_refused() {
    let (router, engine) = super::ec2_query::emulator();
    let _held = seeded_set(&engine);

    // Rows: a name no member of the reported record answers, a tag prefix with no key, the
    // empty name, and the mis-capitalised spellings of names the operation does serve —
    // "filter names are case-sensitive" (`Filter$Name`).
    let rows = [
        "vpc-id",
        "owner-id",
        "tag:",
        "",
        "State",
        "Transit-Gateway-Id",
        "vpnconcentratorid",
    ];
    for name in rows {
        let (status, body) = describe(&router, &filters(&[(name, &["anything"])])).await;
        assert_eq!(
            status, 400,
            "case {name:?}: expected HTTP 400 for a filter nothing answers, got {status} with \
             body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, INVALID_PARAMETER_VALUE,
            "case {name:?}: expected the code {INVALID_PARAMETER_VALUE}, got {code} in {body}"
        );
        let expected = format!("The filter '{name}' is invalid");
        let message = error_message(&body);
        assert_eq!(
            message, expected,
            "case {name:?}: expected the message {expected:?}, got {message:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// RULE 4: how the report pages
// ---------------------------------------------------------------------------

/// The smallest page `GVCDMaxResults` publishes (`range 200..1000`), which is the page size
/// the paging table walks with.
const MIN_PAGE_SIZE: usize = 200;

/// The largest page `GVCDMaxResults` publishes (`range 200..1000`).
const MAX_PAGE_SIZE: usize = 1000;

/// Seed `count` concentrators and answer their ids in the order the store holds them (id
/// order), which is the order the report pages over.
fn seed_many(engine: &engine::InMemoryEngine, count: usize) -> Vec<String> {
    let mut ids: Vec<String> = (0..count)
        .map(|at| {
            seed(
                engine,
                VPN_STATE_AVAILABLE,
                Some("tgw-0123456789abcdef0"),
                Some("tgw-attach-0123456789abcdef0"),
                &[("Name", if at.is_multiple_of(2) { "even" } else { "odd" })],
            )
        })
        .collect();
    ids.sort();
    ids
}

#[tokio::test]
async fn the_report_pages_in_id_order_and_carries_a_token_only_while_more_follow() {
    let (router, engine) = super::ec2_query::emulator();
    // One concentrator more than the smallest page the model publishes, so the walk takes two
    // pages and the second is short.
    let held = seed_many(&engine, MIN_PAGE_SIZE + 1);

    let case = "a page size at the published minimum";
    let body = describe_ok(
        case,
        &router,
        &[param("MaxResults", &MIN_PAGE_SIZE.to_string())],
    )
    .await;
    let first = reported_ids(&body);
    assert_eq!(
        first,
        held[..MIN_PAGE_SIZE],
        "case {case:?}: expected the first {MIN_PAGE_SIZE} concentrators in id order, got \
         {first:?}"
    );
    let token = element(&body, "nextToken")
        .unwrap_or_else(|| panic!("case {case:?}: a page another concentrator follows carries a \
                                  token, got {body}"));

    let case = "the page the token names";
    let body = describe_ok(
        case,
        &router,
        &[
            param("MaxResults", &MIN_PAGE_SIZE.to_string()),
            param("NextToken", &token),
        ],
    )
    .await;
    let second = reported_ids(&body);
    assert_eq!(
        second,
        held[MIN_PAGE_SIZE..],
        "case {case:?}: expected the concentrators after the first page, got {second:?}"
    );
    assert_eq!(
        element(&body, "nextToken"),
        None,
        "case {case:?}: the last page of a walk carries no token, got {body}"
    );

    // The walk reported every concentrator exactly once, which is what the cursor being a
    // position in the id order buys.
    let mut walked = first;
    walked.extend(second);
    assert_eq!(
        walked, held,
        "a walk reports every concentrator once, in id order, got {walked:?}"
    );

    // A page wide enough for the whole set is one page and no token, whether the request names
    // the largest page the model publishes or no page size at all.
    for case in ["the published maximum", "no page size at all"] {
        let params = if case == "the published maximum" {
            vec![param("MaxResults", &MAX_PAGE_SIZE.to_string())]
        } else {
            Vec::new()
        };
        let body = describe_ok(case, &router, &params).await;
        let actual = reported_ids(&body);
        assert_eq!(
            actual, held,
            "case {case:?}: expected every concentrator in one page, got {} of them",
            actual.len()
        );
        assert_eq!(
            element(&body, "nextToken"),
            None,
            "case {case:?}: a page nothing follows carries no token, got {body}"
        );
    }
}

#[tokio::test]
async fn a_page_size_outside_the_published_range_is_refused_at_its_bounds() {
    let (router, engine) = super::ec2_query::emulator();
    let _held = seeded_set(&engine);

    // The published bounds (`GVCDMaxResults`, `range 200..1000`) and one past each.
    let rows = [
        (MIN_PAGE_SIZE - 1, 400),
        (MIN_PAGE_SIZE, 200),
        (MAX_PAGE_SIZE, 200),
        (MAX_PAGE_SIZE + 1, 400),
    ];
    for (max_results, expected_status) in rows {
        let (status, body) = describe(&router, &[param("MaxResults", &max_results.to_string())])
            .await;
        assert_eq!(
            status, expected_status,
            "case MaxResults={max_results}: expected HTTP {expected_status}, got {status} with \
             body {body}"
        );
    }
}

#[tokio::test]
async fn a_next_token_this_service_did_not_issue_is_refused() {
    let (router, engine) = super::ec2_query::emulator();
    let held = seeded_set(&engine);

    // Rows: free text, punctuation, a hex string this service never minted, the bare
    // concentrator id a caller might guess the token is, and that id hex-encoded (the shape a
    // token takes, without the marker and checksum a minted one carries).
    let rows = [
        "not-a-token".to_string(),
        "###".to_string(),
        "6161".to_string(),
        held[0].clone(),
        ::hex::encode(&held[0]),
    ];
    for token in rows {
        let (status, body) = describe(&router, &[param("NextToken", &token)]).await;
        assert_eq!(
            status, 400,
            "case {token:?}: expected HTTP 400, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, INVALID_PAGINATION_TOKEN,
            "case {token:?}: expected the code {INVALID_PAGINATION_TOKEN}, got {code} in {body}"
        );
    }
}

// ---------------------------------------------------------------------------
// RULE 5: what a dry run answers
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_dry_run_reports_the_dry_run_and_describes_nothing() {
    let (router, engine) = super::ec2_query::emulator();
    let held = seeded_set(&engine);

    // Rows: a dry run on its own, one that also names ids, and one that also carries a filter
    // — the flag asks about permission, so it is answered whatever else the request selects.
    let rows: Vec<(&str, Vec<Param>)> = vec![
        ("a dry run on its own", Vec::new()),
        (
            "a dry run naming ids",
            indexed(IDS_PARAM, &[held[0].as_str()]),
        ),
        (
            "a dry run carrying a filter",
            filters(&[("state", &[VPN_STATE_AVAILABLE])]),
        ),
    ];
    for (case, extra) in rows {
        let mut params = vec![param("DryRun", "true")];
        params.extend(extra);
        let (status, body) = describe(&router, &params).await;
        assert_eq!(
            status, 412,
            "case {case:?}: expected HTTP 412, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, DRY_RUN_OPERATION,
            "case {case:?}: expected the code {DRY_RUN_OPERATION}, got {code} in {body}"
        );
        assert!(
            reported_ids(&body).is_empty(),
            "case {case:?}: a dry run reports no concentrator, got {body}"
        );
    }

    // `DryRun=false` is not a dry run: the same request is served.
    let actual = described_ids("DryRun=false", &router, &[param("DryRun", "false")]).await;
    assert_eq!(
        actual, held,
        "expected DryRun=false to describe the account's concentrators, got {actual:?}"
    );
}
