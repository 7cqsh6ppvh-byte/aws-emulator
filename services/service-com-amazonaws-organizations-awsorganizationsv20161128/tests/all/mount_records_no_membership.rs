// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what MOUNTING this control plane records.
//!
//! RULE: Organizations is opt-in per account. An account comes to belong to an
//! organization only by a request — it creates one, which makes it that organization's
//! management account ("the account whose user is calling the `CreateOrganization`
//! operation automatically becomes the management account of the new organization"), or it
//! accepts an invitation to join one another account created — so an account that has sent
//! none of them belongs to none, and every organization-scoped read is refused for it with
//! HTTP 404 `AWSOrganizationsNotInUseException` and that error's own fixed sentence.
//! Constructing the service therefore persists nothing: a freshly booted emulator answers
//! what a freshly opened account answers, and the membership a client can see is the
//! membership a client wrote.
//!
//! Asserted as a TABLE over what the rule generalises over: every organization-scoped
//! request of the implemented slice, each made twice, over several independent boots, over
//! one mount of the service and over repeated mounts on the SAME engine — plus the store's
//! own records, read directly, so "records nothing" covers the slots a read does not
//! reach. The second table drives the full round trip the rule allows — belongs to none,
//! a request establishes a membership, a request ends it — over the model's whole
//! `OrganizationFeatureSet` catalogue.
//!
//! The wire harness is `organization_hierarchy_lifecycle`'s, so these assertions are about
//! the same deserialize → handle → serialize walk a client drives.

use std::sync::Arc;

use serde_json::json;
use service_com_amazonaws_organizations_awsorganizationsv20161128::ops::types::ORGANIZATION_FEATURE_SET_VALUES;
use service_com_amazonaws_organizations_awsorganizationsv20161128::state::ComAmazonawsOrganizationsAwsorganizationsv20161128State;
use smithy_server_runtime::MultiServiceRouter;

use crate::default_organization_membership::{assert_not_in_use, organization_scoped_calls};
use crate::organization_hierarchy_lifecycle::{account_id, call, router_over};

/// How many independent boots each rule is asserted over, so a store that happened to be
/// empty once cannot carry the assertion.
const BOOTS: usize = 3;

/// How many times the service is mounted on one engine: mounting is what this suite is
/// about, so a second and a third mount are driven too.
const MOUNTS: usize = 3;

/// Assert the store behind `engine` records no membership and nothing that hangs off one.
fn assert_store_is_empty(case: &str, engine: &Arc<engine::InMemoryEngine>) {
    let state = engine.state::<ComAmazonawsOrganizationsAwsorganizationsv20161128State>();
    let store = state.lock();
    assert!(
        store.organization.is_none(),
        "case {case}: no organization is created, got {:?}",
        store.organization
    );
    assert!(
        store.member_organization.is_none(),
        "case {case}: no membership is joined, got {:?}",
        store.member_organization
    );
    assert!(
        store.caller_organization().is_none(),
        "case {case}: the calling account belongs to no organization, got {:?}",
        store.caller_organization()
    );
    assert!(
        store.roots.is_empty(),
        "case {case}: an account in no organization holds no root, got {:?}",
        store.roots
    );
    assert!(
        store.organizational_units.is_empty(),
        "case {case}: an account in no organization holds no organizational unit, got {:?}",
        store.organizational_units
    );
    assert!(
        store.children.is_empty(),
        "case {case}: an account in no organization holds no hierarchy edge, got {:?}",
        store.children
    );
    assert!(
        store.accounts.is_empty(),
        "case {case}: an account in no organization holds no account roster, got {:?}",
        store.accounts
    );
}

/// Mounting the control plane — once, or repeatedly on the same engine — records no
/// membership: every organization-scoped request of the implemented slice is refused the
/// modelled not-in-use failure, twice over, and the store holds no record either.
#[tokio::test]
async fn mounting_the_control_plane_records_no_membership() {
    for boot in 1..=BOOTS {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let mut routers: Vec<MultiServiceRouter> = Vec::new();
        for mount in 1..=MOUNTS {
            routers.push(router_over(Arc::clone(&engine)));
            assert_store_is_empty(&format!("boot {boot}, after mount {mount}"), &engine);
        }

        for (mount, router) in routers.iter().enumerate() {
            for (operation, body) in organization_scoped_calls() {
                for round in 1..=2 {
                    let case =
                        format!("{operation} on boot {boot}, mount {}, call {round}", mount + 1);
                    let answer = call(router, operation, &body).await;
                    assert_not_in_use(&case, &answer);
                }
            }
            // ...and no read established the membership it needed.
            assert_store_is_empty(
                &format!("boot {boot}, after the reads of mount {}", mount + 1),
                &engine,
            );
        }
    }
}

/// Membership begins and ends with a REQUEST: the read is refused until a create
/// establishes the organization this account manages, reports that organization while it
/// holds it, and is refused again once the delete has ended it — for every feature set the
/// model declares, and for the request that names none.
#[tokio::test]
async fn membership_begins_only_when_a_request_establishes_it() {
    // The model's own `OrganizationFeatureSet` catalogue, plus `None` for a request that
    // omits the optional member.
    let mut cases: Vec<Option<&str>> = vec![None];
    cases.extend(ORGANIZATION_FEATURE_SET_VALUES.iter().copied().map(Some));

    for requested in cases {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_over(Arc::clone(&engine));
        let case = format!("CreateOrganization(FeatureSet={requested:?})");

        assert_not_in_use(
            &format!("{case}, before the create"),
            &call(&router, "DescribeOrganization", &json!({})).await,
        );

        let created = call(
            &router,
            "CreateOrganization",
            &match requested {
                Some(value) => json!({ "FeatureSet": value }),
                None => json!({}),
            },
        )
        .await;
        assert_eq!(
            created.status, 200,
            "case {case}: expected 200, got {} with {:?}",
            created.status, created.body
        );

        let read = call(&router, "DescribeOrganization", &json!({})).await;
        assert_eq!(
            read.status, 200,
            "case {case}: expected 200, got {} with {:?}",
            read.status, read.body
        );
        assert_eq!(
            read.body["Organization"], created.body["Organization"],
            "case {case}: the read must report what the create persisted, got {:?}",
            read.body
        );
        assert_eq!(
            read.body["Organization"]["MasterAccountId"].as_str(),
            Some(account_id()),
            "case {case}: the create makes the calling account the management account, \
             got {:?}",
            read.body
        );

        // A second mount on the same engine leaves the membership a request wrote alone.
        let remounted = router_over(Arc::clone(&engine));
        let after_remount = call(&remounted, "DescribeOrganization", &json!({})).await;
        assert_eq!(
            after_remount.body["Organization"], read.body["Organization"],
            "case {case}: mounting the service again must not change the membership, \
             got {:?}",
            after_remount.body
        );

        let deleted = call(&router, "DeleteOrganization", &json!({})).await;
        assert_eq!(
            deleted.status, 200,
            "case {case}: expected 200, got {} with {:?}",
            deleted.status, deleted.body
        );
        assert_not_in_use(
            &format!("{case}, after the delete"),
            &call(&router, "DescribeOrganization", &json!({})).await,
        );
        assert_store_is_empty(&format!("{case}, after the delete"), &engine);
    }
}
