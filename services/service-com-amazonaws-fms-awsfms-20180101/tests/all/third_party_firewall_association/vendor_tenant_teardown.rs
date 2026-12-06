// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a `DisassociateThirdPartyFirewall` takes with it.
//!
//! Every test drives the service the way a client does: an awsJson1_1 `POST /`
//! through [`MultiServiceRouter::dispatch`], with the `X-Amz-Target` header and
//! a SigV4 credential scope, so the whole deserialize → handle → serialize walk
//! runs and the assertions are about the WIRE response.
//!
//! The rule under test is one sentence: tearing an association down removes,
//! beside the association record itself, the objects that exist on the other
//! side of that association BECAUSE of it — here the firewall policies of the
//! vendor's tenant — so a later designation of the same vendor cannot serve
//! objects the teardown destroyed; a call that tears nothing down removes
//! nothing.
//!
//! The tables below are the class the rule ranges over: the vendor rows are
//! every value of the model's `ThirdPartyFirewall` enum, each with a tenant
//! inventory of a different size, so a teardown of one vendor is always asserted
//! against another vendor's surviving tenant; the prior-state rows are every
//! value of the model's `ThirdPartyFirewallAssociationStatus` enum plus no
//! association at all, so the removal follows from the teardown rather than from
//! the status it started in.
//!
//! The tenant inventories are seeded through the store by the parent suite's
//! sibling fixtures: a third-party firewall policy is created in the VENDOR's
//! console or API and no Firewall Manager operation creates one.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_fms_awsfms_20180101::ops::types::THIRD_PARTY_FIREWALL_ASSOCIATION_STATUS_VALUES;
use service_com_amazonaws_fms_awsfms_20180101::state;
use smithy_server_runtime::MultiServiceRouter;

// The wire harness, the store seam and the vendor-tenant fixtures live in one
// place each for this test target, so no two suites can drift in how a request
// is signed, the store is read or a tenant inventory is seeded. The vendor
// catalog comes from there too, so this suite ranges over the same vendors the
// listing suite does.
use crate::administrator_gated_operations::{associate_admin, with_store};
use crate::policy_lifecycle::{call, emulator_with_engine};
use crate::third_party_firewall_firewall_policies::{
    seed_association, seed_policy, seeded, vendors,
};

/// The operation under test, spelled once.
const OPERATION: &str = "DisassociateThirdPartyFirewall";

/// How long a test keeps looking for a clock-due association transition before
/// it gives up. Generous next to [`state::ASSOCIATION_SETTLE`], because the
/// condition is POLLED rather than slept through: a loaded machine takes longer
/// to answer, it does not take longer to make a transition due.
const SETTLE_DEADLINE: Duration = Duration::from_secs(30);

/// How long the poll loop waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// `DisassociateThirdPartyFirewall` for one vendor, as
/// `(http status, ThirdPartyFirewallStatus, whole body)`.
async fn disassociate(router: &MultiServiceRouter, vendor: &str) -> (u16, String, Value) {
    let (status, body) = call(router, OPERATION, &json!({ "ThirdPartyFirewall": vendor })).await;
    let reported = body["ThirdPartyFirewallStatus"]
        .as_str()
        .unwrap_or("<missing>")
        .to_string();
    (status, reported, body)
}

/// `AssociateThirdPartyFirewall` for one vendor, so a torn-down vendor can be
/// designated again.
async fn associate(router: &MultiServiceRouter, vendor: &str) -> (u16, Value) {
    call(
        router,
        "AssociateThirdPartyFirewall",
        &json!({ "ThirdPartyFirewall": vendor }),
    )
    .await
}

/// Keep reading `GetThirdPartyFirewallAssociationStatus` until it reports
/// `expected`, and fail when it still does not by [`SETTLE_DEADLINE`].
///
/// The CONDITION is what is waited for, not a span of time: the transition is
/// due at the instant the store holds, whatever the host's speed.
async fn poll_until_status(router: &MultiServiceRouter, case: &str, vendor: &str, expected: &str) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) = call(
            router,
            "GetThirdPartyFirewallAssociationStatus",
            &json!({ "ThirdPartyFirewall": vendor }),
        )
        .await;
        let reported = body["ThirdPartyFirewallStatus"]
            .as_str()
            .unwrap_or("<missing>")
            .to_string();
        if status == 200 && reported == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the association never reached {expected}, last answer was {status} \
             with {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `FirewallPolicyId`s the store holds for one vendor's tenant, in id order.
///
/// Read from the store rather than over the wire because a vendor whose
/// association is not onboarded has no readable tenant at all, and the question
/// here is exactly whether the objects are still THERE.
fn held(engine: &Arc<engine::InMemoryEngine>, vendor: &str) -> Vec<String> {
    with_store(engine, |store| {
        store
            .third_party_firewall_policies
            .values()
            .filter(|policy| policy.third_party_firewall == vendor)
            .map(|policy| policy.firewall_policy_id.clone())
            .collect()
    })
}

/// The `FirewallPolicyId`s `ListThirdPartyFirewallFirewallPolicies` serves for
/// one vendor's tenant, on a page large enough for every table here.
async fn listed(router: &MultiServiceRouter, case: &str, vendor: &str) -> Vec<String> {
    let (status, body) = call(
        router,
        "ListThirdPartyFirewallFirewallPolicies",
        &json!({ "ThirdPartyFirewall": vendor, "MaxResults": 100 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: an onboarded tenant must be readable, got {status} with {body}"
    );
    assert!(
        body["NextToken"].is_null(),
        "case {case:?}: a page that holds every policy carries no NextToken, got {body}"
    );
    body["ThirdPartyFirewallFirewallPolicies"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the response must carry ThirdPartyFirewallFirewallPolicies, got \
                 {body}"
            )
        })
        .iter()
        .map(|policy| {
            policy["FirewallPolicyId"]
                .as_str()
                .unwrap_or("<missing>")
                .to_string()
        })
        .collect()
}

/// The vendor's tenant is emptied by the teardown, and the tenants of every
/// other vendor are not: a designation of the same vendor afterwards serves none
/// of the firewall policies the teardown destroyed.
#[tokio::test]
async fn tearing_a_vendor_down_deletes_that_tenants_firewall_policies() {
    for vendor in vendors() {
        let case = format!("vendor={vendor}");
        let (router, engine) = seeded().await;

        // The precondition, read both ways: the tenant holds policies and
        // serves exactly those.
        let before = held(&engine, vendor);
        assert!(
            !before.is_empty(),
            "case {case:?}: the fixture must seed this vendor's tenant, got {before:?}"
        );
        assert_eq!(
            listed(&router, &case, vendor).await,
            before,
            "case {case:?}: the onboarded tenant must serve exactly what the store holds"
        );
        let others: Vec<(&str, Vec<String>)> = vendors()
            .iter()
            .filter(|other| *other != vendor)
            .map(|other| (*other, held(&engine, other)))
            .collect();

        let (status, reported, body) = disassociate(&router, vendor).await;
        assert_eq!(
            (status, reported.as_str()),
            (200, state::THIRD_PARTY_FIREWALL_OFFBOARDING),
            "case {case:?}: the teardown must start in OFFBOARDING, got {status} with {body}"
        );

        // The vendor deletes the firewalls associated with the account when the
        // disassociation is called, so the tenant is empty from that instant.
        let after = held(&engine, vendor);
        assert!(
            after.is_empty(),
            "case {case:?}: the teardown must delete this tenant's firewall policies, store \
             still holds {after:?}"
        );
        for (other, expected) in &others {
            assert_eq!(
                &held(&engine, other),
                expected,
                "case {case:?}: tearing one vendor down must leave {other}'s tenant alone"
            );
            let other_case = format!("{case} witness={other}");
            assert_eq!(
                &listed(&router, &other_case, other).await,
                expected,
                "case {other_case:?}: the surviving tenant must still serve its own policies"
            );
        }

        // Wait the teardown out, designate the same vendor again, and read the
        // tenant back: it holds nothing, because nothing survived the teardown.
        poll_until_status(
            &router,
            &case,
            vendor,
            state::THIRD_PARTY_FIREWALL_OFFBOARD_COMPLETE,
        )
        .await;
        let (status, body) = associate(&router, vendor).await;
        assert_eq!(
            (status, body["ThirdPartyFirewallStatus"].as_str()),
            (200, Some(state::THIRD_PARTY_FIREWALL_ONBOARDING)),
            "case {case:?}: a torn-down vendor must be designated afresh, got {status} with {body}"
        );
        poll_until_status(
            &router,
            &case,
            vendor,
            state::THIRD_PARTY_FIREWALL_ONBOARD_COMPLETE,
        )
        .await;
        assert_eq!(
            listed(&router, &case, vendor).await,
            Vec::<String>::new(),
            "case {case:?}: a re-designated tenant must serve none of the deleted policies"
        );
    }
}

/// The removal follows from the TEARDOWN, not from the status it started in:
/// every association status the model declares has its vendor's tenant emptied,
/// and a vendor with no association at all has nothing torn down, so its tenant
/// survives.
#[tokio::test]
async fn the_teardown_empties_the_tenant_from_every_association_status() {
    // The catalog is the model's own `ThirdPartyFirewallAssociationStatus`
    // enum, as `ops::types::THIRD_PARTY_FIREWALL_ASSOCIATION_STATUS_VALUES`
    // lists it, so every status it declares is covered — plus no association at
    // all, which is the row where nothing may be removed.
    let rows: Vec<Option<&str>> = std::iter::once(None)
        .chain(
            THIRD_PARTY_FIREWALL_ASSOCIATION_STATUS_VALUES
                .iter()
                .map(|status| Some(*status)),
        )
        .collect();

    for vendor in vendors() {
        let witness = vendors()
            .iter()
            .find(|other| *other != vendor)
            .expect("the model declares at least two ThirdPartyFirewall vendors");
        for status in &rows {
            let case = format!("vendor={vendor} association={status:?}");
            let (router, engine) = emulator_with_engine();
            associate_admin(&router).await;
            with_store(&engine, |store| {
                if let Some(status) = status {
                    seed_association(store, vendor, status, None, None);
                }
                // Both tenants hold policies, so a removal can only be the one
                // the teardown made.
                seed_policy(store, vendor, "tenant-policy-1");
                seed_policy(store, vendor, "tenant-policy-2");
                seed_policy(store, witness, "witness-policy");
            });

            let (http_status, reported, body) = disassociate(&router, vendor).await;
            let expected = match status {
                // No association to this vendor: nothing is torn down, which
                // `NOT_EXIST` reports.
                None => state::THIRD_PARTY_FIREWALL_NOT_EXIST,
                // A teardown that already completed is idempotent; every other
                // status starts one now.
                Some(state::THIRD_PARTY_FIREWALL_OFFBOARD_COMPLETE) => {
                    state::THIRD_PARTY_FIREWALL_OFFBOARD_COMPLETE
                }
                Some(_) => state::THIRD_PARTY_FIREWALL_OFFBOARDING,
            };
            assert_eq!(
                (http_status, reported.as_str()),
                (200, expected),
                "case {case:?}: expected {expected}, got {http_status} with {body}"
            );

            let after = held(&engine, vendor);
            if status.is_some() {
                assert!(
                    after.is_empty(),
                    "case {case:?}: the teardown must delete this tenant's firewall policies, \
                     store still holds {after:?}"
                );
            } else {
                assert_eq!(
                    after,
                    vec!["tenant-policy-1".to_string(), "tenant-policy-2".to_string()],
                    "case {case:?}: a call that tears nothing down must remove nothing"
                );
            }
            assert_eq!(
                held(&engine, witness),
                vec!["witness-policy".to_string()],
                "case {case:?}: no other vendor's tenant may be touched"
            );
        }
    }
}
