// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `DeleteTransitGatewayMulticastDomain`, driven over the wire the
//! service actually speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST whose
//! body carries `Action=DeleteTransitGatewayMulticastDomain`, answered with XML (README.md /
//! OPERATIONS.md "Wire protocol").
//!
//! The rule under test is the one every EC2 delete of a resource whose own state catalog
//! publishes a `deleting` and a `deleted` member follows: the call RECORDS the deletion in the
//! store and answers the stored record in the transient `deleting`, with every other member
//! exactly as the store held it, and the clock then owes that record the terminal `deleted`
//! without anybody asking again — while a request it cannot serve (an id that resolves to no
//! domain of the account, a value that is no multicast domain id at all, a request that leaves
//! the id out, a domain subnets are still associated with, a domain whose delete has already
//! been asked for, and a dry run) is refused with the code that names what is wrong and
//! NOTHING is written.
//!
//! Each row of the success table is a distinct input along what that rule generalises over:
//! how many tags the deleted domain carries (none, one, three including an empty value, and as
//! many as EC2 documents per resource), which of the domain's `enable`/`disable` options the
//! create named, which state the domain is in when the delete arrives (the transient one a
//! create leaves it in and the `available` the clock moves it to), and how many other domains
//! of the same gateway the store holds. The refusal rows are one per way a named domain id can
//! fail to resolve, one per state that admits no further delete, one for the id left out, one
//! for a domain that still holds associations, and one for a dry run of a delete that would
//! have succeeded.

use std::time::Duration;

use ec2::ops::types::TRANSIT_GATEWAY_MULTICAST_DOMAIN_STATE_VALUES;
use ec2::state::{
    ComAmazonawsEc2Amazonec2State as Ec2State, DRY_RUN_OPERATION, INCORRECT_STATE,
    INVALID_TRANSIT_GATEWAY_MULTICAST_DOMAIN_ID_MALFORMED,
    INVALID_TRANSIT_GATEWAY_MULTICAST_DOMAIN_ID_NOT_FOUND, MAX_TAGS_PER_RESOURCE,
    MISSING_PARAMETER, MULTICAST_ASSOCIATION_STATE_ASSOCIATED,
    MulticastDomainAssociationRecord, RESOURCE_TYPE_TRANSIT_GATEWAY_MULTICAST_DOMAIN,
    TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_VPC, TRANSIT_GATEWAY_STATE_AVAILABLE,
    TransitGatewayMulticastDomainRecord,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, error_code, error_message, indexed, required};
use super::wire::{Param, param};

/// The ec2Query `Action` under test.
const ACTION: &str = "DeleteTransitGatewayMulticastDomain";

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The HTTP status EC2 answers `DryRunOperation` with: the request was refused because a
/// precondition the CALLER set holds, not because it was malformed.
const DRY_RUN_STATUS: u16 = 412;

/// The HTTP status every other refusal here carries.
const REFUSAL_STATUS: u16 = 400;

/// How long this suite is willing to wait for a move the clock owes: far longer than the
/// emulator's own span, so a loaded host cannot fail a row that is only slow.
const MOVE_DEADLINE: Duration = Duration::from_secs(60);

/// How often it looks again while waiting for one.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// A member of `TransitGatewayMulticastDomainState`, from the modelled catalog
/// (`smithy_query(query="shape",shape="TransitGatewayMulticastDomainState")`, whose values are
/// `pending | available | deleting | deleted`) rather than written out here.
fn domain_state(name: &str) -> &'static str {
    TRANSIT_GATEWAY_MULTICAST_DOMAIN_STATE_VALUES
        .iter()
        .find(|value| **value == name)
        .unwrap_or_else(|| panic!("{name:?} is no TransitGatewayMulticastDomainState member"))
}

/// One call of `action` signed for the Region above.
async fn invoke(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// The same call, requiring HTTP 200, and the body it answered.
async fn invoke_ok(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[Param],
) -> String {
    let (status, body) = invoke(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// One `TransitGatewayMulticastDomainId=` request member.
fn domain_param(domain_id: &str) -> Vec<Param> {
    vec![param("TransitGatewayMulticastDomainId", domain_id)]
}

/// A transit gateway of this account that is IN SERVICE: created over the wire, then polled
/// through `DescribeTransitGateways` until the clock has moved it to `available`, which is the
/// state a multicast domain can be created on.
///
/// Polled rather than slept for, so the fixture cannot depend on how fast the host applies a
/// move the clock owes.
async fn gateway_in_service(case: &str, router: &MultiServiceRouter) -> String {
    let body = invoke_ok(case, router, "CreateTransitGateway", &[]).await;
    let transit_gateway_id = required(case, &body, "transitGatewayId");
    let deadline = tokio::time::Instant::now() + MOVE_DEADLINE;
    loop {
        let body = invoke_ok(
            case,
            router,
            "DescribeTransitGateways",
            &indexed("TransitGatewayIds", &[transit_gateway_id.as_str()]),
        )
        .await;
        let reported = required(case, &body, "state");
        if reported == TRANSIT_GATEWAY_STATE_AVAILABLE {
            return transit_gateway_id;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "case {case:?}: the fixture's gateway {transit_gateway_id} must reach \
             {TRANSIT_GATEWAY_STATE_AVAILABLE:?}, last read {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The form fields of one `CreateTransitGatewayMulticastDomain` call: the gateway, the option
/// members the row names and the tags it asks for.
fn create_params(
    transit_gateway_id: &str,
    options: &[(&str, &str)],
    tags: &[(String, String)],
) -> Vec<Param> {
    let mut params = vec![param("TransitGatewayId", transit_gateway_id)];
    for (member, value) in options {
        params.push(param(&format!("Options.{member}"), value));
    }
    if !tags.is_empty() {
        params.push(param(
            "TagSpecification.1.ResourceType",
            RESOURCE_TYPE_TRANSIT_GATEWAY_MULTICAST_DOMAIN,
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
    params
}

/// One reported `TransitGatewayMulticastDomain`, as the members a stored domain carries.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reported {
    /// `TransitGatewayMulticastDomain$TransitGatewayMulticastDomainId`.
    domain_id: String,
    /// `$TransitGatewayId`.
    transit_gateway_id: String,
    /// `$TransitGatewayMulticastDomainArn`.
    arn: String,
    /// `$OwnerId`.
    owner_id: String,
    /// `$State`, a member of `TransitGatewayMulticastDomainState`.
    state: String,
    /// `$CreationTime`.
    creation_time: String,
    /// The three members of `$Options`, in the order the shape declares them.
    options: Vec<String>,
    /// `$Tags`, as the (key, value) pairs the body reported.
    tags: Vec<(String, String)>,
}

/// The one multicast domain a response body carries, read member by member.
fn reported(case: &str, body: &str) -> Reported {
    Reported {
        domain_id: required(case, body, "transitGatewayMulticastDomainId"),
        transit_gateway_id: required(case, body, "transitGatewayId"),
        arn: required(case, body, "transitGatewayMulticastDomainArn"),
        owner_id: required(case, body, "ownerId"),
        state: required(case, body, "state"),
        creation_time: required(case, body, "creationTime"),
        options: vec![
            required(case, body, "igmpv2Support"),
            required(case, body, "staticSourcesSupport"),
            required(case, body, "autoAcceptSharedAssociations"),
        ],
        tags: elements(body, "key")
            .into_iter()
            .zip(elements(body, "value"))
            .collect(),
    }
}

/// What `DescribeTransitGatewayMulticastDomains` answers for one domain id.
async fn describe(router: &MultiServiceRouter, domain_id: &str) -> (u16, String) {
    invoke(
        router,
        "DescribeTransitGatewayMulticastDomains",
        &indexed("TransitGatewayMulticastDomainIds", &[domain_id]),
    )
    .await
}

/// The state that describe reports for one domain.
async fn described_state(case: &str, router: &MultiServiceRouter, domain_id: &str) -> String {
    let (status, body) = describe(router, domain_id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the describe of {domain_id} to answer HTTP 200, got {status} \
         with body {body}"
    );
    required(case, &body, "state")
}

/// Look again until the describe of `domain_id` reports `state`, or a generous deadline passes.
///
/// The CONDITION is what is waited for, never a span of the clock, so the suite cannot depend
/// on how fast the host applies a move the clock owes.
async fn poll_until_state(case: &str, router: &MultiServiceRouter, domain_id: &str, state: &str) {
    let deadline = tokio::time::Instant::now() + MOVE_DEADLINE;
    loop {
        let reported = described_state(case, router, domain_id).await;
        if reported == state {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "case {case:?}: {domain_id} must reach {state:?} once the move the clock owes it \
             falls due, last read {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// `count` distinct tags, for the row that asks for as many as EC2 documents per resource.
fn many_tags(count: usize) -> Vec<(String, String)> {
    (1..=count)
        .map(|nth| (format!("key-{nth}"), format!("value-{nth}")))
        .collect()
}

/// One (key, value) pair, as the table rows spell their tags.
fn tag(key: &str, value: &str) -> (String, String) {
    (key.to_string(), value.to_string())
}

/// Everything about the store this suite compares before and after a call: every multicast
/// domain it holds, which of them a delete has already been asked for, and the caller-supplied
/// bytes it has charged.
///
/// Deliberately NOT the state each domain is in: a `pending` domain is owed `available` and a
/// `deleting` one `deleted`, so a comparison of the raw state would turn a move the clock owed
/// anyway into a difference the call did not make. Whether a domain's deletion has been asked
/// for is what the delete decides, and that reading is the same in both of those states.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    /// Every stored domain id, in the store's own stable order.
    domains: Vec<String>,
    /// The ids of the domains a delete has been asked for.
    deleting: Vec<String>,
    /// The caller-supplied bytes the store has charged.
    stored_bytes: usize,
}

/// The store as it stands right now.
fn snapshot(engine: &engine::InMemoryEngine) -> Snapshot {
    let state = engine.state::<Ec2State>();
    let store = state.lock();
    Snapshot {
        domains: store
            .transit_gateway_multicast_domains
            .keys()
            .cloned()
            .collect(),
        deleting: store
            .transit_gateway_multicast_domains
            .iter()
            .filter(|(_, record)| {
                ec2::state::transit_gateway_multicast_domain_is_deleting(record)
            })
            .map(|(domain_id, _)| domain_id.clone())
            .collect(),
        stored_bytes: store.stored_bytes(),
    }
}

/// One delete, as a row of the success table.
struct Case {
    /// The case name every assertion of the row quotes.
    name: &'static str,
    /// The `Options` members the create named, with the value each asked for.
    options: Vec<(&'static str, &'static str)>,
    /// The tags the deleted domain was created with.
    tags: Vec<(String, String)>,
    /// How many other domains of the same gateway the store holds when the delete arrives.
    others: usize,
    /// Whether the row waits for the domain's own `available` move before deleting it, so one
    /// row deletes a domain in the transient state a create leaves it in and one a domain in
    /// service.
    wait_for_available: bool,
}

/// Deleting a multicast domain answers the stored domain in `deleting` — every other member as
/// the create recorded it — and the clock then moves that record to the terminal `deleted`,
/// while every other domain of the account is left exactly where it was.
#[tokio::test]
async fn a_delete_records_the_deletion_and_the_clock_finishes_it() {
    let deleting = domain_state("deleting");
    let deleted = domain_state("deleted");
    let available = domain_state("available");
    let pending = domain_state("pending");

    let cases = vec![
        Case {
            name: "no tags, no option named, deleted while still pending",
            options: Vec::new(),
            tags: Vec::new(),
            others: 0,
            wait_for_available: false,
        },
        Case {
            name: "one tag, one option named, deleted once available",
            options: vec![("Igmpv2Support", "enable")],
            tags: vec![tag("Name", "multicast")],
            others: 1,
            wait_for_available: true,
        },
        Case {
            name: "three tags including an empty value, every option named",
            options: vec![
                ("Igmpv2Support", "enable"),
                ("StaticSourcesSupport", "enable"),
                ("AutoAcceptSharedAssociations", "enable"),
            ],
            tags: vec![tag("Env", "prod"), tag("Tier", "edge"), tag("Owner", "")],
            others: 2,
            wait_for_available: true,
        },
        Case {
            name: "as many tags as EC2 documents per resource",
            options: Vec::new(),
            tags: many_tags(MAX_TAGS_PER_RESOURCE),
            others: 0,
            wait_for_available: false,
        },
    ];

    for case in cases {
        let Case {
            name,
            options,
            tags,
            others,
            wait_for_available,
        } = case;
        let (router, engine) = super::ec2_query::emulator();
        let transit_gateway_id = gateway_in_service(name, &router).await;

        // The other domains of the same gateway: the delete under test must leave each of them
        // exactly where it is, so they are part of what is compared afterwards.
        let mut untouched: Vec<String> = Vec::new();
        for _ in 0..others {
            let body = invoke_ok(
                name,
                &router,
                "CreateTransitGatewayMulticastDomain",
                &create_params(&transit_gateway_id, &[], &[]),
            )
            .await;
            untouched.push(required(name, &body, "transitGatewayMulticastDomainId"));
        }

        let body = invoke_ok(
            name,
            &router,
            "CreateTransitGatewayMulticastDomain",
            &create_params(&transit_gateway_id, &options, &tags),
        )
        .await;
        let created = reported(name, &body);
        assert_eq!(
            created.state, pending,
            "case {name:?}: a created domain must come up in the transient state of a create, \
             got {body}"
        );
        if wait_for_available {
            poll_until_state(name, &router, &created.domain_id, available).await;
        }

        let (status, body) = invoke(&router, ACTION, &domain_param(&created.domain_id)).await;
        assert_eq!(
            status, 200,
            "case {name:?}: expected HTTP 200 from {ACTION}, got {status} with body {body}"
        );
        // The answer is the domain the delete was asked for, as the store now holds it: the
        // state of a delete, and every other member exactly as the create recorded it.
        let answered = reported(name, &body);
        assert_eq!(
            answered,
            Reported {
                state: deleting.to_string(),
                ..created.clone()
            },
            "case {name:?}: expected the stored domain in {deleting:?}, got {body}"
        );
        assert_eq!(
            answered.tags,
            tags.clone(),
            "case {name:?}: expected the tags the deleted domain carried, got {body}"
        );

        // A read right after the delete corroborates what the delete answered: either the
        // domain is still reported in the state the delete put it into, or the move the clock
        // owed it has already fallen due and it is reported in the terminal one. Which of the
        // two it is depends on the clock, so the row asserts each alternative rather than the
        // timing.
        let straight_after = described_state(name, &router, &created.domain_id).await;
        assert!(
            straight_after == deleting || straight_after == deleted,
            "case {name:?}: a domain whose delete is under way must be reported in the state \
             of a delete or in the terminal one, got {straight_after:?}"
        );

        // A second delete of the same domain has nothing left to ask for, whichever of those
        // two states it is in: the domain was deleted, which is what the family's not-found
        // sentence says of it, and the store is not touched again.
        let before = snapshot(&engine);
        let (status, body) = invoke(&router, ACTION, &domain_param(&created.domain_id)).await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {name:?}: a repeated delete must be refused, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            INVALID_TRANSIT_GATEWAY_MULTICAST_DOMAIN_ID_NOT_FOUND,
            "case {name:?}: a repeated delete must answer the domain's own not-found code, got \
             {body}"
        );
        assert_eq!(
            error_message(&body),
            format!(
                "Transit Gateway Multicast Domain {domain_id} was deleted or does not exist.",
                domain_id = created.domain_id,
            ),
            "case {name:?}: expected the not-found refusal to name the domain, got {body}"
        );
        assert_eq!(
            snapshot(&engine),
            before,
            "case {name:?}: a refused delete must change nothing in the store"
        );

        // Every operation that ACTS on that domain refuses it too, so the deletion is not just
        // the answer of one call — while the describe, which REPORTS what the store holds,
        // keeps answering with it until the terminal state the clock owes it has landed.
        let (status, body) = invoke(
            &router,
            "AssociateTransitGatewayMulticastDomain",
            &{
                let mut params = domain_param(&created.domain_id);
                params.push(param(
                    "TransitGatewayAttachmentId",
                    "tgw-attach-0000000000000000a",
                ));
                params.extend(indexed("SubnetIds", &["subnet-0000000000000000a"]));
                params
            },
        )
        .await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {name:?}: the associate must refuse a deleted domain, got {status} with body \
             {body}"
        );
        assert_eq!(
            error_code(&body),
            INVALID_TRANSIT_GATEWAY_MULTICAST_DOMAIN_ID_NOT_FOUND,
            "case {name:?}: the associate must answer the domain's own not-found code, got \
             {body}"
        );

        // The terminal state lands without anybody asking again, and the record stays readable
        // in it: `deleted` is a state the modelled catalog publishes for a domain to be
        // REPORTED in.
        poll_until_state(name, &router, &created.domain_id, deleted).await;

        // Every other domain of the same gateway is untouched.
        for other in &untouched {
            let state = described_state(name, &router, other).await;
            assert!(
                state == pending || state == available,
                "case {name:?}: the other domain {other} must be left where it was, got \
                 {state:?}"
            );
        }
    }
}

/// A domain subnets are still associated with, an id that resolves to no domain of the account,
/// a value that is no multicast domain id at all, a request that leaves the id out and a dry
/// run are each refused with their own documented code — never with a 501 or an empty success —
/// and nothing in the store is changed.
#[tokio::test]
async fn a_delete_that_is_not_admissible_is_refused_and_deletes_nothing() {
    let case = "the refusals";
    let (router, engine) = super::ec2_query::emulator();
    let transit_gateway_id = gateway_in_service(case, &router).await;

    // A domain nothing is associated with, which the dry run names, and one holding two subnet
    // associations, seeded through the store's own writer because
    // `AssociateTransitGatewayMulticastDomain` needs an attachment and subnets of its own.
    let body = invoke_ok(
        case,
        &router,
        "CreateTransitGatewayMulticastDomain",
        &create_params(&transit_gateway_id, &[], &[tag("Name", "free")]),
    )
    .await;
    let free_domain = required(case, &body, "transitGatewayMulticastDomainId");
    let associated_domain = seed_associated_domain(&engine, &transit_gateway_id);

    let before = snapshot(&engine);

    // (case, the request's fields, the HTTP status and the code expected)
    type RefusalCase = (String, Vec<Param>, u16, &'static str);
    let mut cases: Vec<RefusalCase> = Vec::new();
    // One row per way a value can fail to be a multicast domain id of this kind: a hex suffix
    // of neither published length, a suffix that is not hex at all, the id of another resource
    // of the same family, and an id whose prefix merely starts like this one's.
    for id in [
        "tgw-mcast-domain-0123456789abcde",
        "tgw-mcast-domain-not-an-id",
        "tgw-0123456789abcdef0",
        "tgw-mcast-domainx-0123456789abcdef0",
    ] {
        cases.push((
            format!("a value that is not a multicast domain id: {id:?}"),
            domain_param(id),
            REFUSAL_STATUS,
            INVALID_TRANSIT_GATEWAY_MULTICAST_DOMAIN_ID_MALFORMED,
        ));
    }
    // One row per published id length that names no domain of the account.
    for id in ["tgw-mcast-domain-0123456789abcdef0", "tgw-mcast-domain-0000000f"] {
        cases.push((
            format!("a well-formed id no create ever minted: {id:?}"),
            domain_param(id),
            REFUSAL_STATUS,
            INVALID_TRANSIT_GATEWAY_MULTICAST_DOMAIN_ID_NOT_FOUND,
        ));
    }
    cases.push((
        "a domain subnets are still associated with".to_string(),
        domain_param(&associated_domain),
        REFUSAL_STATUS,
        INCORRECT_STATE,
    ));
    cases.push((
        "a request that names no multicast domain at all".to_string(),
        Vec::new(),
        REFUSAL_STATUS,
        MISSING_PARAMETER,
    ));
    cases.push((
        "a dry run of a delete that would have succeeded".to_string(),
        {
            let mut params = domain_param(&free_domain);
            params.push(param("DryRun", "true"));
            params
        },
        DRY_RUN_STATUS,
        DRY_RUN_OPERATION,
    ));

    for (name, request, expected_status, expected_code) in &cases {
        let (status, body) = invoke(&router, ACTION, request).await;
        assert_eq!(
            status, *expected_status,
            "case {name:?}: expected HTTP {expected_status}, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, *expected_code,
            "case {name:?}: expected the code {expected_code:?}, got {code:?} in {body}"
        );
    }

    // The three refusals that quote a value are worded by the one place this crate words each,
    // so the sentence names the resource and the value the REQUEST gave.
    let malformed = "tgw-mcast-domain-not-an-id";
    let (_, body) = invoke(&router, ACTION, &domain_param(malformed)).await;
    assert_eq!(
        error_message(&body),
        format!("Invalid id: \"{malformed}\""),
        "a malformed id must be named in the refusal, got {body}"
    );
    let unknown = "tgw-mcast-domain-0123456789abcdef0";
    let (_, body) = invoke(&router, ACTION, &domain_param(unknown)).await;
    assert_eq!(
        error_message(&body),
        format!("Transit Gateway Multicast Domain {unknown} was deleted or does not exist."),
        "an unknown id must be named in the refusal, got {body}"
    );
    let (_, body) = invoke(&router, ACTION, &domain_param(&associated_domain)).await;
    assert_eq!(
        error_message(&body),
        format!("{associated_domain} has associated subnets"),
        "a domain its associations hold must be named in the refusal, got {body}"
    );

    let after = snapshot(&engine);
    assert_eq!(
        after, before,
        "a refused delete must record no deletion and owe no move: expected {before:?}, got \
         {after:?}"
    );

    // The domain the dry run named is still there to be deleted, which is what makes the dry
    // run's refusal a report about permission rather than about the domain.
    let (status, body) = invoke(&router, ACTION, &domain_param(&free_domain)).await;
    assert_eq!(
        status, 200,
        "the domain a dry run named must still be deletable, got {status} with body {body}"
    );
    assert_eq!(
        element(&body, "state").as_deref(),
        Some(domain_state("deleting")),
        "expected the state of a delete, got {body}"
    );
    // The domain its associations hold is still held in the state it was in: a refused delete
    // changes nothing about it.
    assert_eq!(
        described_state(case, &router, &associated_domain).await,
        domain_state("available"),
        "a domain whose delete was refused must stay as it was"
    );
}

/// A multicast domain of `transit_gateway_id` holding two subnet associations, seeded through
/// the store's own writer, as its minted id.
fn seed_associated_domain(engine: &engine::InMemoryEngine, transit_gateway_id: &str) -> String {
    let associations = ["subnet-0000000000000000a", "subnet-0000000000000000b"]
        .into_iter()
        .map(|subnet_id| MulticastDomainAssociationRecord {
            transit_gateway_attachment_id: "tgw-attach-0000000000000000a".to_string(),
            resource_id: "vpc-0000000000000000a".to_string(),
            resource_type: TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_VPC.to_string(),
            resource_owner_id: engine::emulator_account_id().to_string(),
            subnet_id: subnet_id.to_string(),
            state: MULTICAST_ASSOCIATION_STATE_ASSOCIATED.to_string(),
            pending: None,
        })
        .collect();
    engine
        .state::<Ec2State>()
        .lock()
        .insert_transit_gateway_multicast_domain(TransitGatewayMulticastDomainRecord {
            // The store mints the id; what a writer puts here is replaced by it.
            transit_gateway_multicast_domain_id: String::new(),
            transit_gateway_id: transit_gateway_id.to_string(),
            transit_gateway_multicast_domain_arn: None,
            owner_id: engine::emulator_account_id().to_string(),
            options: None,
            state: domain_state("available").to_string(),
            creation_time: None,
            tags: None,
            associations,
            pending: None,
        })
        .expect("the store holds the seeded multicast domain")
}
