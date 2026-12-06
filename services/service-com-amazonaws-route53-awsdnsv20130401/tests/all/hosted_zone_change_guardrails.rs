// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage of ONE rule: which CHANGE GUARDRAILS a hosted zone has turned on is
//! per-zone state, written by the two requests that carry a `ChangeGuardrails` list and
//! read back by every single-zone projection of that zone.
//!
//! `CreateHostedZone$ChangeGuardrails` ("Specify the optional Change Guardrails to turn on
//! for the hosted zone. Each entry specifies the name and status of a guardrail") and
//! `UpdateHostedZoneFeatures$ChangeGuardrails` ("Specify the Change Guardrails to turn on
//! or off for the hosted zone … Guardrails that aren't in the request keep their current
//! status") are the two requests that set it, so the status a read reports for a guardrail
//! is the one the last accepted request left — and a guardrail no accepted request named
//! keeps the status it had.
//!
//! One guardrail named by one request is ONE row of that class, so the tables below span
//! it: the subsets a request can name (one entry, several, every guardrail at once, in the
//! published order and against it), both statuses an entry can ask for, and the two
//! requests that carry the list, each read back through the create's own answer, the single
//! read and the comment update, because the rule is about the zone's state rather than
//! about one operation.
//!
//! Every test drives the service through the real router, using the SAME harness the
//! sibling hosted-zone suites use, so what is asserted is the HTTP/restXml behaviour a
//! Route 53 client sees.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_route53_awsdnsv20130401::state::{
    CHANGE_GUARDRAIL_DISABLED, CHANGE_GUARDRAIL_ENABLED,
};

use crate::hosted_zone_features_envelope::{update_comment, PUBLISHED_GUARDRAILS};
use crate::hosted_zone_records::{call, create_zone_body, router, Reply};
use crate::vpc_associations::{bare_zone_id, get_zone, vpc_block, HOME_REGION};

/// The VPC the private row's zone is visible in — one the account HOLDS, because Route 53
/// resolves the VPC a private-zone create names against the account's own inventory.
const PRIVATE_ZONE_VPC: &str = "vpc-1a2b3c4d";

/// The `ChangeGuardrails` list element a request carries for `entries`.
fn guardrails_block(entries: &[(&str, &str)]) -> String {
    let mut block = String::from("<ChangeGuardrails>");
    for (name, status) in entries {
        block.push_str(&format!(
            "<ChangeGuardrail><Name>{name}</Name><Status>{status}</Status></ChangeGuardrail>"
        ));
    }
    block.push_str("</ChangeGuardrails>");
    block
}

/// `CreateHostedZone` carrying the guardrail statuses `entries` asks for.
async fn create_zone_with_guardrails(
    router: &MultiServiceRouter,
    name: &str,
    caller_reference: &str,
    entries: &[(&str, &str)],
) -> Reply {
    call(
        router,
        "POST",
        "/2013-04-01/hostedzone",
        &create_zone_body(name, caller_reference, &guardrails_block(entries)),
    )
    .await
}

/// `UpdateHostedZoneFeatures` carrying the guardrail statuses `entries` asks for.
async fn update_guardrails(
    router: &MultiServiceRouter,
    zone_id: &str,
    entries: &[(&str, &str)],
) -> Reply {
    call(
        router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone_id}/features"),
        &format!(
            "<UpdateHostedZoneFeaturesRequest \
             xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\">{}\
             </UpdateHostedZoneFeaturesRequest>",
            guardrails_block(entries)
        ),
    )
    .await
}

/// The `(Name, Status)` pair of every `ChangeGuardrail` entry the FIRST `Features`
/// container of a reply carries, in document order.
fn reported_set(reply: &Reply) -> Vec<(&str, &str)> {
    let names = reply.all("ChangeGuardrail/Name");
    let statuses = reply.all("ChangeGuardrail/Status");
    assert_eq!(
        names.len(),
        statuses.len(),
        "every guardrail entry carries a Name and a Status, got {names:?} and {statuses:?} \
         with body {}",
        reply.body
    );
    names.into_iter().zip(statuses).collect()
}

/// The set a projection must report with `on` the guardrails turned on for the zone: one
/// entry per published guardrail, in the published order, each carrying its status.
fn expected_set(on: &[&str]) -> Vec<(String, String)> {
    PUBLISHED_GUARDRAILS
        .iter()
        .map(|guardrail| {
            let status = if on.contains(guardrail) {
                CHANGE_GUARDRAIL_ENABLED
            } else {
                CHANGE_GUARDRAIL_DISABLED
            };
            ((*guardrail).to_string(), status.to_string())
        })
        .collect()
}

/// Assert one reply reports exactly the set `on` leaves the zone in.
fn assert_set(case: &str, reader: &str, reply: &Reply, on: &[&str]) {
    let reported: Vec<(String, String)> = reported_set(reply)
        .into_iter()
        .map(|(name, status)| (name.to_string(), status.to_string()))
        .collect();
    assert_eq!(
        reported,
        expected_set(on),
        "case {case:?} read by {reader}: expected the guardrails {on:?} reported on, got \
         {reported:?} with body {}",
        reply.body
    );
}

/// One row of the table: the guardrail statuses a request names, and which guardrails are
/// then on for the zone.
struct SetRow {
    case: &'static str,
    name: &'static str,
    /// The entries the request carries, in the order it carries them.
    requested: &'static [(&'static str, &'static str)],
    /// The guardrails that must then be reported ON.
    on: &'static [&'static str],
}

/// The requests the tables span: one entry, two, every guardrail at once, entries in the
/// published order and against it, and entries asking for the OFF status.
fn set_rows() -> [SetRow; 6] {
    [
        SetRow {
            case: "one guardrail turned on",
            name: "guardrail-one.example.com",
            requested: &[("NS_FORMAT_CHECK", CHANGE_GUARDRAIL_ENABLED)],
            on: &["NS_FORMAT_CHECK"],
        },
        SetRow {
            case: "two guardrails turned on, in the published order",
            name: "guardrail-two.example.net",
            requested: &[
                ("NS_DELEGATION_AUTHORITY_CHECK", CHANGE_GUARDRAIL_ENABLED),
                ("NS_FORMAT_CHECK", CHANGE_GUARDRAIL_ENABLED),
            ],
            on: &["NS_DELEGATION_AUTHORITY_CHECK", "NS_FORMAT_CHECK"],
        },
        SetRow {
            case: "two guardrails turned on, against the published order",
            name: "guardrail-reversed.example.org",
            requested: &[
                ("ACTIVE_DELEGATION_CHECK", CHANGE_GUARDRAIL_ENABLED),
                ("NS_OCCLUSION_CHECK", CHANGE_GUARDRAIL_ENABLED),
            ],
            on: &["ACTIVE_DELEGATION_CHECK", "NS_OCCLUSION_CHECK"],
        },
        SetRow {
            case: "every published guardrail turned on at once",
            name: "guardrail-all.example.com",
            requested: &[
                ("NS_OCCLUSION_CHECK", CHANGE_GUARDRAIL_ENABLED),
                ("NS_DELEGATION_AUTHORITY_CHECK", CHANGE_GUARDRAIL_ENABLED),
                ("NS_FORMAT_CHECK", CHANGE_GUARDRAIL_ENABLED),
                ("ALIAS_TARGET_CHECK", CHANGE_GUARDRAIL_ENABLED),
                ("ACTIVE_RECORD_CHECK", CHANGE_GUARDRAIL_ENABLED),
                ("ACTIVE_DELEGATION_CHECK", CHANGE_GUARDRAIL_ENABLED),
            ],
            on: &PUBLISHED_GUARDRAILS,
        },
        SetRow {
            case: "one guardrail asked for OFF, which is the status a zone starts in",
            name: "guardrail-off.example.com",
            requested: &[("ALIAS_TARGET_CHECK", CHANGE_GUARDRAIL_DISABLED)],
            on: &[],
        },
        SetRow {
            case: "one guardrail on and another off in the same request",
            name: "guardrail-mixed.example.com",
            requested: &[
                ("ACTIVE_RECORD_CHECK", CHANGE_GUARDRAIL_ENABLED),
                ("NS_OCCLUSION_CHECK", CHANGE_GUARDRAIL_DISABLED),
            ],
            on: &["ACTIVE_RECORD_CHECK"],
        },
    ]
}

// ---------------------------------------------------------------------------
// The create's list is state: every projection of the zone reports it back
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_guardrails_a_create_turns_on_are_reported_by_every_projection_of_the_zone() {
    // The rule: the statuses an accepted request leaves are the zone's own state, so the
    // create's own answer and every later single-zone projection of that zone report them.
    // The rows span the subsets a request can name and both statuses an entry can ask for.
    let router = router();
    for (index, row) in set_rows().iter().enumerate() {
        let created = create_zone_with_guardrails(
            &router,
            row.name,
            &format!("guardrail-create-{index}"),
            row.requested,
        )
        .await;
        assert_eq!(
            created.status, 201,
            "case {:?}: expected 201 from CreateHostedZone, got {} with body {}",
            row.case, created.status, created.body
        );
        assert_set(row.case, "CreateHostedZone", &created, row.on);

        let zone_id = bare_zone_id(&created);
        let read = get_zone(&router, &zone_id).await;
        assert_eq!(
            read.status, 200,
            "case {:?}: expected 200 from GetHostedZone, got {} with body {}",
            row.case, read.status, read.body
        );
        assert_set(row.case, "GetHostedZone", &read, row.on);

        let updated = update_comment(&router, &zone_id, "a later comment").await;
        assert_eq!(
            updated.status, 200,
            "case {:?}: expected 200 from UpdateHostedZoneComment, got {} with body {}",
            row.case, updated.status, updated.body
        );
        assert_set(row.case, "UpdateHostedZoneComment", &updated, row.on);

        // A read is a report: reading the zone again reports the same posture, so no
        // reader above changed it on the way past.
        let again = get_zone(&router, &zone_id).await;
        assert_set(row.case, "GetHostedZone, read again", &again, row.on);
    }
}

// ---------------------------------------------------------------------------
// A features update applies its list to the set the zone holds
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_features_update_applies_its_list_and_leaves_the_guardrails_it_does_not_name() {
    // The rule's other half: an update asks for the statuses of SOME guardrails, so it is
    // applied to the set the zone holds — "Guardrails that aren't in the request keep their
    // current status" — rather than replacing it. The rows span the subsets, applied over a
    // zone created with one guardrail already on.
    let router = router();
    for (index, row) in set_rows().iter().enumerate() {
        // The zone starts with one guardrail on, which no row below names: it is the
        // guardrail that must still be on afterwards.
        let kept = "ACTIVE_DELEGATION_CHECK";
        if row.requested.iter().any(|(name, _)| *name == kept) {
            continue;
        }
        let created = create_zone_with_guardrails(
            &router,
            row.name,
            &format!("guardrail-update-{index}"),
            &[(kept, CHANGE_GUARDRAIL_ENABLED)],
        )
        .await;
        assert_eq!(
            created.status, 201,
            "case {:?}: expected 201 from CreateHostedZone, got {} with body {}",
            row.case, created.status, created.body
        );
        let zone_id = bare_zone_id(&created);
        assert_set(row.case, "CreateHostedZone", &created, &[kept]);

        let updated = update_guardrails(&router, &zone_id, row.requested).await;
        assert_eq!(
            updated.status, 200,
            "case {:?}: expected 200 from UpdateHostedZoneFeatures, got {} with body {}",
            row.case, updated.status, updated.body
        );

        let mut on: Vec<&str> = row.on.to_vec();
        on.push(kept);
        let read = get_zone(&router, &zone_id).await;
        assert_set(row.case, "GetHostedZone", &read, &on);

        // And turning the kept one off through the same request shape leaves exactly the
        // guardrails the update asked for.
        let off = update_guardrails(&router, &zone_id, &[(kept, CHANGE_GUARDRAIL_DISABLED)]).await;
        assert_eq!(
            off.status, 200,
            "case {:?}: expected 200 from UpdateHostedZoneFeatures, got {} with body {}",
            row.case, off.status, off.body
        );
        let read = get_zone(&router, &zone_id).await;
        assert_set(
            row.case,
            "GetHostedZone after the guardrail was turned off",
            &read,
            row.on,
        );
    }
}

// ---------------------------------------------------------------------------
// A list the service cannot apply changes nothing
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_list_naming_an_unusable_entry_is_refused_and_leaves_the_set_as_it_was() {
    // The rule's boundary: the names are the SERVICE's published set and the statuses are
    // the modelled pair, so an entry outside either names no guardrail status and the whole
    // request is refused as invalid input — leaving the posture the zone already held. The
    // rows span the ways an entry can be unusable.
    let router = router();
    let on = "NS_FORMAT_CHECK";
    for (index, (case, entries)) in [
        (
            "a name outside the published set",
            &[("NO_SUCH_CHECK", CHANGE_GUARDRAIL_ENABLED)][..],
        ),
        (
            "a status outside the modelled pair",
            &[("ALIAS_TARGET_CHECK", "ENABLING")][..],
        ),
        (
            "the same guardrail named twice",
            &[
                ("ACTIVE_RECORD_CHECK", CHANGE_GUARDRAIL_ENABLED),
                ("ACTIVE_RECORD_CHECK", CHANGE_GUARDRAIL_DISABLED),
            ][..],
        ),
        (
            "a usable entry beside an unusable one",
            &[
                ("ACTIVE_RECORD_CHECK", CHANGE_GUARDRAIL_ENABLED),
                ("NO_SUCH_CHECK", CHANGE_GUARDRAIL_ENABLED),
            ][..],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let created = create_zone_with_guardrails(
            &router,
            "guardrail-refusal.example.com",
            &format!("guardrail-refusal-{index}"),
            &[(on, CHANGE_GUARDRAIL_ENABLED)],
        )
        .await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: expected 201 from CreateHostedZone, got {} with body {}",
            created.status, created.body
        );
        let zone_id = bare_zone_id(&created);

        let refusal = update_guardrails(&router, &zone_id, entries).await;
        assert_eq!(
            refusal.status, 400,
            "case {case:?}: expected HTTP 400, got {} with body {}",
            refusal.status, refusal.body
        );
        assert_eq!(
            refusal.error_code(),
            "InvalidInput",
            "case {case:?}: expected error code InvalidInput, got {:?} with body {}",
            refusal.error_code(),
            refusal.body
        );

        let read = get_zone(&router, &zone_id).await;
        assert_set(case, "GetHostedZone after the refusal", &read, &[on]);

        // The create refuses the same list for the same reason, and creates no zone.
        let refused_create = create_zone_with_guardrails(
            &router,
            "guardrail-refused-create.example.com",
            &format!("guardrail-refused-create-{index}"),
            entries,
        )
        .await;
        assert_eq!(
            refused_create.status, 400,
            "case {case:?}: expected HTTP 400 from CreateHostedZone, got {} with body {}",
            refused_create.status, refused_create.body
        );
    }
}

// ---------------------------------------------------------------------------
// The guardrails do not apply to a zone answered only inside its VPCs
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_private_zone_reports_no_guardrail_set() {
    // The same rule where it stops: a private hosted zone is "visible only in the VPCs that
    // you specify", so the guardrails that check a change against the public delegation do
    // not apply to it and its projections carry no set at all.
    let router = router();
    let created = call(
        &router,
        "POST",
        "/2013-04-01/hostedzone",
        &create_zone_body(
            "guardrail-private.example.com",
            "guardrail-private",
            &format!(
                "<HostedZoneConfig><PrivateZone>true</PrivateZone></HostedZoneConfig>{}",
                vpc_block(Some(PRIVATE_ZONE_VPC), Some(HOME_REGION))
            ),
        ),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "expected 201 from CreateHostedZone, got {} with body {}",
        created.status, created.body
    );
    let zone_id = bare_zone_id(&created);

    for (reader, reply) in [
        ("CreateHostedZone", created),
        ("GetHostedZone", get_zone(&router, &zone_id).await),
    ] {
        let reported = reported_set(&reply);
        assert!(
            reported.is_empty(),
            "read by {reader}: a private zone reports no change-guardrail set, got \
             {reported:?} with body {}",
            reply.body
        );
    }
}
