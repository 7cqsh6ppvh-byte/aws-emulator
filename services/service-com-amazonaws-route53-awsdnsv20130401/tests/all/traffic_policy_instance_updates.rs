// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage of `UpdateTrafficPolicyInstance`: the operation that
//! points an existing traffic policy instance at another version of a traffic
//! policy, at another `TTL`.
//!
//! The rules under test:
//!
//! 1. An update REPLACES the policy version and the `TTL` an instance answers
//!    for, leaving its IDENTITY — its `Id`, its hosted zone and its DNS name —
//!    exactly where the create put it, and answers with the instance it
//!    persisted; `GetTrafficPolicyInstance` reports the same instance
//!    afterwards. The table spans the record type, the policy version the
//!    instance moves to (a later version of the same policy, the version it
//!    already carried, and a version of ANOTHER policy of the same type), both
//!    published `TTL` bounds and the depth of the DNS name.
//! 2. The record sets the instance owns are replaced by the group the named
//!    policy version generates: the zone still holds exactly ONE record set at
//!    the instance's name and type, owned by that instance and cached for the
//!    `TTL` the UPDATE carried, and no record set anybody else owns is touched.
//! 3. The instance is `Creating` until those record sets are in place and
//!    `Applied` from then on — the transition the update owes, which the read is
//!    documented to confirm.
//! 4. A request naming an instance, a traffic policy or a policy VERSION the
//!    account does not hold is refused and persists nothing, and a policy
//!    version whose DNS type is not the one the instance answers for is the
//!    modelled `ConflictingTypes`.
//!
//! Every test drives the service through the real router, using the SAME
//! harness and the SAME request builders the create and read suites use, so
//! what is asserted is the HTTP/restXml behaviour a Route 53 client sees.

use std::time::{Duration, Instant};

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_route53_awsdnsv20130401::ops::types::R_R_TYPE_VALUES;
use service_com_amazonaws_route53_awsdnsv20130401::state::{
    TRAFFIC_POLICY_INSTANCE_APPLIED, TRAFFIC_POLICY_INSTANCE_CREATING,
};

use crate::hosted_zone_records::{
    call, change_batch_body, change_element, create_zone_ok, router, RecordRow, Reply,
};
use crate::traffic_policies::{create_policy, document_with_start_endpoint, policy_of};
use crate::traffic_policy_deletion::delete_policy;
use crate::traffic_policy_instances::{
    create_instance, get_instance, instance_count, instance_of, message_of, state_of, InstanceView,
};
use crate::traffic_policy_not_found_envelope::{
    assert_identity_only, assert_no_such_traffic_policy_version,
};
use crate::traffic_policy_versions::create_version;

/// The published bounds of `TTL` (`range 0..2147483647`,
/// smithy_query(query="shape",shape="TTL")).
const TTL_MIN: i64 = 0;
const TTL_MAX: i64 = 2_147_483_647;

/// The wire code of a traffic policy instance the account does not hold.
const NO_SUCH_INSTANCE: &str = "NoSuchTrafficPolicyInstance";

/// The fixed sentence an update whose policy version carries another DNS type is
/// refused with.
///
/// Spelled out here rather than read from the service, so a wording regression
/// fails this suite.
const CONFLICTING_TYPES_MESSAGE: &str =
    "You tried to update a traffic policy instance by using a traffic policy version that has \
     a different DNS type than the current type for the instance.";

/// How long a poll for the clock-owed `Creating` -> `Applied` transition keeps
/// looking, and how often it looks.
///
/// GENEROUS on purpose: the CONDITION is what the test waits for, never a span,
/// so a loaded host only polls more often. The deadline is here so a state that
/// never arrives fails instead of hanging.
const DEADLINE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(25);

// ---------------------------------------------------------------------------
// Request builders
// ---------------------------------------------------------------------------

/// Update a traffic policy instance.
///
/// `pub(crate)` so a sibling suite driving this operation sends the SAME request
/// rather than growing a second copy of it.
pub(crate) async fn update_instance(
    router: &MultiServiceRouter,
    id: &str,
    ttl: i64,
    policy_id: &str,
    policy_version: i32,
) -> Reply {
    call(
        router,
        "POST",
        &format!("/2013-04-01/trafficpolicyinstance/{id}"),
        &format!(
            "<UpdateTrafficPolicyInstanceRequest \
             xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\">\
             <TTL>{ttl}</TTL><TrafficPolicyId>{policy_id}</TrafficPolicyId>\
             <TrafficPolicyVersion>{policy_version}</TrafficPolicyVersion>\
             </UpdateTrafficPolicyInstanceRequest>"
        ),
    )
    .await
}

/// List a hosted zone's record sets.
async fn list_records(router: &MultiServiceRouter, zone_id: &str) -> Reply {
    call(
        router,
        "GET",
        &format!("/2013-04-01/hostedzone/{zone_id}/rrset"),
        "",
    )
    .await
}

/// Create a policy carrying `document` as its first version and return its id.
async fn policy_id_of(router: &MultiServiceRouter, name: &str, document: &str) -> String {
    let created = create_policy(router, name, document, None).await;
    assert_eq!(
        created.status, 201,
        "creating the policy {name:?}: expected 201, got {} with body {}",
        created.status, created.body
    );
    policy_of(&created, name).id
}

/// Add a further version carrying `document` to the policy `id` names, and
/// return the version number it was created as.
async fn add_version(router: &MultiServiceRouter, id: &str, document: &str) -> i32 {
    let added = create_version(router, id, document, None).await;
    assert_eq!(
        added.status, 201,
        "expected 201 from CreateTrafficPolicyVersion, got {} with body {}",
        added.status, added.body
    );
    added
        .first("TrafficPolicy/Version")
        .unwrap_or_else(|| panic!("the version create must report a Version; body {}", added.body))
        .parse()
        .expect("a reported TrafficPolicyVersion is a number")
}

/// Create an instance and return the instance the create answered with.
async fn create_instance_ok(
    router: &MultiServiceRouter,
    case: &str,
    zone_id: &str,
    name: &str,
    ttl: i64,
    policy_id: &str,
    policy_version: i32,
) -> InstanceView {
    let created = create_instance(router, zone_id, name, ttl, policy_id, policy_version).await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: expected 201 from CreateTrafficPolicyInstance, got {} with body {}",
        created.status, created.body
    );
    instance_of(&created, case)
}

/// The ids of the instances that own the record sets a listing reports, in
/// document order. A record set nobody generated carries none, so it is not in
/// this list at all.
fn owners(listed: &Reply) -> Vec<String> {
    listed
        .all("ResourceRecordSet/TrafficPolicyInstanceId")
        .into_iter()
        .map(str::to_string)
        .collect()
}

/// How many record sets a listing reports.
fn record_set_count(listed: &Reply) -> usize {
    listed.all("ResourceRecordSet/Name").len()
}

/// How many of the record sets a listing reports answer for `name` under
/// `rr_type`.
///
/// A record set's identity is the pair, not the name alone: a zone's own SOA and
/// NS records sit at the zone apex, which is a name a traffic policy instance
/// can be applied to as well. Every record set a listing reports carries both
/// elements, so the two lists line up position by position.
fn record_sets_at(listed: &Reply, name: &str, rr_type: &str) -> usize {
    let names = listed.all("ResourceRecordSet/Name");
    let types = listed.all("ResourceRecordSet/Type");
    assert_eq!(
        names.len(),
        types.len(),
        "every record set must report both a Name and a Type; body {}",
        listed.body
    );
    names
        .into_iter()
        .zip(types)
        .filter(|(reported_name, reported_type)| {
            *reported_name == name && *reported_type == rr_type
        })
        .count()
}

/// Look at one instance until it reports `Applied`, or the deadline passes.
async fn wait_until_applied(router: &MultiServiceRouter, case: &str, id: &str) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let read = get_instance(router, id).await;
        let state = state_of(&read, case);
        if state == TRAFFIC_POLICY_INSTANCE_APPLIED {
            assert!(
                message_of(&read).is_empty(),
                "case {case:?}: an instance that did not fail must carry no explanation, got {:?}",
                message_of(&read)
            );
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the updated instance {id} never reached \
             {TRAFFIC_POLICY_INSTANCE_APPLIED}; last state {state:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

// ---------------------------------------------------------------------------
// An update moves the instance, and it reads back
// ---------------------------------------------------------------------------

/// Which policy version a row's update points the instance at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// A version created on the policy the instance was created from.
    LaterVersionOfTheSamePolicy,
    /// The version the instance already carries: an update is not a change of
    /// version only.
    TheVersionItAlreadyCarries,
    /// The first version of ANOTHER policy of the same DNS type.
    AnotherPolicyOfTheSameType,
}

/// One row of the update table: the instance that is created, and the update
/// that is asked of it.
struct UpdateRow {
    case: &'static str,
    /// The `RRType` both policies this row uses name, which is the type the
    /// instance answers for throughout.
    rr_type: &'static str,
    /// A value of that type, for the documents this row's policies carry.
    value: &'static str,
    /// The `Name` as the create writes it.
    name: &'static str,
    /// The canonical form of that name, which every read must report.
    expect_name: &'static str,
    /// The `TTL` the create carried.
    created_ttl: i64,
    /// The `TTL` the update carries.
    updated_ttl: i64,
    target: Target,
}

#[tokio::test]
async fn an_update_moves_an_instance_to_the_policy_version_and_ttl_it_names() {
    let rows = [
        UpdateRow {
            case: "an A instance moved to a later version of its own policy",
            rr_type: "A",
            value: "192.0.2.1",
            name: "www.example.com",
            expect_name: "www.example.com.",
            created_ttl: 60,
            updated_ttl: 7_200,
            target: Target::LaterVersionOfTheSamePolicy,
        },
        UpdateRow {
            case: "an AAAA instance moved to another policy of the same type, TTL at the \
                   published minimum",
            rr_type: "AAAA",
            value: "2001:db8::1",
            name: "IPv6.Example.COM",
            expect_name: "ipv6.example.com.",
            created_ttl: 300,
            updated_ttl: TTL_MIN,
            target: Target::AnotherPolicyOfTheSameType,
        },
        UpdateRow {
            case: "a CNAME instance three labels deep, TTL at the published maximum",
            rr_type: "CNAME",
            value: "target.example.com",
            name: "a.b.c.example.com",
            expect_name: "a.b.c.example.com.",
            created_ttl: TTL_MIN,
            updated_ttl: TTL_MAX,
            target: Target::LaterVersionOfTheSamePolicy,
        },
        UpdateRow {
            case: "a TXT instance left on the version it already carries, at a new TTL",
            rr_type: "TXT",
            value: "v=spf1 -all",
            name: "example.com.",
            expect_name: "example.com.",
            created_ttl: TTL_MAX,
            updated_ttl: 1_800,
            target: Target::TheVersionItAlreadyCarries,
        },
    ];

    // Every record type the table spans is one the model's own `RRType` enum
    // names, so no row asserts a type a traffic policy instance could not carry.
    for row in &rows {
        assert!(
            R_R_TYPE_VALUES.contains(&row.rr_type),
            "case {:?}: {} is not a modelled RRType",
            row.case,
            row.rr_type
        );
        assert_ne!(
            row.created_ttl, row.updated_ttl,
            "case {:?}: the row must change the TTL, so what is asserted is the update's own \
             TTL rather than the create's",
            row.case
        );
    }

    for row in &rows {
        // A router, and so a store, per row: each row's zone then holds its own
        // instance alone, and the record sets the update rewrites are its own.
        let router = router();
        let zone = create_zone_ok(&router, "example.com", "instance-updates").await;

        let policy = policy_id_of(
            &router,
            "update-policy",
            &document_with_start_endpoint(row.rr_type, row.value),
        )
        .await;
        let later = add_version(
            &router,
            &policy,
            &document_with_start_endpoint(row.rr_type, row.value),
        )
        .await;
        let other = policy_id_of(
            &router,
            "update-policy-other",
            &document_with_start_endpoint(row.rr_type, row.value),
        )
        .await;

        let created = create_instance_ok(
            &router,
            row.case,
            &zone,
            row.name,
            row.created_ttl,
            &policy,
            1,
        )
        .await;
        let listed_before = list_records(&router, &zone).await;
        let count_before = record_set_count(&listed_before);

        let (target_policy, target_version) = match row.target {
            Target::LaterVersionOfTheSamePolicy => (policy.clone(), later),
            Target::TheVersionItAlreadyCarries => (policy.clone(), 1),
            Target::AnotherPolicyOfTheSameType => (other.clone(), 1),
        };

        let updated = update_instance(
            &router,
            &created.id,
            row.updated_ttl,
            &target_policy,
            target_version,
        )
        .await;
        assert_eq!(
            updated.status, 200,
            "case {:?}: expected 200 from UpdateTrafficPolicyInstance, got {} with body {}",
            row.case, updated.status, updated.body
        );

        // The instance the update answers with: the version and the TTL it
        // named, over the identity the create minted.
        let expected = InstanceView {
            id: created.id.clone(),
            hosted_zone_id: zone.clone(),
            name: row.expect_name.to_string(),
            ttl: row.updated_ttl.to_string(),
            traffic_policy_id: target_policy.clone(),
            traffic_policy_version: target_version.to_string(),
            traffic_policy_type: row.rr_type.to_string(),
        };
        let answered = instance_of(&updated, row.case);
        assert_eq!(
            answered, expected,
            "case {:?}: UpdateTrafficPolicyInstance must answer with the instance it \
             persisted, got {answered:?}; body {}",
            row.case, updated.body
        );
        assert_eq!(
            state_of(&updated, row.case),
            TRAFFIC_POLICY_INSTANCE_CREATING,
            "case {:?}: an update must answer with the record sets still being created; body {}",
            row.case,
            updated.body
        );
        assert!(
            message_of(&updated).is_empty(),
            "case {:?}: an instance that did not fail must carry no explanation, got {:?}",
            row.case,
            message_of(&updated)
        );

        // Round trip: the read reports the very same instance.
        let read = get_instance(&router, &created.id).await;
        assert_eq!(
            read.status, 200,
            "case {:?}: expected 200 from GetTrafficPolicyInstance, got {} with body {}",
            row.case, read.status, read.body
        );
        assert_eq!(
            instance_of(&read, row.case),
            expected,
            "case {:?}: the read must report the instance the update persisted; body {}",
            row.case,
            read.body
        );

        // The record sets: one group replaced by another, so the zone still
        // holds exactly one record set at the instance's name, owned by the
        // instance and cached for the TTL the UPDATE carried.
        let listed = list_records(&router, &zone).await;
        assert_eq!(
            listed.status, 200,
            "case {:?}: expected 200 from ListResourceRecordSets, got {} with body {}",
            row.case, listed.status, listed.body
        );
        assert_eq!(
            record_set_count(&listed),
            count_before,
            "case {:?}: an update must replace the instance's record sets rather than add to \
             them; body {}",
            row.case,
            listed.body
        );
        assert_eq!(
            owners(&listed),
            vec![created.id.clone()],
            "case {:?}: exactly one record set must be owned by the updated instance; body {}",
            row.case,
            listed.body
        );
        assert_eq!(
            record_sets_at(&listed, row.expect_name, row.rr_type),
            1,
            "case {:?}: the zone must hold one record set at {:?} of type {}; body {}",
            row.case,
            row.expect_name,
            row.rr_type,
            listed.body
        );
        let updated_ttl = row.updated_ttl.to_string();
        let created_ttl = row.created_ttl.to_string();
        let ttls = listed.all("ResourceRecordSet/TTL");
        assert!(
            ttls.contains(&updated_ttl.as_str()),
            "case {:?}: the regenerated record set must be cached for the update's TTL \
             {updated_ttl:?}, got {ttls:?}; body {}",
            row.case,
            listed.body
        );
        assert!(
            !ttls.contains(&created_ttl.as_str()),
            "case {:?}: the record set cached for the create's TTL {created_ttl:?} must be \
             gone, got {ttls:?}; body {}",
            row.case,
            listed.body
        );
        assert!(
            listed
                .all("ResourceRecordSet/Type")
                .contains(&row.rr_type),
            "case {:?}: expected a record set of type {}; body {}",
            row.case,
            row.rr_type,
            listed.body
        );

        // The transition the update owes comes due by itself, and the update
        // created no second instance.
        wait_until_applied(&router, row.case, &created.id).await;
        assert_eq!(
            instance_count(&router).await,
            "1",
            "case {:?}: an update must not change how many instances the account holds",
            row.case
        );
    }
}

// ---------------------------------------------------------------------------
// Only the instance's own record sets are replaced
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_update_replaces_only_the_record_sets_the_instance_owns() {
    // The old group is found by the OWNERSHIP the create recorded, so a record
    // set another instance owns, and one a change batch wrote — at another name
    // and at the SAME name under another type — are all left where they are.
    let router = router();
    let zone = create_zone_ok(&router, "example.com", "instance-update-neighbours").await;

    let a_policy = policy_id_of(
        &router,
        "neighbour-a",
        &document_with_start_endpoint("A", "192.0.2.1"),
    )
    .await;
    let a_later = add_version(
        &router,
        &a_policy,
        &document_with_start_endpoint("A", "192.0.2.2"),
    )
    .await;
    let b_policy = policy_id_of(
        &router,
        "neighbour-b",
        &document_with_start_endpoint("AAAA", "2001:db8::1"),
    )
    .await;

    let updated_instance = create_instance_ok(
        &router,
        "the updated instance",
        &zone,
        "www.example.com",
        60,
        &a_policy,
        1,
    )
    .await;
    let neighbour = create_instance_ok(
        &router,
        "the neighbouring instance",
        &zone,
        "shop.example.com",
        300,
        &b_policy,
        1,
    )
    .await;

    // Record sets nobody generated: one at another name, and one at the updated
    // instance's OWN name under another type, which is a different record set
    // identity and so another writer's to keep.
    let written = [
        RecordRow {
            name: "mail.example.com",
            rr_type: "A",
            ttl: 1_200,
            values: &["192.0.2.9"],
        },
        RecordRow {
            name: "www.example.com",
            rr_type: "TXT",
            ttl: 1_500,
            values: &["\"kept\""],
        },
    ];
    let changes: String = written
        .iter()
        .map(|row| change_element("CREATE", row))
        .collect();
    let batch = call(
        &router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone}/rrset"),
        &change_batch_body(&changes, None),
    )
    .await;
    assert_eq!(
        batch.status, 200,
        "expected 200 from ChangeResourceRecordSets, got {} with body {}",
        batch.status, batch.body
    );

    let before = list_records(&router, &zone).await;
    let count_before = record_set_count(&before);

    let reply = update_instance(&router, &updated_instance.id, 7_200, &a_policy, a_later).await;
    assert_eq!(
        reply.status, 200,
        "expected 200 from UpdateTrafficPolicyInstance, got {} with body {}",
        reply.status, reply.body
    );

    let listed = list_records(&router, &zone).await;
    assert_eq!(
        record_set_count(&listed),
        count_before,
        "an update must neither add nor drop a record set; body {}",
        listed.body
    );
    // Each instance still owns exactly one record set, and the ids are the ones
    // the two creates minted.
    let mut owned = owners(&listed);
    owned.sort();
    let mut expected_owners = vec![updated_instance.id.clone(), neighbour.id.clone()];
    expected_owners.sort();
    assert_eq!(
        owned, expected_owners,
        "every instance must still own exactly its own record set; body {}",
        listed.body
    );

    let ttls = listed.all("ResourceRecordSet/TTL");
    for (case, ttl, present) in [
        ("the updated instance's new TTL", "7200", true),
        ("the updated instance's former TTL", "60", false),
        ("the neighbouring instance's TTL", "300", true),
        ("the record set a change batch wrote", "1200", true),
        ("the record set at the same name under another type", "1500", true),
    ] {
        assert_eq!(
            ttls.contains(&ttl),
            present,
            "case {case:?}: expected the TTL {ttl:?} to be {}present, got {ttls:?}; body {}",
            if present { "" } else { "ab" },
            listed.body
        );
    }

    // The neighbouring instance itself is untouched by the update.
    let read = get_instance(&router, &neighbour.id).await;
    assert_eq!(
        instance_of(&read, "the neighbouring instance"),
        neighbour,
        "an update must leave every other instance exactly as it was; body {}",
        read.body
    );
}

// ---------------------------------------------------------------------------
// Refusals
// ---------------------------------------------------------------------------

/// How a refused row's body is asserted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    /// HTTP 404 reporting the error's identity alone, under `code`.
    IdentityOnly(&'static str),
    /// HTTP 404 `NoSuchTrafficPolicy` carrying the fixed version sentence.
    VersionSentence,
    /// A refusal of the request before the handler: the status and the code,
    /// with a message of its own.
    BeforeTheHandler(u16, &'static str),
}

/// One refused update: what the request names, and the refusal it must answer.
struct RefusalRow {
    case: &'static str,
    /// `None` addresses the instance the test created.
    id: Option<&'static str>,
    /// `None` names the policy the instance was created from.
    policy: Option<&'static str>,
    version: i32,
    ttl: i64,
    refusal: Refusal,
}

#[tokio::test]
async fn an_update_naming_something_the_account_does_not_hold_is_refused() {
    let router = router();
    let zone = create_zone_ok(&router, "example.com", "instance-update-refusals").await;
    let policy = policy_id_of(
        &router,
        "update-refusal-policy",
        &document_with_start_endpoint("A", "192.0.2.1"),
    )
    .await;
    let held = create_instance_ok(
        &router,
        "the held instance",
        &zone,
        "www.example.com",
        60,
        &policy,
        1,
    )
    .await;

    let rows = [
        RefusalRow {
            case: "an unminted instance id of the minted form",
            id: Some("00000000-0000-0000-0000-000000000000"),
            policy: None,
            version: 1,
            ttl: 120,
            refusal: Refusal::IdentityOnly(NO_SUCH_INSTANCE),
        },
        RefusalRow {
            case: "an instance id of no recognised form",
            id: Some("not-an-instance"),
            policy: None,
            version: 1,
            ttl: 120,
            refusal: Refusal::IdentityOnly(NO_SUCH_INSTANCE),
        },
        RefusalRow {
            case: "the shortest instance id the model admits",
            id: Some("x"),
            policy: None,
            version: 1,
            ttl: 120,
            refusal: Refusal::IdentityOnly(NO_SUCH_INSTANCE),
        },
        RefusalRow {
            case: "a traffic policy id that names no policy",
            id: None,
            policy: Some("00000000-0000-0000-0000-000000000000"),
            version: 1,
            ttl: 120,
            refusal: Refusal::IdentityOnly("NoSuchTrafficPolicy"),
        },
        RefusalRow {
            case: "a traffic policy id of no recognised form",
            id: None,
            policy: Some("not-a-policy"),
            version: 1,
            ttl: 120,
            refusal: Refusal::IdentityOnly("NoSuchTrafficPolicy"),
        },
        RefusalRow {
            case: "the version after the only one the policy holds",
            id: None,
            policy: None,
            version: 2,
            ttl: 120,
            refusal: Refusal::VersionSentence,
        },
        RefusalRow {
            case: "the published maximum version, which the policy never reached",
            id: None,
            policy: None,
            version: 1_000,
            ttl: 120,
            refusal: Refusal::VersionSentence,
        },
        RefusalRow {
            case: "a TTL one past the published maximum",
            id: None,
            policy: None,
            version: 1,
            ttl: TTL_MAX + 1,
            refusal: Refusal::BeforeTheHandler(400, "InvalidInput"),
        },
    ];

    for row in &rows {
        let reply = update_instance(
            &router,
            row.id.unwrap_or(&held.id),
            row.ttl,
            row.policy.unwrap_or(&policy),
            row.version,
        )
        .await;
        match row.refusal {
            Refusal::IdentityOnly(code) => assert_identity_only(&reply, row.case, code),
            Refusal::VersionSentence => assert_no_such_traffic_policy_version(&reply, row.case),
            Refusal::BeforeTheHandler(status, code) => {
                assert_eq!(
                    reply.status, status,
                    "case {:?}: expected HTTP {status}, got {} with body {}",
                    row.case, reply.status, reply.body
                );
                assert_eq!(
                    reply.error_code(),
                    code,
                    "case {:?}: expected the code {code:?}; body {}",
                    row.case,
                    reply.body
                );
                assert!(
                    reply
                        .first("Error/Message")
                        .is_some_and(|message| !message.is_empty()),
                    "case {:?}: the refusal must say why; body {}",
                    row.case,
                    reply.body
                );
            }
        }

        // Every one of them persisted nothing: the instance still answers for
        // the version and the TTL the create gave it.
        let read = get_instance(&router, &held.id).await;
        assert_eq!(
            instance_of(&read, row.case),
            held,
            "case {:?}: a refused update must leave the instance exactly as it was; body {}",
            row.case,
            read.body
        );
    }

    // And so did the record set it owns.
    let listed = list_records(&router, &zone).await;
    assert_eq!(
        owners(&listed),
        vec![held.id.clone()],
        "a refused update must leave the instance's record set where it is; body {}",
        listed.body
    );
    assert!(
        listed.all("ResourceRecordSet/TTL").contains(&"60"),
        "a refused update must leave the record set cached for the create's TTL; body {}",
        listed.body
    );
}

#[tokio::test]
async fn a_version_a_delete_flagged_is_refused_as_a_version_the_policy_does_not_hold() {
    // A version a delete has flagged is not one the account holds either, so an
    // update onto it is the same refusal as a version the policy never reached.
    let router = router();
    let zone = create_zone_ok(&router, "example.com", "instance-update-deleted-version").await;
    let policy = policy_id_of(
        &router,
        "update-deleted-version",
        &document_with_start_endpoint("A", "192.0.2.1"),
    )
    .await;
    let second = add_version(
        &router,
        &policy,
        &document_with_start_endpoint("A", "192.0.2.2"),
    )
    .await;
    let held = create_instance_ok(
        &router,
        "the held instance",
        &zone,
        "www.example.com",
        60,
        &policy,
        1,
    )
    .await;

    let deleted = delete_policy(&router, &policy, &second.to_string()).await;
    assert_eq!(
        deleted.status, 200,
        "the version must delete so an update onto it names no version, got {} with body {}",
        deleted.status, deleted.body
    );

    let reply = update_instance(&router, &held.id, 120, &policy, second).await;
    assert_no_such_traffic_policy_version(&reply, "a version a delete flagged");

    let read = get_instance(&router, &held.id).await;
    assert_eq!(
        instance_of(&read, "a version a delete flagged"),
        held,
        "a refused update must leave the instance exactly as it was; body {}",
        read.body
    );
}

// ---------------------------------------------------------------------------
// A policy version of another DNS type
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_policy_version_of_another_dns_type_is_refused_as_conflicting_types() {
    // An instance's record sets are identified by the name AND the type they
    // answer for, so a policy version of another type does not describe them.
    // The rows span the pair of types, in both directions, so what is asserted
    // is the mismatch rather than one pair of types.
    let rows = [
        ("an A instance pointed at an AAAA policy", "A", "192.0.2.1", "AAAA", "2001:db8::1"),
        ("an AAAA instance pointed at an A policy", "AAAA", "2001:db8::1", "A", "192.0.2.1"),
        ("an A instance pointed at a CNAME policy", "A", "192.0.2.1", "CNAME", "to.example.com"),
        ("a TXT instance pointed at an A policy", "TXT", "v=spf1 -all", "A", "192.0.2.1"),
    ];

    for (index, (case, held_type, held_value, other_type, other_value)) in rows.iter().enumerate() {
        let router = router();
        let zone = create_zone_ok(&router, "example.com", "instance-update-types").await;
        let held_policy = policy_id_of(
            &router,
            &format!("conflicting-held-{index}"),
            &document_with_start_endpoint(held_type, held_value),
        )
        .await;
        let other_policy = policy_id_of(
            &router,
            &format!("conflicting-other-{index}"),
            &document_with_start_endpoint(other_type, other_value),
        )
        .await;
        let held = create_instance_ok(
            &router, case, &zone, "www.example.com", 60, &held_policy, 1,
        )
        .await;

        let reply = update_instance(&router, &held.id, 120, &other_policy, 1).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: expected HTTP 400 from a type mismatch, got {} with body {}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.error_code(),
            "ConflictingTypes",
            "case {case:?}: expected the code \"ConflictingTypes\"; body {}",
            reply.body
        );
        assert_eq!(
            reply.first("Error/Message"),
            Some(CONFLICTING_TYPES_MESSAGE),
            "case {case:?}: expected the message {CONFLICTING_TYPES_MESSAGE:?}, got {:?}; body {}",
            reply.first("Error/Message"),
            reply.body
        );

        // The refusal left the instance, and the record set it owns, alone.
        let read = get_instance(&router, &held.id).await;
        assert_eq!(
            instance_of(&read, case),
            held,
            "case {case:?}: a refused update must leave the instance exactly as it was; body {}",
            read.body
        );
        let listed = list_records(&router, &zone).await;
        assert_eq!(
            owners(&listed),
            vec![held.id.clone()],
            "case {case:?}: the instance must still own its record set; body {}",
            listed.body
        );
        assert!(
            listed.all("ResourceRecordSet/Type").contains(held_type),
            "case {case:?}: the record set must still be of the instance's own type {held_type}; \
             body {}",
            listed.body
        );
        assert!(
            listed.all("ResourceRecordSet/TTL").contains(&"60"),
            "case {case:?}: the record set must still be cached for the create's TTL; body {}",
            listed.body
        );
    }
}
