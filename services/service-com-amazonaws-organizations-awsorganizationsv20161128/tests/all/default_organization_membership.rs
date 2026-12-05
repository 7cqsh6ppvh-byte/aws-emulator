// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the organization membership the emulated account has, and for
//! what `DescribeOrganization` answers from it.
//!
//! The rule: membership of an organization is per ACCOUNT, and `DescribeOrganization` —
//! documented "This operation can be called from any account in the organization" —
//! reports the organization the CALLING account belongs to, whichever way it came to
//! belong to it: one it created, which makes it that organization's management account
//! ("the account whose user is calling the `CreateOrganization` operation automatically
//! becomes the management account of the new organization"), or one another account
//! created and it joined. `AWSOrganizationsNotInUseException` ("Your account isn't a
//! member of an organization") is the answer for an account that belongs to NEITHER, and
//! for that account alone.
//!
//! The three states this suite asserts over:
//!
//! * what a freshly mounted control plane holds — no membership at all, because
//!   Organizations is opt-in per account;
//! * an account that belongs to an organization ANOTHER account manages, so the
//!   management account it reports is an account other than the caller. That is the state
//!   in which every organization-scoped service can be asked what it answers a member
//!   account, and in which the account the emulator presents is never the management
//!   account;
//! * a GENUINELY STANDALONE account, which belongs to no organization at all: every
//!   organization-scoped call of the implemented slice is refused, and the account may
//!   create an organization of its own, which it then manages.
//!
//! Asserted over sets rather than over one call: every read of the implemented slice,
//! each read taken twice (a read must not change what the next caller sees), over several
//! independent boots of the emulator, and the create driven over the model's whole
//! `OrganizationFeatureSet` catalogue plus the request that omits it.
//!
//! The members of each organization reported are checked against their modelled patterns
//! (`smithy_query(query="shape", shape="Organization")`): `Id` `^o-[a-z0-9]{10,32}$`,
//! `Arn` `^arn:aws:organizations::\d{12}:organization\/o-[a-z0-9]{10,32}$`,
//! `MasterAccountId` `^\d{12}$`, `MasterAccountArn`
//! `^arn:aws:organizations::\d{12}:account\/o-[a-z0-9]{10,32}\/\d{12}$` and
//! `MasterAccountEmail` `^[^\s@]+@[^\s@]+\.[^\s@]+$`.
//!
//! The wire harness is `organization_hierarchy_lifecycle`'s, so these assertions are
//! about the same deserialize → handle → serialize walk a client drives.

use serde_json::{json, Value};
use service_com_amazonaws_organizations_awsorganizationsv20161128::ops::types::ORGANIZATION_FEATURE_SET_VALUES;
use service_com_amazonaws_organizations_awsorganizationsv20161128::state::{
    DEFAULT_FEATURE_SET, NOT_IN_USE_MESSAGE, POLICY_TYPE_SERVICE_CONTROL_POLICY,
    POLICY_TYPE_STATUS_ENABLED, ROOT_NAME,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::organization_hierarchy_lifecycle::{
    account_id, call, matches_id, member_router, standalone_router, Answer,
};

/// How many independent mounts of the control plane each rule is asserted over, so a
/// value that happened to be right once cannot carry the assertion.
const BOOTS: usize = 3;

/// An organizational-unit id that is well formed for a root this store does not hold, so
/// the reads below are refused for the MEMBERSHIP they need and not for their input.
const WELL_FORMED_OU_ID: &str = "ou-abcd-11111111";

/// A root id that is well formed for an organization this store does not hold.
const WELL_FORMED_ROOT_ID: &str = "r-abcd";

/// Every organization-scoped request of the implemented slice, with a well-formed body:
/// each one needs the organization the calling account belongs to, so each one is refused
/// while it belongs to none.
///
/// `pub(crate)` so a sibling suite drives the same slice over the store a mount leaves.
pub(crate) fn organization_scoped_calls() -> Vec<(&'static str, Value)> {
    vec![
        ("DescribeOrganization", json!({})),
        ("ListRoots", json!({})),
        (
            "CreateOrganizationalUnit",
            json!({ "ParentId": WELL_FORMED_ROOT_ID, "Name": "Sandbox" }),
        ),
        (
            "DescribeOrganizationalUnit",
            json!({ "OrganizationalUnitId": WELL_FORMED_OU_ID }),
        ),
        (
            "ListOrganizationalUnitsForParent",
            json!({ "ParentId": WELL_FORMED_ROOT_ID }),
        ),
        (
            "DeleteOrganizationalUnit",
            json!({ "OrganizationalUnitId": WELL_FORMED_OU_ID }),
        ),
    ]
}

/// The `Organization` a read reports, asserted to be there at all.
async fn described_organization(router: &MultiServiceRouter, case: &str) -> Value {
    let answer = call(router, "DescribeOrganization", &json!({})).await;
    assert_eq!(
        answer.status, 200,
        "case {case}: expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body["Organization"].clone()
}

/// Assert `answer` is the modelled refusal of a request made while the calling account
/// belongs to no organization: HTTP 404, `AWSOrganizationsNotInUseException`, and that
/// error's own fixed sentence.
///
/// `pub(crate)` so a sibling suite asserts the same refusal rather than keeping a second
/// copy of it.
pub(crate) fn assert_not_in_use(case: &str, answer: &Answer) {
    assert_eq!(
        answer.status, 404,
        "case {case}: expected 404, got {} with {:?}",
        answer.status, answer.body
    );
    assert!(
        answer.is("AWSOrganizationsNotInUseException"),
        "case {case}: expected AWSOrganizationsNotInUseException, got {:?} with {:?}",
        answer.error,
        answer.body
    );
    assert_eq!(
        answer.body["Message"].as_str(),
        Some(NOT_IN_USE_MESSAGE),
        "case {case}: expected the error's own sentence, got {:?}",
        answer.body
    );
}

/// Assert `organization` is a well-formed `Organization` managed by `management_account`,
/// member by member against the modelled patterns, with `feature_set` the mode it holds.
fn assert_organization_managed_by(
    case: &str,
    organization: &Value,
    feature_set: &str,
    management_account: &str,
) {
    let id = organization["Id"].as_str().unwrap_or_default();
    assert!(
        matches_id(id, "o-", 10, 32),
        "case {case}: expected an Id matching ^o-[a-z0-9]{{10,32}}$, got {organization:?}"
    );
    assert!(
        management_account.len() == 12
            && management_account.chars().all(|digit| digit.is_ascii_digit()),
        "case {case}: expected a MasterAccountId matching ^\\d{{12}}$, got {organization:?}"
    );
    assert_eq!(
        organization["Arn"].as_str(),
        Some(format!("arn:aws:organizations::{management_account}:organization/{id}").as_str()),
        "case {case}: expected the organization's modelled ARN, got {organization:?}"
    );
    assert_eq!(
        organization["MasterAccountId"].as_str(),
        Some(management_account),
        "case {case}: expected the organization's management account, got {organization:?}"
    );
    assert_eq!(
        organization["MasterAccountArn"].as_str(),
        Some(
            format!(
                "arn:aws:organizations::{management_account}:account/{id}/{management_account}"
            )
            .as_str()
        ),
        "case {case}: expected the management account's modelled ARN, got {organization:?}"
    );
    let email = organization["MasterAccountEmail"].as_str().unwrap_or_default();
    assert!(
        email.split('@').count() == 2
            && !email.starts_with('@')
            && email.rsplit('@').next().is_some_and(|domain| {
                domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.')
            })
            && !email.contains(char::is_whitespace),
        "case {case}: expected an address matching Email's ^[^\\s@]+@[^\\s@]+\\.[^\\s@]+$, \
         got {email:?}"
    );
    assert_eq!(
        organization["FeatureSet"].as_str(),
        Some(feature_set),
        "case {case}: expected the feature set the organization holds, got {organization:?}"
    );
    assert!(
        ORGANIZATION_FEATURE_SET_VALUES
            .contains(&organization["FeatureSet"].as_str().unwrap_or_default()),
        "case {case}: the feature set must be a value the model's enum declares, \
         got {organization:?}"
    );
}

/// An account that belongs to an organization ANOTHER account manages reads that
/// organization back: the read is served, reports a management account that is a
/// well-formed account id other than the caller's, and reports it identically twice —
/// nothing about a read changes the membership it answered from.
#[tokio::test]
async fn a_member_of_an_organization_it_does_not_manage_reads_that_organization_back() {
    for boot in 1..=BOOTS {
        let router = member_router();
        let first = described_organization(&router, &format!("boot {boot}, read 1")).await;
        let management = first["MasterAccountId"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        assert_ne!(
            management,
            account_id(),
            "case boot {boot}: the account this emulator presents must not be the \
             management account of the organization it belongs to, got {first:?}"
        );
        assert_organization_managed_by(
            &format!("boot {boot}"),
            &first,
            DEFAULT_FEATURE_SET,
            &management,
        );
        let second = described_organization(&router, &format!("boot {boot}, read 2")).await;
        assert_eq!(
            first, second,
            "case boot {boot}: two reads must answer identically, got {first:?} then {second:?}"
        );
    }
}

/// An account that belongs to NO organization is refused every organization-scoped call of
/// the implemented slice, and a second identical call is refused identically — nothing
/// about a read establishes the membership it needed.
#[tokio::test]
async fn an_account_in_no_organization_is_refused_every_organization_scoped_call() {
    for boot in 1..=BOOTS {
        let router = standalone_router();
        for (operation, body) in organization_scoped_calls() {
            for round in 1..=2 {
                let case = format!("{operation} on boot {boot}, call {round}");
                let answer = call(&router, operation, &body).await;
                assert_not_in_use(&case, &answer);
            }
        }
    }
}

/// The create is what establishes the organization this account MANAGES, and the account
/// it is made from is that organization's management account — whatever feature set it
/// asks for, and whether or not it names one. Past it the hierarchy the organization
/// record names is really there, and a second create is refused.
#[tokio::test]
async fn a_create_establishes_the_organization_this_account_manages() {
    // The model's own `OrganizationFeatureSet` catalogue, plus `None` for a request that
    // omits the optional member.
    let mut cases: Vec<Option<&str>> = vec![None];
    cases.extend(ORGANIZATION_FEATURE_SET_VALUES.iter().copied().map(Some));

    for requested in cases {
        // A standalone account: one that belongs to no organization, which is the state
        // in which an account may create one.
        let router = standalone_router();
        let case = format!("CreateOrganization(FeatureSet={requested:?})");
        // Before the create there is no organization to describe.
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
        // A create that names no feature set asks for the one Organizations defaults to.
        let feature_set = requested.unwrap_or(DEFAULT_FEATURE_SET);
        assert_organization_managed_by(
            &case,
            &created.body["Organization"],
            feature_set,
            account_id(),
        );

        // The read reports the record the create wrote, and reports it identically twice.
        let first = described_organization(&router, &format!("{case}, read 1")).await;
        assert_eq!(
            first, created.body["Organization"],
            "case {case}: the read must report what the create persisted, got {first:?}"
        );
        let second = described_organization(&router, &format!("{case}, read 2")).await;
        assert_eq!(
            first, second,
            "case {case}: two reads must answer identically, got {first:?} then {second:?}"
        );

        // The hierarchy the organization record names is really there: exactly one root,
        // carrying the organization's id in its ARN.
        let roots = call(&router, "ListRoots", &json!({})).await;
        assert_eq!(
            roots.status, 200,
            "case ListRoots after {case}: expected 200, got {} with {:?}",
            roots.status, roots.body
        );
        let listed = roots.body["Roots"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            listed.len(),
            1,
            "case ListRoots after {case}: expected exactly one root, got {listed:?}"
        );
        let organization_id = first["Id"].as_str().unwrap_or_default();
        let root_id = listed[0]["Id"].as_str().unwrap_or_default();
        assert!(
            matches_id(root_id, "r-", 4, 32),
            "case ListRoots after {case}: expected an Id matching ^r-[0-9a-z]{{4,32}}$, \
             got {listed:?}"
        );
        assert_eq!(
            listed[0]["Arn"].as_str(),
            Some(
                format!(
                    "arn:aws:organizations::{}:root/{organization_id}/{root_id}",
                    account_id()
                )
                .as_str()
            ),
            "case ListRoots after {case}: the root's ARN must name this organization, \
             got {listed:?}"
        );
        assert_eq!(
            listed[0]["Name"].as_str(),
            Some(ROOT_NAME),
            "case ListRoots after {case}: expected the root's name, got {listed:?}"
        );
        assert_eq!(
            first["AvailablePolicyTypes"], listed[0]["PolicyTypes"],
            "case {case}: the organization's deprecated policy-type list must report what \
             the root reports, got {first:?} and {listed:?}"
        );

        // A second create is refused, and the refusal leaves the organization as it was.
        let again = call(&router, "CreateOrganization", &json!({})).await;
        assert_eq!(
            again.status, 409,
            "case {case}, second create: expected 409, got {} with {:?}",
            again.status, again.body
        );
        assert!(
            again.is("AlreadyInOrganizationException"),
            "case {case}, second create: expected AlreadyInOrganizationException, got {:?}",
            again.error
        );
        let after = described_organization(&router, &format!("{case}, after the refusal")).await;
        assert_eq!(
            first, after,
            "case {case}: the refusal must change nothing, got {first:?} then {after:?}"
        );
    }
}

/// A create made from an account that belongs to an organization ANOTHER account manages
/// is refused: an account belongs to at most one organization, so the membership it holds
/// is what `AlreadyInOrganizationException` is, and the refusal leaves that membership as
/// it was.
#[tokio::test]
async fn a_member_of_another_accounts_organization_may_not_create_one() {
    for requested in [None, Some(DEFAULT_FEATURE_SET)] {
        let router = member_router();
        let case = format!("CreateOrganization(FeatureSet={requested:?})");
        let before = described_organization(&router, &format!("{case}, before the create")).await;
        assert_ne!(
            before["MasterAccountId"].as_str(),
            Some(account_id()),
            "case {case}: this account belongs to an organization it does not manage, \
             got {before:?}"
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
            created.status, 409,
            "case {case}: expected 409, got {} with {:?}",
            created.status, created.body
        );
        assert!(
            created.is("AlreadyInOrganizationException"),
            "case {case}: expected AlreadyInOrganizationException, got {:?} with {:?}",
            created.error,
            created.body
        );

        let after = described_organization(&router, &format!("{case}, after the refusal")).await;
        assert_eq!(
            before, after,
            "case {case}: the refusal must change nothing, got {before:?} then {after:?}"
        );
    }
}

/// An all-features organization enables service control policies in its root, and the
/// hierarchy under that root is usable: an OU hangs under it and is read back and listed
/// there, with no read of the slice refusing any more.
#[tokio::test]
async fn the_hierarchy_of_a_created_organization_is_usable() {
    let router = standalone_router();
    let created = call(
        &router,
        "CreateOrganization",
        &json!({ "FeatureSet": DEFAULT_FEATURE_SET }),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case CreateOrganization: expected 200, got {} with {:?}",
        created.status, created.body
    );
    let organization = described_organization(&router, "DescribeOrganization").await;
    let organization_id = organization["Id"].as_str().unwrap_or_default().to_owned();
    let roots = call(&router, "ListRoots", &json!({})).await;
    let root_id = roots.body["Roots"][0]["Id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert_eq!(
        roots.body["Roots"][0]["PolicyTypes"],
        json!([{ "Type": POLICY_TYPE_SERVICE_CONTROL_POLICY, "Status": POLICY_TYPE_STATUS_ENABLED }]),
        "case ListRoots: an all-features organization enables service control policies in \
         its root, got {:?}",
        roots.body
    );

    let created = call(
        &router,
        "CreateOrganizationalUnit",
        &json!({ "ParentId": root_id, "Name": "Sandbox" }),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case CreateOrganizationalUnit under the created root: expected 200, got {} with {:?}",
        created.status, created.body
    );
    let ou = created.body["OrganizationalUnit"].clone();
    let ou_id = ou["Id"].as_str().unwrap_or_default().to_owned();
    let root_suffix = root_id.strip_prefix("r-").unwrap_or(&root_id);
    assert!(
        matches_id(&ou_id, &format!("ou-{root_suffix}-"), 8, 32),
        "case CreateOrganizationalUnit under the created root: expected an Id in this root, \
         got {ou:?}"
    );
    assert_eq!(
        ou["Path"].as_str(),
        Some(format!("{organization_id}/{root_id}/{ou_id}/").as_str()),
        "case CreateOrganizationalUnit under the created root: expected the path through \
         this organization, got {ou:?}"
    );

    // Each read of the slice answers from that state, and none of them refuses.
    let reads: Vec<(&str, Value)> = vec![
        ("DescribeOrganization", json!({})),
        ("ListRoots", json!({})),
        (
            "DescribeOrganizationalUnit",
            json!({ "OrganizationalUnitId": ou_id }),
        ),
        (
            "ListOrganizationalUnitsForParent",
            json!({ "ParentId": root_id }),
        ),
    ];
    for (operation, body) in reads {
        for round in 1..=2 {
            let answer: Answer = call(&router, operation, &body).await;
            assert_eq!(
                answer.status, 200,
                "case {operation}, read {round}: expected 200, got {} with {:?}",
                answer.status, answer.body
            );
            assert!(
                !answer.is("AWSOrganizationsNotInUseException"),
                "case {operation}, read {round}: this account is a member of an \
                 organization, got {:?}",
                answer.error
            );
        }
    }
    let listed = call(
        &router,
        "ListOrganizationalUnitsForParent",
        &json!({ "ParentId": root_id }),
    )
    .await;
    assert_eq!(
        listed.body["OrganizationalUnits"][0]["Id"].as_str(),
        Some(ou_id.as_str()),
        "case ListOrganizationalUnitsForParent(created root): expected the created OU, \
         got {:?}",
        listed.body
    );
}
