// SPDX-License-Identifier: CC0-1.0

//! Ending an Elastic IP association of a public HCX VLAN is ONE rule, and every
//! operation that ends one applies all of it.
//!
//! The rule under test: an Elastic IP association a VLAN stops holding is dropped from
//! the VLAN's record, REMEMBERED on that record as a removal this service carried out —
//! so an `@idempotent` repeat of `DisassociateEipFromVlan` resolves to the removal rather
//! than to no association at all ([`evs::state::EipAssociationHandle::Removed`]) — and
//! GIVEN BACK to the account's own Amazon EC2 `Address` record, which keeps the
//! allocation while clearing the association ("disassociated … but remains allocated to
//! your account"). The three steps are inseparable: an association noted as removed but
//! not given back leaks a consumed allocation, and one given back but not noted makes a
//! later disassociate report a missing resource for an association this service really
//! removed. Both operations that end an association —
//! `DisassociateEipFromVlan`, which ends the one its `associationId` names, and
//! `DeleteEnvironment`, which ends every association of the VLAN subnets it deletes —
//! go through the single removal step the VLAN record owns
//! ([`evs::state::StoredVlan::end_eip_associations`]), so this suite drives the shared
//! path through each of them and asserts the same three steps for both.
//!
//! The rows differ along what the rule generalises over: which operation ends the
//! association, how many the VLAN held when it did (one, several), how many of them the
//! call ends (one of several, all of them), and whether Amazon EC2 holds a public address
//! for the allocation at all.
//!
//! The associations are made and ended over the wire, exactly as a client does; what
//! each left behind is read from the two stores the rule spans — this service's own VLAN
//! record and the account's Amazon EC2 `Address` records — because the "remembered as
//! removed" step is deliberately reported by nothing: a removed association is no
//! association of the VLAN.

use serde_json::{json, Value};

use service_com_amazonaws_ec2_amazonec2 as ec2;
use service_com_amazonaws_evs_amazonelasticvmwareservice as evs;

use crate::environment_lifecycle::{call, emulator, error_type};
use crate::hcx_eip_associations::{create_public_hcx, register_elastic_ip};

/// Which operation a row ends the associations with.
#[derive(Debug, Clone, Copy)]
enum Ending {
    /// `DisassociateEipFromVlan`, one call per association.
    Disassociate,
    /// `DeleteEnvironment`: one call that ends every association of the VLAN subnets it
    /// deletes.
    DeleteEnvironment,
}

/// What the account's own Amazon EC2 store holds for `allocation_id`: whether the
/// account still holds the allocation at all, and the association its `Address` record
/// carries.
fn ec2_allocation(
    engine: &engine::InMemoryEngine,
    allocation_id: &str,
) -> (bool, Option<String>) {
    let state =
        ec2::state::service_state(engine).expect("the in-memory engine carries the EC2 store");
    let store = state.lock();
    match store.addresses.get(allocation_id) {
        Some(address) => (true, address.association_id.clone()),
        None => (false, None),
    }
}

/// How `environment_id`'s public HCX VLAN resolves `association_id`, read from this
/// service's own stored record: `Live` while the VLAN holds it, `Removed` once a removal
/// of this VLAN has ended it, and `Unknown` for an id the VLAN never carried.
fn resolved_association(
    engine: &engine::InMemoryEngine,
    environment_id: &str,
    association_id: &str,
) -> evs::state::EipAssociationHandle {
    let state =
        evs::state::service_state(engine).expect("the in-memory engine carries the EVS store");
    let store = state.lock();
    let environment = store
        .environments
        .get(environment_id)
        .unwrap_or_else(|| panic!("the store holds environment {environment_id}"));
    let vlan = environment
        .vlans
        .iter()
        .find(|vlan| vlan.function_name == evs::state::HCX_FUNCTION)
        .unwrap_or_else(|| {
            panic!(
                "environment {environment_id} has a {} VLAN",
                evs::state::HCX_FUNCTION
            )
        });
    vlan.resolve_eip_association(association_id)
}

/// The `associationId`s a response's `vlan` reports, in reported order.
fn reported_association_ids(case: &str, body: &Value) -> Vec<String> {
    body["vlan"]["eipAssociations"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no eipAssociations in {body}"))
        .iter()
        .filter_map(|association| association["associationId"].as_str().map(str::to_string))
        .collect()
}

/// Associate `allocation_id` with `environment`'s public HCX VLAN and answer the
/// `associationId` the call reports.
async fn associate(
    router: &crate::environment_lifecycle::Emulator,
    environment: &str,
    allocation_id: &str,
    case: &str,
) -> String {
    let (status, body) = call(
        router,
        "AssociateEipToVlan",
        &json!({
            "environmentId": environment,
            "vlanName": "hcx",
            "allocationId": allocation_id,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: associating {allocation_id} expected HTTP 200, got {status} ({}) {body}",
        error_type(&body)
    );
    body["vlan"]["eipAssociations"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no eipAssociations in {body}"))
        .iter()
        .find(|association| association["allocationId"] == json!(allocation_id))
        .and_then(|association| association["associationId"].as_str().map(str::to_string))
        .unwrap_or_else(|| panic!("case {case:?}: no association for {allocation_id} in {body}"))
}

/// Ask `environment`'s public HCX VLAN to drop `association_id`.
async fn disassociate(
    router: &crate::environment_lifecycle::Emulator,
    environment: &str,
    association_id: &str,
) -> (u16, Value) {
    call(
        router,
        "DisassociateEipFromVlan",
        &json!({
            "environmentId": environment,
            "vlanName": "hcx",
            "associationId": association_id,
        }),
    )
    .await
}

#[tokio::test]
async fn every_operation_that_ends_an_association_notes_it_and_gives_the_allocation_back() {
    // Each row: the case, the operation that ends the associations, how many the VLAN
    // held, and how many of them the row ends.
    let rows: Vec<(&str, Ending, usize, usize)> = vec![
        (
            "DisassociateEipFromVlan ends the one association the VLAN held",
            Ending::Disassociate,
            1,
            1,
        ),
        (
            "DisassociateEipFromVlan ends one of the three the VLAN held",
            Ending::Disassociate,
            3,
            1,
        ),
        (
            "DisassociateEipFromVlan ends all three the VLAN held",
            Ending::Disassociate,
            3,
            3,
        ),
        (
            "DeleteEnvironment ends the one association the VLAN held",
            Ending::DeleteEnvironment,
            1,
            1,
        ),
        (
            "DeleteEnvironment ends all three the VLAN held",
            Ending::DeleteEnvironment,
            3,
            3,
        ),
    ];

    for (case, ending, held_count, ended_count) in rows {
        // A fresh emulator per row, so what either store holds is exactly what this row
        // made.
        let router = emulator();
        let environment = create_public_hcx(&router, "eip-removal").await;

        // The associations the VLAN holds before the row ends any of them, each a real
        // association of an allocation the account holds in its own Amazon EC2 store.
        let mut associations: Vec<(String, String)> = Vec::new();
        for index in 0..held_count {
            let allocation_id = format!("eipalloc-{index:017x}");
            // EC2 holds a public address for some of the allocations and none for others:
            // an allocation with no address EXISTS just the same, so the removal rule has
            // to give it back just the same.
            let public_ip = (index % 2 == 0).then(|| format!("198.51.100.{}", index + 1));
            register_elastic_ip(&router.engine, &allocation_id, public_ip.as_deref());
            let association_id = associate(&router, &environment, &allocation_id, case).await;
            let (still_held, in_ec2) = ec2_allocation(&router.engine, &allocation_id);
            assert!(
                still_held,
                "case {case:?}: the account must still hold {allocation_id} after associating it"
            );
            assert_eq!(
                in_ec2.as_deref(),
                Some(association_id.as_str()),
                "case {case:?}: EC2 must carry {association_id} on {allocation_id} before the \
                 removal, got {in_ec2:?}"
            );
            associations.push((allocation_id, association_id));
        }
        let (ended, kept) = associations.split_at(ended_count);

        // The row's own ending path, driven over the wire exactly as a client drives it.
        match ending {
            Ending::Disassociate => {
                for (index, (_, association_id)) in ended.iter().enumerate() {
                    let (status, body) = disassociate(&router, &environment, association_id).await;
                    assert_eq!(
                        status, 200,
                        "case {case:?}: disassociating {association_id} expected HTTP 200, got \
                         {status} ({}) {body}",
                        error_type(&body)
                    );
                    // The response reports the associations that are LEFT: the ones this
                    // call and the calls before it did not end.
                    let left = reported_association_ids(case, &body);
                    let expected: Vec<String> = associations[index + 1..]
                        .iter()
                        .map(|(_, association_id)| association_id.clone())
                        .collect();
                    assert_eq!(
                        left, expected,
                        "case {case:?}: after ending {association_id} the VLAN must report \
                         {expected:?}, got {left:?}"
                    );
                }
            }
            Ending::DeleteEnvironment => {
                let (status, body) = call(
                    &router,
                    "DeleteEnvironment",
                    &json!({ "environmentId": environment }),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: DeleteEnvironment expected HTTP 200, got {status} ({}) {body}",
                    error_type(&body)
                );
                assert_eq!(
                    body["environment"]["environmentState"],
                    json!("DELETING"),
                    "case {case:?}: the delete reports the environment going away, got {}",
                    body["environment"]["environmentState"]
                );
            }
        }

        // THE POINT, and the same three assertions for both ending paths: every
        // association the call ended is no longer HELD, is remembered as a removal of
        // THIS VLAN, and its allocation is the account's again with nothing associated.
        for (allocation_id, association_id) in ended {
            let handle = resolved_association(&router.engine, &environment, association_id);
            assert_eq!(
                handle,
                evs::state::EipAssociationHandle::Removed,
                "case {case:?}: {association_id} must resolve as a removal this VLAN made, got \
                 {handle:?}"
            );
            let (still_held, in_ec2) = ec2_allocation(&router.engine, allocation_id);
            assert!(
                still_held,
                "case {case:?}: {allocation_id} must stay allocated to the account after the \
                 removal"
            );
            assert_eq!(
                in_ec2, None,
                "case {case:?}: {allocation_id} must carry no association in EC2 after the \
                 removal of {association_id}, got {in_ec2:?}"
            );
        }

        // And an association the call did NOT end is untouched in both stores.
        for (allocation_id, association_id) in kept {
            let handle = resolved_association(&router.engine, &environment, association_id);
            assert_eq!(
                handle,
                evs::state::EipAssociationHandle::Live,
                "case {case:?}: {association_id} was not ended, so the VLAN still holds it, got \
                 {handle:?}"
            );
            let (_, in_ec2) = ec2_allocation(&router.engine, allocation_id);
            assert_eq!(
                in_ec2.as_deref(),
                Some(association_id.as_str()),
                "case {case:?}: EC2 must keep {association_id} on {allocation_id}, got {in_ec2:?}"
            );
        }

        // The removal is remembered, so the `@idempotent` repeat of the call that ended an
        // association is SERVED rather than answering the missing resource — asserted over
        // the wire for the operation that is addressed by an `associationId`.
        if matches!(ending, Ending::Disassociate) {
            for (_, association_id) in ended {
                let (status, body) = disassociate(&router, &environment, association_id).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: the repeat for {association_id} expected HTTP 200, got \
                     {status} ({}) {body}",
                    error_type(&body)
                );
                let left = reported_association_ids(case, &body);
                let expected: Vec<String> = kept
                    .iter()
                    .map(|(_, association_id)| association_id.clone())
                    .collect();
                assert_eq!(
                    left, expected,
                    "case {case:?}: the repeat for {association_id} must report {expected:?}, got \
                     {left:?}"
                );
            }
        }

        // An id NO VLAN of this environment ever carried is still the missing resource:
        // what the removal remembers is the associations this VLAN really held, and
        // nothing more. The id is one the modelled `AssociationId` admits (length 9..26,
        // `^eipassoc-[a-zA-Z0-9_-]+$`) and Amazon EC2's own minter — the prefix and 17
        // LOWERCASE HEX digits — can never produce, so it names no association at all.
        let never_held = "eipassoc-ffffffffffffffffz";
        let handle = resolved_association(&router.engine, &environment, never_held);
        assert_eq!(
            handle,
            evs::state::EipAssociationHandle::Unknown,
            "case {case:?}: {never_held} was never held, got {handle:?}"
        );
    }
}
