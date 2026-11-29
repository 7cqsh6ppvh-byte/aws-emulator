// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `DisassociateIpamResourceDiscovery`, driven over the wire the service
//! actually speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST whose body carries
//! `Action=…`, answered with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rules under test:
//!
//! * the disassociate takes down exactly the stored association its id names and answers THAT
//!   association — every member the associate stored (its id, its ARN, the two resources it
//!   links, the owning account, the default flag and its tags) unchanged, with only the
//!   lifecycle state moved to the non-terminal one of a link being taken down, so no member is
//!   rebuilt from the request;
//! * that state is transient: a caller reading straight back still sees it, and the clock then
//!   ENDS the link whether or not anybody calls again — the association stops being reported and
//!   the IPAM's own count of the associations against it is recomputed from the ones that remain;
//! * every other association the store holds is untouched, so one disassociate ends one link;
//! * a request the documented contract does not admit is refused with the code naming what was
//!   wrong — the resource's `Malformed` code for a value that is no association id at all, its
//!   `NotFound` code for a well-formed id the account holds no association for, `IncorrectState`
//!   for an association already being taken down and for the DEFAULT association an IPAM came up
//!   with ("when you create an IPAM, a default resource discovery is created for your IPAM and
//!   it's associated with your IPAM", `IpamResourceDiscoveryAssociation$IsDefault`) — and
//!   `DryRunOperation` for a permission check, which changes nothing.
//!
//! Each table row is a distinct input along what those rules generalise over: how many tags the
//! association carries, whether it was made with a client token, whether the discovery it links
//! is one a caller created or another IPAM's default one, how many associations the IPAM holds
//! beside it, and which member of a refused request is at fault and in what way. Nothing here
//! waits a fixed time: where the clock owes a move, the condition is looked at AGAIN until it
//! holds or a deadline far past the service's own transition span passes.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use ec2::ops::describe_ipam_resource_discovery_associations::{
    INVALID_IPAM_RESOURCE_DISCOVERY_ASSOCIATION_ID_MALFORMED,
    INVALID_IPAM_RESOURCE_DISCOVERY_ASSOCIATION_ID_NOT_FOUND,
};
use ec2::ops::types::IPAM_RESOURCE_DISCOVERY_ASSOCIATION_STATE_VALUES;
use ec2::state::{
    id_not_found_message, invalid_id_message, resource_state_message, DRY_RUN_OPERATION,
    DRY_RUN_OPERATION_MESSAGE, DRY_RUN_OPERATION_STATUS, INCORRECT_STATE,
    IPAM_ASSOCIATION_STATE_ASSOCIATE_COMPLETE,
    IPAM_ASSOCIATION_STATE_ASSOCIATE_IN_PROGRESS,
    IPAM_ASSOCIATION_STATE_DISASSOCIATE_IN_PROGRESS,
    IPAM_RESOURCE_DISCOVERY_ASSOCIATION_ID_PREFIX,
    RESOURCE_TYPE_IPAM_RESOURCE_DISCOVERY_ASSOCIATION, TRANSITION_DELAY,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, error_code, error_message};
use super::wire::{child, child_text, document, is_long_id, param, Param};

/// The Region every call here is signed for, which is therefore each IPAM's home Region.
const REGION: &str = "us-east-1";

/// The action under test.
const ACTION: &str = "DisassociateIpamResourceDiscovery";

/// The read every round trip below goes through.
const DESCRIBE: &str = "DescribeIpamResourceDiscoveryAssociations";

/// The HTTP status EC2 answers a refused request with.
const REFUSAL_STATUS: u16 = 400;

/// How the refusals below name the resource whose state blocks the request: the KIND
/// `IncorrectState` carries, in the same words `DeleteIpamScope` names an IPAM scope by.
const ASSOCIATION_KIND: &str = "IPAM resource discovery association";

/// How a `NotFound` refusal names the resource the id belongs to: this resource's modelled type
/// followed by `ID`, as `crate::ops::describe_ipam_resource_discovery_associations` words it.
fn not_found_kind() -> String {
    format!("{RESOURCE_TYPE_IPAM_RESOURCE_DISCOVERY_ASSOCIATION} ID")
}

/// The deadline every poll below gives up at: a large multiple of the service's own transition
/// span, so an assertion is about the state the clock owes and never about how fast the host
/// runs.
fn removal_deadline() -> Duration {
    TRANSITION_DELAY * 60
}

/// How long one look waits before looking again — a fraction of that span, so a poll inside the
/// deadline above costs many looks rather than one.
fn poll_interval() -> Duration {
    TRANSITION_DELAY / 10
}

/// The emulator the tests drive, as [`super::ec2_query::emulator`] builds it: the router and the
/// engine its store lives in.
fn emulator() -> (MultiServiceRouter, std::sync::Arc<engine::InMemoryEngine>) {
    super::ec2_query::emulator()
}

/// One call of `action` signed for the Region above.
async fn invoke(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One call of `action` requiring success, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = invoke(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// The IPAM a suite associates discoveries with: what a request names it by, and the default
/// resource discovery and association it came up with.
struct CreatedIpam {
    /// The `IpamId` an associate request names.
    id: String,
    /// "The default resource discovery is the resource discovery automatically created when you
    /// create an IPAM" (`IpamResourceDiscovery$IsDefault`).
    default_discovery: String,
    /// The association `CreateIpam` made between the two above.
    default_association: String,
}

/// Create one IPAM through the operation that owns it, and answer what it is named by.
async fn create_ipam(case: &str, router: &MultiServiceRouter) -> CreatedIpam {
    let body = ok(case, router, "CreateIpam", &[]).await;
    let parsed = document(case, &body);
    let ipam = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "ipamId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no IPAM (no <ipamId>) in {body}"));
    let read = |name: &str| -> String {
        child_text(ipam, name)
            .unwrap_or_else(|| panic!("case {case:?}: no <{name}> on the IPAM in {body}"))
    };
    CreatedIpam {
        id: read("ipamId"),
        default_discovery: read("defaultResourceDiscoveryId"),
        default_association: read("defaultResourceDiscoveryAssociationId"),
    }
}

/// Create one resource discovery through the operation that owns it, and answer its id.
async fn create_discovery(case: &str, router: &MultiServiceRouter) -> String {
    let body = ok(case, router, "CreateIpamResourceDiscovery", &[]).await;
    let parsed = document(case, &body);
    let discovery = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "ipamResourceDiscoveryId").is_some())
        .unwrap_or_else(|| {
            panic!("case {case:?}: no discovery (no <ipamResourceDiscoveryId>) in {body}")
        });
    child_text(discovery, "ipamResourceDiscoveryId")
        .unwrap_or_else(|| panic!("case {case:?}: the discovery has no id in {body}"))
}

/// One resource discovery association as a response reports it: every member read off the wire,
/// with the tags flattened into comparable values.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReportedAssociation {
    owner_id: Option<String>,
    association_id: Option<String>,
    association_arn: Option<String>,
    discovery_id: Option<String>,
    ipam_id: Option<String>,
    ipam_arn: Option<String>,
    ipam_region: Option<String>,
    is_default: Option<String>,
    discovery_status: Option<String>,
    state: Option<String>,
    tags: Vec<(String, String)>,
}

/// The one association an associate's or a disassociate's response carries.
fn reported_association(case: &str, body: &str) -> ReportedAssociation {
    let parsed = document(case, body);
    let node = parsed
        .descendants()
        .find(|node| {
            node.is_element() && child(*node, "ipamResourceDiscoveryAssociationId").is_some()
        })
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: no association (no <ipamResourceDiscoveryAssociationId>) in {body}"
            )
        });
    let tags = child(node, "tagSet")
        .map(|set| {
            set.children()
                .filter(|item| item.is_element())
                .map(|item| {
                    (
                        child_text(item, "key").unwrap_or_default(),
                        child_text(item, "value").unwrap_or_default(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    ReportedAssociation {
        owner_id: child_text(node, "ownerId"),
        association_id: child_text(node, "ipamResourceDiscoveryAssociationId"),
        association_arn: child_text(node, "ipamResourceDiscoveryAssociationArn"),
        discovery_id: child_text(node, "ipamResourceDiscoveryId"),
        ipam_id: child_text(node, "ipamId"),
        ipam_arn: child_text(node, "ipamArn"),
        ipam_region: child_text(node, "ipamRegion"),
        is_default: child_text(node, "isDefault"),
        discovery_status: child_text(node, "resourceDiscoveryStatus"),
        state: child_text(node, "state"),
        tags,
    }
}

/// The form fields for one `ipam-resource-discovery-association` tag specification.
fn tag_params(tags: &[(&str, &str)]) -> Vec<Param> {
    if tags.is_empty() {
        return Vec::new();
    }
    let mut params = vec![param(
        "TagSpecification.1.ResourceType",
        RESOURCE_TYPE_IPAM_RESOURCE_DISCOVERY_ASSOCIATION,
    )];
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
    params
}

/// Associate `discovery_id` with `ipam_id` through the operation that owns that link, and answer
/// the association it reported.
async fn associate(
    case: &str,
    router: &MultiServiceRouter,
    ipam_id: &str,
    discovery_id: &str,
    tags: &[(&str, &str)],
    token: Option<&str>,
) -> ReportedAssociation {
    let mut params = vec![
        param("IpamId", ipam_id),
        param("IpamResourceDiscoveryId", discovery_id),
    ];
    if let Some(token) = token {
        params.push(param("ClientToken", token));
    }
    params.extend(tag_params(tags));
    let body = ok(case, router, "AssociateIpamResourceDiscovery", &params).await;
    reported_association(case, &body)
}

/// One `DisassociateIpamResourceDiscovery` naming `association_id`.
async fn disassociate(
    router: &MultiServiceRouter,
    association_id: &str,
) -> (u16, String) {
    invoke(
        router,
        ACTION,
        &[param("IpamResourceDiscoveryAssociationId", association_id)],
    )
    .await
}

/// One `DescribeIpamResourceDiscoveryAssociations` narrowed to `association_id`.
async fn describe_one(router: &MultiServiceRouter, association_id: &str) -> (u16, String) {
    invoke(
        router,
        DESCRIBE,
        &[param("IpamResourceDiscoveryAssociationId.1", association_id)],
    )
    .await
}

/// "The IPAM's resource discovery association count"
/// (`Ipam$ResourceDiscoveryAssociationCount`), as `DescribeIpams` reports it for one IPAM.
async fn association_count(case: &str, router: &MultiServiceRouter, ipam_id: &str) -> String {
    let body = ok(case, router, "DescribeIpams", &[param("IpamId.1", ipam_id)]).await;
    let parsed = document(case, &body);
    let node = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "ipamId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no IPAM (no <ipamId>) in {body}"));
    child_text(node, "resourceDiscoveryAssociationCount").unwrap_or_else(|| {
        panic!("case {case:?}: no <resourceDiscoveryAssociationCount> on the IPAM in {body}")
    })
}

/// The ids of every association the store holds, which is what proves a refusal wrote nothing.
fn stored_association_ids(engine: &engine::InMemoryEngine) -> BTreeSet<String> {
    let state = ec2::state::service_state(engine).expect("the EC2 store");
    let store = state.lock();
    store
        .ipam_resource_discovery_associations
        .keys()
        .cloned()
        .collect()
}

/// The state one stored association is in, or `None` once the store holds it no longer.
fn stored_association_state(
    engine: &engine::InMemoryEngine,
    association_id: &str,
) -> Option<String> {
    let state = ec2::state::service_state(engine).expect("the EC2 store");
    let store = state.lock();
    store
        .ipam_resource_discovery_associations
        .get(association_id)
        .and_then(|association| association.state.clone())
}

/// Look at `association_id` AGAIN until the describe of it refuses — the end of the link the
/// clock owed the disassociate — or a deadline far past the service's own transition span
/// passes. The condition is waited for, never a fixed time.
async fn poll_until_gone(case: &str, router: &MultiServiceRouter, association_id: &str) {
    let deadline = Instant::now() + removal_deadline();
    loop {
        let (status, body) = describe_one(router, association_id).await;
        if status == REFUSAL_STATUS {
            assert_eq!(
                error_code(&body),
                INVALID_IPAM_RESOURCE_DISCOVERY_ASSOCIATION_ID_NOT_FOUND,
                "case {case:?}: expected the ended association {association_id} to answer \
                 {INVALID_IPAM_RESOURCE_DISCOVERY_ASSOCIATION_ID_NOT_FOUND}, got {body}"
            );
            assert_eq!(
                error_message(&body),
                id_not_found_message(&not_found_kind(), association_id),
                "case {case:?}: expected this resource's own not-found sentence for \
                 {association_id}, got {body}"
            );
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {association_id} to stop being reported, got HTTP \
             {status} with {body}"
        );
        tokio::time::sleep(poll_interval()).await;
    }
}

// ---------------------------------------------------------------------------
// What the disassociate takes down
// ---------------------------------------------------------------------------

/// One row of the disassociate table: the case, the tags the association carries, whether the
/// associate that made it carried a client token, and whether the discovery it links is one a
/// caller created (`false`) or another IPAM's own default one (`true`).
struct DisassociateCase {
    case: &'static str,
    tags: Vec<(&'static str, &'static str)>,
    with_token: bool,
    default_discovery: bool,
}

/// The rule: a disassociate takes down exactly the association its id names, answering that
/// stored association with only its state moved to the non-terminal one of a link being taken
/// down — and the clock then ends the link, which the IPAM's recomputed association count and
/// the describe that stops reporting it both show.
#[tokio::test]
async fn disassociate_ipam_resource_discovery_ends_the_link_it_names() {
    let (router, engine) = emulator();
    let target = create_ipam("the IPAM the associations are made against", &router).await;
    // The IPAM whose own default resource discovery one row associates elsewhere, so a row's
    // discovery is not always one `CreateIpamResourceDiscovery` made.
    let other = create_ipam("the IPAM whose default discovery is associated", &router).await;

    let cases = [
        DisassociateCase {
            case: "no tag and no token",
            tags: Vec::new(),
            with_token: false,
            default_discovery: false,
        },
        DisassociateCase {
            case: "an association made with a client token",
            tags: Vec::new(),
            with_token: true,
            default_discovery: false,
        },
        DisassociateCase {
            case: "one tag",
            tags: vec![("Name", "discovery-alpha")],
            with_token: false,
            default_discovery: false,
        },
        DisassociateCase {
            case: "three tags and a token",
            tags: vec![("Name", "discovery-beta"), ("Team", "network"), ("Env", "prod")],
            with_token: true,
            default_discovery: false,
        },
        DisassociateCase {
            case: "another IPAM's default resource discovery",
            tags: vec![("Name", "discovery-gamma")],
            with_token: false,
            default_discovery: true,
        },
    ];

    // Every association the rows make, so the assertions below can tell the one each row ends
    // from the ones it must leave alone.
    let mut made: Vec<(&str, ReportedAssociation)> = Vec::new();
    for (nth, row) in cases.iter().enumerate() {
        let case = row.case;
        let discovery = if row.default_discovery {
            other.default_discovery.clone()
        } else {
            create_discovery(case, &router).await
        };
        let token = row.with_token.then(|| format!("token-{nth}"));
        let association = associate(
            case,
            &router,
            &target.id,
            &discovery,
            &row.tags,
            token.as_deref(),
        )
        .await;
        made.push((case, association));
    }

    let mut ended: BTreeSet<String> = BTreeSet::new();
    for (case, association) in &made {
        let association_id = association
            .association_id
            .clone()
            .unwrap_or_else(|| panic!("case {case:?}: the association has no id"));
        assert!(
            is_long_id(
                IPAM_RESOURCE_DISCOVERY_ASSOCIATION_ID_PREFIX,
                &association_id
            ),
            "case {case:?}: expected an association id of this resource's own form, \
             got {association_id:?}"
        );

        let (status, body) = disassociate(&router, &association_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from {ACTION}, got {status} with body {body}"
        );
        let answered = reported_association(case, &body);
        // The answer is the STORED association, with only the state moved: every other member
        // the associate wrote is carried through rather than rebuilt from the request.
        assert_eq!(
            answered,
            ReportedAssociation {
                state: Some(IPAM_ASSOCIATION_STATE_DISASSOCIATE_IN_PROGRESS.to_string()),
                ..association.clone()
            },
            "case {case:?}: expected the association the associate stored with only its state \
             moved to {IPAM_ASSOCIATION_STATE_DISASSOCIATE_IN_PROGRESS:?}, got {answered:?}"
        );
        ended.insert(association_id);
    }

    // The clock ends every link that was taken down, whether or not anybody calls again.
    for association_id in &ended {
        poll_until_gone("the clock ends the link", &router, association_id).await;
    }

    // What remains: each IPAM's own default association, and nothing the rows made.
    assert_eq!(
        stored_association_ids(&engine),
        BTreeSet::from([
            target.default_association.clone(),
            other.default_association.clone(),
        ]),
        "every association the rows made has left the store, and both defaults remain"
    );
    // The round trip: the IPAM's own count is recomputed from the associations that remain.
    assert_eq!(
        association_count("the recounted IPAM", &router, &target.id).await,
        "1",
        "the IPAM counts only its own default association once every link is ended"
    );
    assert_eq!(
        association_count("the other IPAM", &router, &other.id).await,
        "1",
        "the IPAM whose discovery was associated elsewhere still counts its default association"
    );
}

/// The rule: the state a disassociate answers is NON-TERMINAL — a caller reading straight back
/// still sees the link being taken down, and the association is still reported while it is, so
/// the span is never zero.
#[tokio::test]
async fn a_disassociated_association_is_reported_while_it_is_being_taken_down() {
    let case = "the transient state a caller reads back";
    let (router, engine) = emulator();
    let target = create_ipam(case, &router).await;
    let discovery = create_discovery(case, &router).await;
    let association = associate(case, &router, &target.id, &discovery, &[], None).await;
    let association_id = association
        .association_id
        .clone()
        .expect("the association has an id");

    let (status, body) = disassociate(&router, &association_id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {ACTION}, got {status} with body {body}"
    );

    // The read a caller makes straight after the call: the association is still reported, in the
    // state the disassociate put it in.
    let (status, body) = describe_one(&router, &association_id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the association to still be reported, got {status} with {body}"
    );
    assert_eq!(
        reported_association(case, &body).state.as_deref(),
        Some(IPAM_ASSOCIATION_STATE_DISASSOCIATE_IN_PROGRESS),
        "case {case:?}: expected the describe to report the link being taken down, got {body}"
    );
    assert_eq!(
        stored_association_state(&engine, &association_id).as_deref(),
        Some(IPAM_ASSOCIATION_STATE_DISASSOCIATE_IN_PROGRESS),
        "case {case:?}: expected the store to hold the link being taken down"
    );

    // The IPAM's own default association is untouched by the disassociate of another link.
    assert!(
        stored_association_state(&engine, &target.default_association)
            .is_some_and(|state| state == IPAM_ASSOCIATION_STATE_ASSOCIATE_IN_PROGRESS
                || state == IPAM_ASSOCIATION_STATE_ASSOCIATE_COMPLETE),
        "case {case:?}: expected the IPAM's default association to be unaffected, got {:?}",
        stored_association_state(&engine, &target.default_association)
    );

    poll_until_gone(case, &router, &association_id).await;
}

// ---------------------------------------------------------------------------
// What the disassociate refuses
// ---------------------------------------------------------------------------

/// The rule: a request the documented contract does not admit is refused with the code naming
/// what was wrong — the resource's `Malformed` code for a value that is no association id at
/// all, its `NotFound` code for a well-formed id the account holds no association for,
/// `IncorrectState` for an association already being taken down and for an IPAM's default one,
/// and `DryRunOperation` for a permission check — and NOTHING is taken down.
#[tokio::test]
async fn disassociate_ipam_resource_discovery_refuses_what_the_contract_does_not_admit() {
    let (router, engine) = emulator();
    let case = "the IPAM the refusals aim at";
    let target = create_ipam(case, &router).await;
    let discovery = create_discovery(case, &router).await;
    let association = associate(case, &router, &target.id, &discovery, &[], None)
        .await
        .association_id
        .expect("the association has an id");
    // The one association this suite really ends, which the `IncorrectState` of a second
    // disassociate below needs.
    let ending = {
        let second = create_discovery("the association ended twice", &router).await;
        associate(
            "the association ended twice",
            &router,
            &target.id,
            &second,
            &[],
            None,
        )
        .await
        .association_id
        .expect("the association has an id")
    };
    let (status, body) = disassociate(&router, &ending).await;
    assert_eq!(
        status, 200,
        "the first disassociate of {ending} succeeds, got {status} with {body}"
    );
    // Asked straight after that call, while the link is still being taken down: an association
    // a disassociate has already been asked for has no link left to take down, so the second
    // call is refused for the state it is in rather than restarting the clock on it.
    {
        let case = "an association already being taken down";
        let (status, body) = disassociate(&router, &ending).await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            INCORRECT_STATE,
            "case {case:?}: expected the code {INCORRECT_STATE}, got {body}"
        );
        assert_eq!(
            error_message(&body),
            resource_state_message(
                ASSOCIATION_KIND,
                &ending,
                IPAM_ASSOCIATION_STATE_DISASSOCIATE_IN_PROGRESS,
            ),
            "case {case:?}: expected this refusal's own sentence, got {body}"
        );
    }

    // Values that are no association id at all: this resource's prefix is `…-assoc`, and an EC2
    // resource id carries 8 or 17 lowercase hexadecimal digits after its prefix.
    let malformed = [
        "not-an-association",
        "ipam-res-disco-assoc-zzzzzzzz",
        "ipam-res-disco-assoc-0123456",
        // The DISCOVERY's own id: a well-formed id of another resource names no association.
        discovery.as_str(),
    ];
    // A well-formed id of this resource's own form the account holds no association for.
    let unknown = "ipam-res-disco-assoc-00000000000000000";

    // (case, params, expected status, expected code, expected message)
    let mut cases: Vec<(String, Vec<Param>, u16, &str, String)> = Vec::new();
    for value in malformed {
        cases.push((
            format!("a value that is no association id at all: {value}"),
            vec![param("IpamResourceDiscoveryAssociationId", value)],
            REFUSAL_STATUS,
            INVALID_IPAM_RESOURCE_DISCOVERY_ASSOCIATION_ID_MALFORMED,
            invalid_id_message(value),
        ));
        // The form of the id is a fact about the REQUEST, so it is answered ahead of the
        // permission check a `DryRun` asks for.
        cases.push((
            format!("a dry run naming something that is no association id: {value}"),
            vec![
                param("IpamResourceDiscoveryAssociationId", value),
                param("DryRun", "true"),
            ],
            REFUSAL_STATUS,
            INVALID_IPAM_RESOURCE_DISCOVERY_ASSOCIATION_ID_MALFORMED,
            invalid_id_message(value),
        ));
    }
    cases.push((
        "a well-formed id the account holds no association for".to_string(),
        vec![param("IpamResourceDiscoveryAssociationId", unknown)],
        REFUSAL_STATUS,
        INVALID_IPAM_RESOURCE_DISCOVERY_ASSOCIATION_ID_NOT_FOUND,
        id_not_found_message(&not_found_kind(), unknown),
    ));
    cases.push((
        "the default association an IPAM came up with".to_string(),
        vec![param(
            "IpamResourceDiscoveryAssociationId",
            &target.default_association,
        )],
        REFUSAL_STATUS,
        INCORRECT_STATE,
        format!(
            "The IPAM resource discovery association ({}) is a default association and cannot \
             be disassociated.",
            target.default_association
        ),
    ));
    cases.push((
        "a permission check of a request that would have succeeded".to_string(),
        vec![
            param("IpamResourceDiscoveryAssociationId", &association),
            param("DryRun", "true"),
        ],
        DRY_RUN_OPERATION_STATUS,
        DRY_RUN_OPERATION,
        DRY_RUN_OPERATION_MESSAGE.to_string(),
    ));

    for (case, params, wanted_status, wanted_code, wanted_message) in &cases {
        let (status, body) = invoke(&router, ACTION, params).await;
        assert_eq!(
            status, *wanted_status,
            "case {case:?}: expected HTTP {wanted_status}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            *wanted_code,
            "case {case:?}: expected the code {wanted_code}, got {body}"
        );
        assert_eq!(
            error_message(&body),
            *wanted_message,
            "case {case:?}: expected this refusal's own sentence, got {body}"
        );
    }

    // Nothing a refusal named was taken down: the association the dry run asked about is still
    // associated, and the IPAM's default one is still there.
    assert!(
        stored_association_state(&engine, &association)
            .is_some_and(|state| state != IPAM_ASSOCIATION_STATE_DISASSOCIATE_IN_PROGRESS),
        "the refused requests left {association} associated, got {:?}",
        stored_association_state(&engine, &association)
    );
    assert!(
        stored_association_state(&engine, &target.default_association)
            .is_some_and(|state| state != IPAM_ASSOCIATION_STATE_DISASSOCIATE_IN_PROGRESS),
        "the refused request left the IPAM's default association in place, got {:?}",
        stored_association_state(&engine, &target.default_association)
    );
    // The one link this suite did end is still the only one that goes away.
    poll_until_gone("the one ended link", &router, &ending).await;
    assert_eq!(
        stored_association_ids(&engine),
        BTreeSet::from([target.default_association.clone(), association.clone()]),
        "only the association this suite disassociated has left the store"
    );
}

// ---------------------------------------------------------------------------
// The words this suite asserts
// ---------------------------------------------------------------------------

/// Every state word written into an assertion above is a member of the modelled catalog it
/// belongs to, so no row can pin a value the API does not have.
#[test]
fn the_asserted_states_are_the_models_own() {
    for (case, word) in [
        (
            "a link being made",
            IPAM_ASSOCIATION_STATE_ASSOCIATE_IN_PROGRESS,
        ),
        ("a link that is made", IPAM_ASSOCIATION_STATE_ASSOCIATE_COMPLETE),
        (
            "a link being taken down",
            IPAM_ASSOCIATION_STATE_DISASSOCIATE_IN_PROGRESS,
        ),
    ] {
        assert!(
            IPAM_RESOURCE_DISCOVERY_ASSOCIATION_STATE_VALUES.contains(&word),
            "case {case:?}: expected {word:?} to be a member of the modelled \
             IpamResourceDiscoveryAssociationState catalog, which carries \
             {IPAM_RESOURCE_DISCOVERY_ASSOCIATION_STATE_VALUES:?}"
        );
    }
}
