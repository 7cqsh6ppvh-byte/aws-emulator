// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `ModifyVpcPeeringConnectionOptions`, and for the sentence every
//! refusal of the peering lifecycle's state machine carries — driven over the wire the service
//! actually speaks: `ec2Query`, an `application/x-www-form-urlencoded` POST whose body carries
//! `Action=<Operation>`, answered with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rules under test:
//!
//! * A MODIFY SETS THE OPTIONS OF THE SIDE OR SIDES IT NAMES AND NOTHING ELSE: "Modifies the
//!   VPC peering connection options on one side of a VPC peering connection"
//!   (`ModifyVpcPeeringConnectionOptions`). Inside a named side, an option the request names
//!   takes the value it names and one it does not name keeps the value it had; a side the
//!   request carries no options for is neither changed nor answered. The rows differ in which
//!   side is named, which members of the option set
//!   (`smithy_query(query="shape",shape="PeeringConnectionOptionsRequest")`) the request
//!   carries, how many of them and what each is set to.
//! * WHAT IT ANSWERED IS WHAT THE CONNECTION IS THEN DESCRIBED WITH:
//!   `DescribeVpcPeeringConnections` reports the same options under that side's
//!   `PeeringOptions` (`VpcPeeringConnectionVpcInfo$PeeringOptions`), the other side's left as
//!   they stand.
//! * WHOSE SIDE IT IS: "For peered VPCs in different Amazon Web Services accounts, each Amazon
//!   Web Services account owner must initiate a separate request to modify the peering
//!   connection options", and "For inter-region peering connections, you must use the Region
//!   for the requester VPC to modify the requester VPC peering options and the Region for the
//!   accepter VPC to modify the accepter VPC peering options" — a side another account owns,
//!   and one in another Region than the call was made in, are refused and nothing is written.
//! * An id that is no peering connection id is refused `.Malformed`, and a well-formed id this
//!   account holds no connection for `.NotFound` with the sentence this operation words that
//!   refusal in; a dry run is refused and writes nothing.
//! * EVERY REFUSAL OF THE LIFECYCLE'S STATE MACHINE NAMES THE MOVE IT ATTEMPTED: an
//!   acceptance, a rejection and a deletion of a connection whose state does not admit it are
//!   refused `InvalidStateTransition` with the state the connection IS in and the state that
//!   call moves a connection into. Every state of the modelled
//!   `VpcPeeringConnectionStateReasonCode` catalog is a row.

use ec2::ops::types::{
    VPC_PEERING_CONNECTION_STATE_REASON_CODE_VALUES, VpcPeeringConnectionStateReason,
};
use ec2::state::{
    ComAmazonawsEc2Amazonec2State as Ec2State, DRY_RUN_OPERATION, INVALID_STATE_TRANSITION,
    INVALID_VPC_PEERING_CONNECTION_ID_MALFORMED, INVALID_VPC_PEERING_CONNECTION_ID_NOT_FOUND,
    VPC_PEERING_CONNECTION_STATE_ACTIVE, VPC_PEERING_CONNECTION_STATE_DELETING,
    VPC_PEERING_CONNECTION_STATE_PROVISIONING, VPC_PEERING_CONNECTION_STATE_REJECTED,
    vpc_peering_connection_awaits_acceptance, vpc_peering_connection_holds_its_pair,
    vpc_peering_connection_is_deletable,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, error_code, error_message, indexed};
use super::wire::{child, child_text, document};

/// The Region every call here is signed for unless the case says otherwise: the requester VPC
/// is in the Region the request was made in, so this is the Region both sides of a connection
/// created here are in.
const REGION: &str = "us-east-1";

/// A Region of the same partition that is NOT [`REGION`], for the accepter side of an
/// inter-Region connection (`CreateVpcPeeringConnectionRequest$PeerRegion`).
const OTHER_REGION: &str = "us-west-2";

/// An account that is not the one this emulator serves, for a cross-account accepter — twelve
/// digits, as an account id is.
const OTHER_ACCOUNT: &str = "210987654321";

/// A well-formed VPC id of [`OTHER_ACCOUNT`], which this store therefore holds no VPC for.
const OTHER_ACCOUNT_VPC_ID: &str = "vpc-0a1b2c3d4e5f60718";

/// EC2's error code for a request the caller has no standing to make, which is what a side of
/// a peering connection this caller does not own is refused with — the code the rest of this
/// family's standing refusals carry (`AcceptVpcPeeringConnection`'s suite asserts the same
/// one).
const OPERATION_NOT_PERMITTED: &str = "OperationNotPermitted";

/// The members of the per-side option set, as `PeeringConnectionOptionsRequest` declares them
/// (`smithy_query(query="shape",shape="PeeringConnectionOptionsRequest")`): the DNS option and
/// the two deprecated ClassicLink ones. A request may carry any subset of them.
const DNS_OPTION: &str = "AllowDnsResolutionFromRemoteVpc";

/// See [`DNS_OPTION`].
const EGRESS_FROM_CLASSIC_LINK_OPTION: &str = "AllowEgressFromLocalClassicLinkToRemoteVpc";

/// See [`DNS_OPTION`].
const EGRESS_TO_CLASSIC_LINK_OPTION: &str = "AllowEgressFromLocalVpcToRemoteClassicLink";

/// One form field.
fn param(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// One VPC created over the wire, by id.
async fn create_vpc(router: &MultiServiceRouter, cidr_block: &str) -> String {
    let params = [param("CidrBlock", cidr_block)];
    let (status, body) = call(router, REGION, "CreateVpc", &params).await;
    assert_eq!(
        status, 200,
        "CreateVpc {cidr_block}: expected HTTP 200, got {status} with body {body}"
    );
    super::wire::member(&format!("CreateVpc {cidr_block}"), &body, "vpcId")
}

/// The options of one side, as a response wrote them: each member of the set is `None` when the
/// response carried no element for it, so "reported false" is never read as "not reported".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Options {
    dns: Option<bool>,
    egress_from_classic_link: Option<bool>,
    egress_to_classic_link: Option<bool>,
}

impl Options {
    /// The options every side of a connection nothing has modified carries: each option is one
    /// a side ENABLES, and nothing has enabled any of them.
    fn off() -> Self {
        Self {
            dns: Some(false),
            egress_from_classic_link: Some(false),
            egress_to_classic_link: Some(false),
        }
    }

    /// These options with the DNS one turned on.
    fn with_dns() -> Self {
        Self {
            dns: Some(true),
            ..Self::off()
        }
    }
}

/// The options written inside `node` — the `<requesterPeeringConnectionOptions>` of a modify's
/// answer, or the `<peeringOptions>` of a side a describe reported.
fn options_of(node: roxmltree::Node<'_, '_>) -> Options {
    let flag = |name: &str| -> Option<bool> {
        child_text(node, name).map(|written| written == "true")
    };
    Options {
        dns: flag("allowDnsResolutionFromRemoteVpc"),
        egress_from_classic_link: flag("allowEgressFromLocalClassicLinkToRemoteVpc"),
        egress_to_classic_link: flag("allowEgressFromLocalVpcToRemoteClassicLink"),
    }
}

/// The options a modify ANSWERED for the side its element `name` carries — `None` when the
/// answer carries no element for that side at all, which is the answer for a side the request
/// said nothing about.
fn answered(case: &str, body: &str, name: &str) -> Option<Options> {
    let parsed = document(case, body);
    child(parsed.root_element(), name).map(options_of)
}

/// The options `DescribeVpcPeeringConnections` reports for the side `name` of the connection
/// `id` names.
async fn described_options(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
    name: &str,
) -> Option<Options> {
    let params = indexed("VpcPeeringConnectionId", &[id]);
    let (status, body) = call(router, REGION, "DescribeVpcPeeringConnections", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from the describe, got {status} with body {body}"
    );
    let parsed = document(case, &body);
    let connection = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "vpcPeeringConnectionId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no peering connection in {body}"));
    child(connection, name)
        .and_then(|side| child(side, "peeringOptions"))
        .map(options_of)
}

/// The status `DescribeVpcPeeringConnections` reports for the connection `id` names.
async fn described_status(router: &MultiServiceRouter, case: &str, id: &str) -> String {
    let params = indexed("VpcPeeringConnectionId", &[id]);
    let (status, body) = call(router, REGION, "DescribeVpcPeeringConnections", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from the describe, got {status} with body {body}"
    );
    let parsed = document(case, &body);
    let connection = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "vpcPeeringConnectionId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no peering connection in {body}"));
    child(connection, "status")
        .and_then(|status| child_text(status, "code"))
        .unwrap_or_default()
}

/// One peering connection of this account, created over the wire and accepted, as its id — the
/// starting point of the rows below, and the state a client enabling cross-VPC DNS resolution
/// is in when it calls.
///
/// The acceptance is served on a request still on its way in, and the accepted connection is
/// then owed the state in which it carries traffic: that move is due at its instant whether or
/// not anybody calls, so this waits for the CONDITION through the suite tree's shared
/// poll-until helper ([`super::rbin_retention_rules::poll_until`]) rather than for a span —
/// nothing here depends on how fast the host runs.
async fn active_connection(
    router: &MultiServiceRouter,
    case: &str,
    requester_cidr: &str,
    accepter_cidr: &str,
) -> String {
    let accepter_vpc_id = create_vpc(router, accepter_cidr).await;
    let accepter = [param("PeerVpcId", &accepter_vpc_id)];
    let id = requested_connection(router, case, requester_cidr, &accepter).await;
    let params = [param("VpcPeeringConnectionId", &id)];
    let (status, body) = call(router, REGION, "AcceptVpcPeeringConnection", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from the acceptance, got {status} with body {body}"
    );
    super::rbin_retention_rules::poll_until(
        case,
        "the accepted connection to carry traffic",
        || async {
            described_status(router, case, &id).await == VPC_PEERING_CONNECTION_STATE_ACTIVE
        },
    )
    .await;
    id
}

/// One peering connection requested FROM a VPC of this account with `requester_cidr` as its
/// range, as its id — `accepter` being the fields that name the other side, which is a VPC of
/// this account, one of another account or one in another Region.
async fn requested_connection(
    router: &MultiServiceRouter,
    case: &str,
    requester_cidr: &str,
    accepter: &[(String, String)],
) -> String {
    let requester_vpc_id = create_vpc(router, requester_cidr).await;
    let mut params = vec![param("VpcId", &requester_vpc_id)];
    params.extend_from_slice(accepter);
    let (status, body) = call(router, REGION, "CreateVpcPeeringConnection", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from the create, got {status} with body {body}"
    );
    let parsed = document(case, &body);
    let connection = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "vpcPeeringConnectionId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no peering connection in {body}"));
    child_text(connection, "vpcPeeringConnectionId").unwrap_or_default()
}

/// The form fields that ask a modify for `options` on the side `side` names.
fn option_params(side: &str, options: &[(&str, bool)]) -> Vec<(String, String)> {
    options
        .iter()
        .map(|(member, value)| {
            param(
                &format!("{side}PeeringConnectionOptions.{member}"),
                if *value { "true" } else { "false" },
            )
        })
        .collect()
}

/// One `ModifyVpcPeeringConnectionOptions` call signed for `region`.
async fn modify_in(
    router: &MultiServiceRouter,
    region: &str,
    id: &str,
    params: &[(String, String)],
) -> (u16, String) {
    let mut fields = vec![param("VpcPeeringConnectionId", id)];
    fields.extend_from_slice(params);
    call(
        router,
        region,
        "ModifyVpcPeeringConnectionOptions",
        &fields,
    )
    .await
}

/// One `ModifyVpcPeeringConnectionOptions` call signed for [`REGION`].
async fn modify(
    router: &MultiServiceRouter,
    id: &str,
    params: &[(String, String)],
) -> (u16, String) {
    modify_in(router, REGION, id, params).await
}

/// Write `code` onto the stored connection `id`, leaving the clock owing it nothing: the way
/// this suite reaches a state of the modelled catalog no operation of this crate mints yet, so
/// the refusal's sentence is asserted over the WHOLE catalog.
fn seed_status(engine: &std::sync::Arc<engine::InMemoryEngine>, id: &str, code: &str) {
    let store = engine.state::<Ec2State>();
    let mut guard = store.lock();
    let record = guard
        .vpc_peering_connections
        .get_mut(id)
        .expect("the connection under test is stored");
    record.view.status = Some(VpcPeeringConnectionStateReason {
        code: Some(code.to_string()),
        message: None,
    });
    record.pending = None;
}

// ---------------------------------------------------------------------------
// The modify sets the options of the side or sides it names
// ---------------------------------------------------------------------------

/// One row of the option table: which side the request carries options for, which members it
/// names, and what each side's options come to.
struct ModifyCase {
    case: &'static str,
    /// The options the request carries for the requester side, or `None` for a request that
    /// carries none at all for it.
    requester: Option<&'static [(&'static str, bool)]>,
    /// The same for the accepter side.
    accepter: Option<&'static [(&'static str, bool)]>,
    /// What the requester side's options are after the call.
    expected_requester: Options,
    /// What the accepter side's options are after the call.
    expected_accepter: Options,
}

/// RULE: a modify sets the options of the side or sides the request carries options FOR — the
/// members it names to the values it names, the members it does not name left where they
/// stand — answers exactly those sides, and the connection is described with what it answered.
#[tokio::test]
async fn a_modify_sets_the_options_of_the_sides_the_request_names() {
    let rows: &[ModifyCase] = &[
        ModifyCase {
            case: "the DNS option on the requester side",
            requester: Some(&[(DNS_OPTION, true)]),
            accepter: None,
            expected_requester: Options::with_dns(),
            expected_accepter: Options::off(),
        },
        ModifyCase {
            case: "the DNS option on the accepter side",
            requester: None,
            accepter: Some(&[(DNS_OPTION, true)]),
            expected_requester: Options::off(),
            expected_accepter: Options::with_dns(),
        },
        ModifyCase {
            case: "the DNS option on both sides at once",
            requester: Some(&[(DNS_OPTION, true)]),
            accepter: Some(&[(DNS_OPTION, true)]),
            expected_requester: Options::with_dns(),
            expected_accepter: Options::with_dns(),
        },
        ModifyCase {
            case: "another member of the option set",
            requester: Some(&[(EGRESS_TO_CLASSIC_LINK_OPTION, true)]),
            accepter: None,
            expected_requester: Options {
                egress_to_classic_link: Some(true),
                ..Options::off()
            },
            expected_accepter: Options::off(),
        },
        ModifyCase {
            case: "every member of the option set on one side",
            requester: Some(&[
                (DNS_OPTION, true),
                (EGRESS_FROM_CLASSIC_LINK_OPTION, true),
                (EGRESS_TO_CLASSIC_LINK_OPTION, true),
            ]),
            accepter: None,
            expected_requester: Options {
                dns: Some(true),
                egress_from_classic_link: Some(true),
                egress_to_classic_link: Some(true),
            },
            expected_accepter: Options::off(),
        },
        ModifyCase {
            case: "two members of one side, one of them asked to be off",
            requester: Some(&[(DNS_OPTION, true), (EGRESS_FROM_CLASSIC_LINK_OPTION, false)]),
            accepter: None,
            expected_requester: Options::with_dns(),
            expected_accepter: Options::off(),
        },
        ModifyCase {
            case: "the DNS option asked to be off, which it already is",
            requester: Some(&[(DNS_OPTION, false)]),
            accepter: None,
            expected_requester: Options::off(),
            expected_accepter: Options::off(),
        },
    ];

    let (router, _engine) = super::ec2_query::emulator();
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        // A pair of ranges of this row's own, so every row peers two VPCs nothing else holds.
        let offset = index * 2;
        let id = active_connection(
            &router,
            case,
            &format!("10.{}.0.0/16", 100 + offset),
            &format!("10.{}.0.0/16", 101 + offset),
        )
        .await;

        let mut params = Vec::new();
        if let Some(options) = row.requester {
            params.extend(option_params("Requester", options));
        }
        if let Some(options) = row.accepter {
            params.extend(option_params("Accepter", options));
        }
        let (status, body) = modify(&router, &id, &params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with body {body}"
        );

        // What the call ANSWERED: the sides it was asked about, and only those.
        let answered_requester = answered(case, &body, "requesterPeeringConnectionOptions");
        let expected_requester = row.requester.map(|_| row.expected_requester);
        assert_eq!(
            answered_requester, expected_requester,
            "case {case:?}: expected the answer to carry {expected_requester:?} for the \
             requester side, got {answered_requester:?}"
        );
        let answered_accepter = answered(case, &body, "accepterPeeringConnectionOptions");
        let expected_accepter = row.accepter.map(|_| row.expected_accepter);
        assert_eq!(
            answered_accepter, expected_accepter,
            "case {case:?}: expected the answer to carry {expected_accepter:?} for the accepter \
             side, got {answered_accepter:?}"
        );

        // ... and what the connection is DESCRIBED with afterwards: both sides, the one the
        // request said nothing about included.
        let read_requester = described_options(&router, case, &id, "requesterVpcInfo").await;
        assert_eq!(
            read_requester,
            Some(row.expected_requester),
            "case {case:?}: expected the describe to report {:?} for the requester side, got \
             {read_requester:?}",
            row.expected_requester
        );
        let read_accepter = described_options(&router, case, &id, "accepterVpcInfo").await;
        assert_eq!(
            read_accepter,
            Some(row.expected_accepter),
            "case {case:?}: expected the describe to report {:?} for the accepter side, got \
             {read_accepter:?}",
            row.expected_accepter
        );
    }
}

/// RULE: an option a request does not name keeps the value an earlier call gave it, so a
/// caller turns one option on or off without disturbing the rest of the side's set.
#[tokio::test]
async fn an_option_a_request_leaves_out_keeps_the_value_it_had() {
    let (router, _engine) = super::ec2_query::emulator();
    let id = active_connection(&router, "one option at a time", "10.60.0.0/16", "10.61.0.0/16")
        .await;

    // One call of the sequence: what it asks for, and what the requester side's options come
    // to once it has been made.
    struct Step {
        case: &'static str,
        asked: &'static [(&'static str, bool)],
        expected: Options,
    }
    let steps: &[Step] = &[
        Step {
            case: "the DNS option on",
            asked: &[(DNS_OPTION, true)],
            expected: Options::with_dns(),
        },
        Step {
            case: "another option on, the DNS one untouched",
            asked: &[(EGRESS_TO_CLASSIC_LINK_OPTION, true)],
            expected: Options {
                dns: Some(true),
                egress_from_classic_link: Some(false),
                egress_to_classic_link: Some(true),
            },
        },
        Step {
            case: "the DNS option off again, the other one untouched",
            asked: &[(DNS_OPTION, false)],
            expected: Options {
                dns: Some(false),
                egress_from_classic_link: Some(false),
                egress_to_classic_link: Some(true),
            },
        },
    ];

    for step in steps {
        let (case, asked, expected) = (step.case, step.asked, &step.expected);
        let params = option_params("Requester", asked);
        let (status, body) = modify(&router, &id, &params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with body {body}"
        );
        let answered_options = answered(case, &body, "requesterPeeringConnectionOptions");
        assert_eq!(
            answered_options,
            Some(*expected),
            "case {case:?}: expected the answer to carry {expected:?}, got {answered_options:?}"
        );
        let read = described_options(&router, case, &id, "requesterVpcInfo").await;
        assert_eq!(
            read,
            Some(*expected),
            "case {case:?}: expected the describe to report {expected:?}, got {read:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Whose side it is
// ---------------------------------------------------------------------------

/// RULE: a side's options are the account that owns that side's VPC to change, and are changed
/// in that VPC's own Region — so a side another account owns, and a side in another Region
/// than the call was made in, are refused and nothing of the connection moves.
#[tokio::test]
async fn a_side_this_caller_does_not_own_is_refused() {
    let (router, _engine) = super::ec2_query::emulator();

    // A connection whose accepter VPC belongs to another account: "The accepter VPC can belong
    // to another Amazon Web Services account" (`CreateVpcPeeringConnection`).
    let cross_account = requested_connection(
        &router,
        "a cross-account accepter",
        "10.70.0.0/16",
        &[
            param("PeerVpcId", OTHER_ACCOUNT_VPC_ID),
            param("PeerOwnerId", OTHER_ACCOUNT),
        ],
    )
    .await;
    // ... and one whose accepter VPC is in another Region.
    let other_accepter = create_vpc(&router, "10.72.0.0/16").await;
    let inter_region = requested_connection(
        &router,
        "an inter-Region accepter",
        "10.71.0.0/16",
        &[
            param("PeerVpcId", &other_accepter),
            param("PeerRegion", OTHER_REGION),
        ],
    )
    .await;

    // (the case, the connection, the Region the call is made in, the side it names)
    let rows: &[(&str, &str, &str, &str)] = &[
        (
            "the accepter side of a cross-account connection",
            &cross_account,
            REGION,
            "Accepter",
        ),
        (
            "the accepter side of an inter-Region connection",
            &inter_region,
            REGION,
            "Accepter",
        ),
        (
            "the requester side, asked for outside the requester's Region",
            &inter_region,
            OTHER_REGION,
            "Requester",
        ),
    ];

    for (case, id, region, side) in rows {
        let params = option_params(side, &[(DNS_OPTION, true)]);
        let (status, body) = modify_in(&router, region, id, &params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            OPERATION_NOT_PERMITTED,
            "case {case:?}: expected the standing refusal, got {body}"
        );
        assert!(
            error_message(&body).contains(id),
            "case {case:?}: expected the refusal to name the connection, got {body}"
        );
        // Nothing was written: both sides' options are still the ones a connection is created
        // with. (The cross-account connection's accepter VPC is not this account's, so the
        // describe is only asked about the connection's own sides it reports.)
        for name in ["requesterVpcInfo", "accepterVpcInfo"] {
            let read = described_options(&router, case, id, name).await;
            assert_eq!(
                read,
                Some(Options::off()),
                "case {case:?}: expected {name} to keep the options it had, got {read:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// An id that names no connection, and a dry run
// ---------------------------------------------------------------------------

/// RULE: a value that is no peering connection id is refused as malformed before anything is
/// looked up; a well-formed id this account holds no connection for is refused as not found,
/// with the sentence this operation words that refusal in.
#[tokio::test]
async fn an_id_that_names_no_connection_is_refused() {
    let (router, _engine) = super::ec2_query::emulator();
    // One connection really exists, so a refusal is about the id the request named rather than
    // about an empty store.
    let held = active_connection(&router, "a connection that exists", "10.80.0.0/16", "10.81.0.0/16")
        .await;

    // (the case, the id the request names, the code it is refused with)
    let rows: &[(&str, &str, &str)] = &[
        (
            "a long-form id of no connection",
            "pcx-00000000000000000",
            INVALID_VPC_PEERING_CONNECTION_ID_NOT_FOUND,
        ),
        (
            "a short-form id of no connection",
            "pcx-1a2b3c4d",
            INVALID_VPC_PEERING_CONNECTION_ID_NOT_FOUND,
        ),
        (
            "another long-form id of no connection",
            "pcx-0fedcba9876543210",
            INVALID_VPC_PEERING_CONNECTION_ID_NOT_FOUND,
        ),
        (
            "an id of another resource kind",
            "vpc-0a1b2c3d4e5f60718",
            INVALID_VPC_PEERING_CONNECTION_ID_MALFORMED,
        ),
        (
            "the prefix with no digits",
            "pcx-",
            INVALID_VPC_PEERING_CONNECTION_ID_MALFORMED,
        ),
        (
            "digits of neither id length",
            "pcx-0a1b2c",
            INVALID_VPC_PEERING_CONNECTION_ID_MALFORMED,
        ),
        (
            "digits outside the hexadecimal alphabet",
            "pcx-0a1b2c3z",
            INVALID_VPC_PEERING_CONNECTION_ID_MALFORMED,
        ),
        ("a value that is no id at all", "peering", INVALID_VPC_PEERING_CONNECTION_ID_MALFORMED),
    ];

    for (case, id, expected) in rows {
        let params = option_params("Requester", &[(DNS_OPTION, true)]);
        let (status, body) = modify(&router, id, &params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            &code, expected,
            "case {case:?}: expected {expected}, got {code} with body {body}"
        );
        if *expected == INVALID_VPC_PEERING_CONNECTION_ID_NOT_FOUND {
            let message = error_message(&body);
            let wanted = format!("The peering ID '{id}' does not exist");
            assert_eq!(
                message, wanted,
                "case {case:?}: expected {wanted:?}, got {message:?}"
            );
        }
    }

    // The connection that does exist was left alone by every one of those refusals.
    let read = described_options(&router, "a connection that exists", &held, "requesterVpcInfo")
        .await;
    assert_eq!(
        read,
        Some(Options::off()),
        "case \"a connection that exists\": expected the stored connection to keep the options \
         it had, got {read:?}"
    );
}

/// RULE: a dry run reports that the request would have succeeded and writes nothing.
#[tokio::test]
async fn a_dry_run_changes_nothing() {
    let (router, _engine) = super::ec2_query::emulator();
    let case = "a dry run";
    let id = active_connection(&router, case, "10.90.0.0/16", "10.91.0.0/16").await;

    let mut params = option_params("Requester", &[(DNS_OPTION, true)]);
    params.push(param("DryRun", "true"));
    let (status, body) = modify(&router, &id, &params).await;
    assert_eq!(
        status, 412,
        "case {case:?}: expected HTTP 412, got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        DRY_RUN_OPERATION,
        "case {case:?}: expected the dry-run refusal, got {body}"
    );
    let read = described_options(&router, case, &id, "requesterVpcInfo").await;
    assert_eq!(
        read,
        Some(Options::off()),
        "case {case:?}: expected the connection to keep the options it had, got {read:?}"
    );
}

// ---------------------------------------------------------------------------
// Every lifecycle refusal names the move it attempted
// ---------------------------------------------------------------------------

/// One of the lifecycle's calls: the operation, the state it moves a connection it can act on
/// into, and which states it can act on.
struct LifecycleCall {
    action: &'static str,
    /// The state the call's own writer records, which is the move it asks for.
    attempted: &'static str,
    /// Whether a connection in this state is one the call acts on.
    acts_on: fn(Option<&str>) -> bool,
}

/// RULE: a lifecycle call refused by the state of the connection it names reports
/// `InvalidStateTransition` with BOTH ends of the move it attempted — the state the connection
/// is in and the state the call would have moved it to.
#[tokio::test]
async fn a_state_transition_refusal_names_the_move_it_attempted() {
    let calls: &[LifecycleCall] = &[
        LifecycleCall {
            action: "AcceptVpcPeeringConnection",
            attempted: VPC_PEERING_CONNECTION_STATE_PROVISIONING,
            acts_on: vpc_peering_connection_holds_its_pair,
        },
        LifecycleCall {
            action: "RejectVpcPeeringConnection",
            attempted: VPC_PEERING_CONNECTION_STATE_REJECTED,
            acts_on: vpc_peering_connection_awaits_acceptance,
        },
        LifecycleCall {
            action: "DeleteVpcPeeringConnection",
            attempted: VPC_PEERING_CONNECTION_STATE_DELETING,
            acts_on: vpc_peering_connection_is_deletable,
        },
    ];

    let (router, engine) = super::ec2_query::emulator();
    let id = active_connection(
        &router,
        "the lifecycle catalog",
        "10.120.0.0/16",
        "10.121.0.0/16",
    )
    .await;

    let mut refused = 0;
    for call_under_test in calls {
        for code in VPC_PEERING_CONNECTION_STATE_REASON_CODE_VALUES.iter().copied() {
            if (call_under_test.acts_on)(Some(code)) {
                // A state this call acts on is answered rather than refused; the states it
                // refuses are the rows of this table.
                continue;
            }
            let case = format!("{} on a {code} connection", call_under_test.action);
            seed_status(&engine, &id, code);
            let params = [param("VpcPeeringConnectionId", &id)];
            let (status, body) = call(&router, REGION, call_under_test.action, &params).await;
            refused += 1;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status} with body {body}"
            );
            assert_eq!(
                error_code(&body),
                INVALID_STATE_TRANSITION,
                "case {case:?}: expected the state-transition refusal, got {body}"
            );
            let message = error_message(&body);
            let wanted = format!(
                "Invalid state transition for {id}, attempted to transition from {code} to {}",
                call_under_test.attempted
            );
            assert_eq!(
                message, wanted,
                "case {case:?}: expected {wanted:?}, got {message:?}"
            );
        }
    }
    assert!(
        refused >= calls.len(),
        "the table must refuse at least one state per call, refused {refused}"
    );
}
