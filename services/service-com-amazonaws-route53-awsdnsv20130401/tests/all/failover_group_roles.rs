// SPDX-License-Identifier: CC0-1.0

//! A failover group holds at most ONE record set per role.
//!
//! `ResourceRecordSet$Failover` is about exactly that pairing: "To configure
//! failover, you add the `Failover` element to two resource record sets. For one
//! resource record set, you specify `PRIMARY` as the value for `Failover`; for
//! the other resource record set, you specify `SECONDARY`" — and the modelled
//! `ResourceRecordSetFailover`
//! (`smithy_query(query="shape",shape="ResourceRecordSetFailover")`) holds those
//! two values and no others. The role is what the precedence between two members
//! is read from, so a second member in a role the group already holds would
//! leave its answer undefined: one group answers from one record set per role.
//!
//! `ChangeResourceRecordSets` therefore refuses a change that would leave a
//! group with two members in one role — "Route 53 validates the changes in the
//! request and then either makes all or none of the changes in the change batch
//! request" — with `InvalidChangeBatch` (HTTP 400), naming the record set that
//! takes the role, and the zone is left exactly as it was. The rule is judged
//! against the state the batch would LEAVE, so a batch that MOVES a role from
//! one member to another is applied whatever order its changes are written in.
//!
//! Every test drives the service through the real router with the harness
//! `hosted_zone_records` owns, and writes its changes with the builder
//! `record_set_validation` owns, so what is asserted is the HTTP/restXml
//! behaviour a Route 53 client sees.

use smithy_server_runtime::MultiServiceRouter;

use crate::hosted_zone_records::{create_zone_ok, router, Reply};
use crate::record_name_canonical_form::count_named;
use crate::record_set_validation::{change, list, message, submit, Rrset};

/// The refusal a record set taking a role its group already holds answers with.
///
/// The variable parts are the three members that identify the refused record set
/// — its name in the canonical form a response reports it in, its type and its
/// `SetIdentifier` — and the role it asked for; everything else is the service's
/// own fixed wording, the doubled spaces and the comma closing the list of
/// problems included.
fn role_taken(name: &str, rr_type: &str, set_identifier: &str, role: &str) -> String {
    format!(
        "[RRSet with DNS name {name}, type {rr_type}, SetIdentifier {set_identifier}, and \
         marked  as  {role} cannot be created because a failover RRSet with the same name and \
         type has already been marked as {},]",
        role.to_lowercase()
    )
}

/// Assert one refused batch: the status, the error code and the whole message.
fn assert_refusal(case: &str, reply: &Reply, expected: &str) {
    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected 400, got {} with body {}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_code(),
        "InvalidChangeBatch",
        "case {case:?}: expected InvalidChangeBatch, got {}",
        reply.body
    );
    let actual = message(reply);
    assert_eq!(
        actual, expected,
        "case {case:?}: expected the refusal {expected:?}, got {actual:?}"
    );
}

/// Assert one applied batch.
fn assert_applied(case: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected the batch to be applied, got {} with body {}",
        reply.status, reply.body
    );
}

/// A hosted zone of one case's own, and the name the case's failover group
/// answers for.
///
/// One zone per case, so the zone holds nothing but its own delegation records
/// beside that group: the roles and identifiers the listing reports are then the
/// group's own, read straight back out of the service.
async fn case_zone(router: &MultiServiceRouter, suite: &str, index: usize) -> (String, String) {
    let zone = format!("{suite}{index}.example.com");
    let zone_id = create_zone_ok(router, &zone, &format!("ref-{suite}-{index}")).await;
    (zone_id, format!("failover.{zone}"))
}

/// One member of a failover group: the role it answers in, told from its
/// siblings by its identifier.
fn member(name: &str, identifier: &str, role: &str, rr_type: &str, value: &str) -> Rrset {
    Rrset::new(name, rr_type)
        .set_identifier(identifier)
        .routing(&format!("<Failover>{role}</Failover>"))
        .ttl(60)
        .values(&[value])
}

/// The text of one element of every record set the zone lists, in the order the
/// listing reports them — the group's own, since nothing but the zone's
/// delegation records stands beside it and those carry neither member.
async fn listed(router: &MultiServiceRouter, zone_id: &str, element: &str) -> Vec<String> {
    list(router, zone_id)
        .await
        .all(&format!("ResourceRecordSet/{element}"))
        .iter()
        .map(|text| (*text).to_string())
        .collect()
}

// ---------------------------------------------------------------------------
// 1. One record set per role, over the types and roles the rule spans
// ---------------------------------------------------------------------------

/// One failover group, by the role its seeded member holds and the record type
/// the group is served from.
struct RoleCase {
    label: &'static str,
    /// From the value set `ResourceRecordSet$Type` publishes for "weighted,
    /// latency, geolocation, and failover resource record sets".
    rr_type: &'static str,
    /// A record data value that suits `rr_type`, since a value is parsed against
    /// the syntax of the type it was submitted for.
    value: &'static str,
    /// The role the group's first member holds, and the one a second member is
    /// refused for taking.
    held: &'static str,
    /// The other of the two modelled roles, which a sibling IS free to take.
    free: &'static str,
}

/// The rows span what the rule generalises over: the ROLE already held (both
/// values of the modelled `ResourceRecordSetFailover`, so neither direction is
/// privileged) and the record TYPE the group is served from, taken from the
/// value set `ResourceRecordSet$Type` publishes for failover record sets
/// (`smithy_query(query="doc",shape="ResourceRecordSet",member="Type")`).
const ROLE_CASES: &[RoleCase] = &[
    RoleCase {
        label: "an A group holding its primary",
        rr_type: "A",
        value: "192.0.2.60",
        held: "PRIMARY",
        free: "SECONDARY",
    },
    RoleCase {
        label: "an A group holding its secondary",
        rr_type: "A",
        value: "192.0.2.61",
        held: "SECONDARY",
        free: "PRIMARY",
    },
    RoleCase {
        label: "an AAAA group holding its primary",
        rr_type: "AAAA",
        value: "2001:db8::1",
        held: "PRIMARY",
        free: "SECONDARY",
    },
    RoleCase {
        label: "a CNAME group holding its secondary",
        rr_type: "CNAME",
        value: "target.example.net.",
        held: "SECONDARY",
        free: "PRIMARY",
    },
    RoleCase {
        label: "an MX group holding its primary",
        rr_type: "MX",
        value: "10 mail.example.net.",
        held: "PRIMARY",
        free: "SECONDARY",
    },
    RoleCase {
        label: "a TXT group holding its secondary",
        rr_type: "TXT",
        value: "\"owned\"",
        held: "SECONDARY",
        free: "PRIMARY",
    },
];

#[tokio::test]
async fn a_failover_group_holds_at_most_one_record_set_per_role() {
    // The rule: a failover group answers from one record set per role, so a
    // change that would leave two members in one role is refused with
    // `InvalidChangeBatch` naming the record set that takes it, and nothing of
    // the batch lands. Each row drives the refusal as a CREATE and as an UPSERT,
    // then the two controls that say what was refused is the ROLE and not the
    // group: rewriting the member that holds the role is accepted, and a sibling
    // taking the OTHER role joins — after which that role is held too, so a
    // further member of it is refused in its turn.
    let router = router();

    for (index, case) in ROLE_CASES.iter().enumerate() {
        let label = case.label;
        let (zone_id, name) = case_zone(&router, "roles", index).await;
        let canonical = format!("{name}.");
        let held = member(&name, "held", case.held, case.rr_type, case.value);
        assert_applied(
            &format!("{label}: seeding the group"),
            &submit(&router, &zone_id, &change("CREATE", &held)).await,
        );
        assert_eq!(
            listed(&router, &zone_id, "Failover").await,
            vec![case.held.to_string()],
            "case {label:?}: the seeded member must be listed in the role it was written in"
        );

        let taking = member(&name, "taking", case.held, case.rr_type, case.value);
        let expected = role_taken(&canonical, case.rr_type, "taking", case.held);
        for action in ["CREATE", "UPSERT"] {
            let case = format!("{label} ({action})");
            let refused = submit(&router, &zone_id, &change(action, &taking)).await;
            assert_refusal(&case, &refused, &expected);
            // The problem is reported ONCE: the bracketed flat message asserted
            // above is the whole report, with no `messages` entries beside it.
            let entries = refused.all("messages/member");
            assert!(
                entries.is_empty(),
                "case {case:?}: expected no `messages` entries, got {entries:?}"
            );
            assert_eq!(
                count_named(&router, &zone_id, &canonical).await,
                1,
                "case {case:?}: a refused batch must leave the group with its one member"
            );
        }

        // The member HOLDING the role is no second member of it: rewriting it is
        // accepted, and the group still answers from one record set per role.
        assert_applied(
            &format!("{label}: rewriting the member that holds the role"),
            &submit(&router, &zone_id, &change("UPSERT", &held)).await,
        );
        assert_eq!(
            count_named(&router, &zone_id, &canonical).await,
            1,
            "case {label:?}: rewriting the holder must leave the group with its one member"
        );

        // The control: a sibling in the OTHER role joins the group.
        let joining = member(&name, "joining", case.free, case.rr_type, case.value);
        assert_applied(
            &format!("{label}: the other role joining"),
            &submit(&router, &zone_id, &change("CREATE", &joining)).await,
        );
        assert_eq!(
            listed(&router, &zone_id, "SetIdentifier").await,
            vec!["held".to_string(), "joining".to_string()],
            "case {label:?}: both members must be listed"
        );

        // And now that both roles are held, a third member of either is refused
        // in the same wording — the rule is about the role, whichever it is.
        let third = member(&name, "third", case.free, case.rr_type, case.value);
        assert_refusal(
            &format!("{label}: a third member in the role that just joined"),
            &submit(&router, &zone_id, &change("CREATE", &third)).await,
            &role_taken(&canonical, case.rr_type, "third", case.free),
        );
        assert_eq!(
            count_named(&router, &zone_id, &canonical).await,
            2,
            "case {label:?}: the refused third member must not join the pair"
        );
    }
}

// ---------------------------------------------------------------------------
// 2. The rule is judged over the state the batch would leave
// ---------------------------------------------------------------------------

/// The role the cases below move, and the type and value their groups carry: the
/// rule is about the role, so one of each is enough once the table above has
/// spanned both roles and the types.
const ROLE: &str = "PRIMARY";
const OTHER_ROLE: &str = "SECONDARY";
const RR_TYPE: &str = "A";
const VALUE: &str = "192.0.2.62";

#[tokio::test]
async fn a_failover_role_moves_between_members_within_one_batch() {
    // The rule, judged over the state the batch would LEAVE: a batch that takes
    // the role off one member and gives it to another leaves one member in it,
    // so it is applied — whatever order its changes are written in, and whether
    // it moves the role by deleting the holder or by swapping the roles of two
    // members.
    let router = router();

    // (case, whether the change that TAKES the role is written first)
    let orders = [
        ("the holder deleted before the new member is created", false),
        ("the new member created before the holder is deleted", true),
    ];
    for (index, (case, taking_first)) in orders.iter().enumerate() {
        let (zone_id, name) = case_zone(&router, "moved", index).await;
        let held = member(&name, "held", ROLE, RR_TYPE, VALUE);
        assert_applied(
            &format!("{case}: seeding the group"),
            &submit(&router, &zone_id, &change("CREATE", &held)).await,
        );

        let taking = member(&name, "taking", ROLE, RR_TYPE, VALUE);
        let withdraw = change("DELETE", &held);
        let take = change("CREATE", &taking);
        let batch = if *taking_first {
            format!("{take}{withdraw}")
        } else {
            format!("{withdraw}{take}")
        };
        assert_applied(case, &submit(&router, &zone_id, &batch).await);
        assert_eq!(
            listed(&router, &zone_id, "SetIdentifier").await,
            vec!["taking".to_string()],
            "case {case:?}: the role must have moved to the member that took it"
        );
        assert_eq!(
            listed(&router, &zone_id, "Failover").await,
            vec![ROLE.to_string()],
            "case {case:?}: the group must still answer from one member in the role"
        );
    }

    // The two members of a pair SWAP their roles in one batch: each role is
    // still held by one member, so the batch is applied.
    let (zone_id, name) = case_zone(&router, "swapped", 0).await;
    let first = member(&name, "first", ROLE, RR_TYPE, VALUE);
    let second = member(&name, "second", OTHER_ROLE, RR_TYPE, VALUE);
    assert_applied(
        "swapping: seeding the pair",
        &submit(
            &router,
            &zone_id,
            &format!("{}{}", change("CREATE", &first), change("CREATE", &second)),
        )
        .await,
    );
    let swapped = format!(
        "{}{}",
        change(
            "UPSERT",
            &member(&name, "first", OTHER_ROLE, RR_TYPE, VALUE)
        ),
        change("UPSERT", &member(&name, "second", ROLE, RR_TYPE, VALUE)),
    );
    assert_applied("swapping the roles of a pair", &submit(&router, &zone_id, &swapped).await);
    assert_eq!(
        listed(&router, &zone_id, "Failover").await,
        vec![OTHER_ROLE.to_string(), ROLE.to_string()],
        "the pair's roles must have swapped, read back in SetIdentifier order"
    );
}

#[tokio::test]
async fn two_members_of_one_role_in_one_batch_refuse_the_whole_batch() {
    // The rule, judged over the state the batch would LEAVE: a batch whose own
    // changes would leave two members in one role is refused whatever order it
    // writes them in, and — a change batch being transactional — neither member
    // lands. The refusal names the record set that TAKES the role, which is the
    // later of the two in the group's own order rather than the later of the two
    // in the request.
    let router = router();
    let (zone_id, name) = case_zone(&router, "together", 0).await;
    let canonical = format!("{name}.");
    let alpha = change("CREATE", &member(&name, "alpha", ROLE, RR_TYPE, VALUE));
    let beta = change("CREATE", &member(&name, "beta", ROLE, RR_TYPE, VALUE));
    let expected = role_taken(&canonical, RR_TYPE, "beta", ROLE);
    for (case, batch) in [
        ("two members of one role, in group order", format!("{alpha}{beta}")),
        (
            "two members of one role, in the reverse order",
            format!("{beta}{alpha}"),
        ),
    ] {
        assert_refusal(case, &submit(&router, &zone_id, &batch).await, &expected);
        assert_eq!(
            count_named(&router, &zone_id, &canonical).await,
            0,
            "case {case:?}: a refused batch must land neither member"
        );
    }

    // An UPSERT that moves one member of a pair INTO the role its sibling holds
    // leaves two members in it, so it is refused and the pair keeps its roles.
    let (zone_id, name) = case_zone(&router, "taken", 0).await;
    let canonical = format!("{name}.");
    let primary = member(&name, "first", ROLE, RR_TYPE, VALUE);
    let secondary = member(&name, "second", OTHER_ROLE, RR_TYPE, VALUE);
    assert_applied(
        "taking: seeding the pair",
        &submit(
            &router,
            &zone_id,
            &format!(
                "{}{}",
                change("CREATE", &primary),
                change("CREATE", &secondary)
            ),
        )
        .await,
    );
    let case = "an existing member moved into the role its sibling holds";
    assert_refusal(
        case,
        &submit(
            &router,
            &zone_id,
            &change("UPSERT", &member(&name, "second", ROLE, RR_TYPE, VALUE)),
        )
        .await,
        &role_taken(&canonical, RR_TYPE, "second", ROLE),
    );
    assert_eq!(
        listed(&router, &zone_id, "Failover").await,
        vec![ROLE.to_string(), OTHER_ROLE.to_string()],
        "case {case:?}: the refused batch must leave the pair's roles as they were"
    );
}
