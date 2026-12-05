// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the identifiers this service MINTS, and for the handle a
//! created resource is addressed by afterwards.
//!
//! Every test drives the service the way the router does — one buffered
//! `http::Request` per call through `MultiServiceRouter::dispatch` — so what is
//! asserted is the wire behaviour (status, error code, JSON body), not a handler's Rust
//! return value. The harness (the router, `call_in`, `call_path`, `Answer`) is the one
//! `replication_configuration_template_lifecycle` and `resource_tags` build.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one recorded
//! request:
//!
//! 1. An identifier this service mints is the resource's OWN opaque handle: it satisfies
//!    the modelled id pattern, no two resources of a store carry one id whatever kind
//!    they are, and the ids of one kind still ascend with creation — the order the
//!    store's paging rests on.
//! 2. That handle is the store's own, not a value computed from how many ids were handed
//!    out before it: two independently booted stores asked for the very same resource
//!    report different ids, so two distinct resources are never indistinguishable by
//!    their identity.
//! 3. The ARN a create reports is the handle every later call for that resource
//!    resolves: the read, the tagging route, the update, the enumeration and the delete
//!    all address the SAME plan by it, and it does not move while the plan lives.
//! 4. A create repeating a `clientToken` reports the ARN of the plan that token already
//!    minted rather than a freshly minted one, and mints nothing.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::recovery_plan_lifecycle::{arn_of, create, get, plan_of, stored_plans, text};
use crate::replication_configuration_template_lifecycle::{call_in, create_body, drs_with_engine};
use crate::resource_tags::{list_tags, reported_tags, tag_resource, TAG_MUTATION_SUCCESS_STATUS};

/// The Region every request in this suite signs for.
const REGION: &str = "eu-west-1";

/// The account id every generated emulator presents (`engine::EMULATOR_ACCOUNT_ID`),
/// which every ARN it reports carries.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The id patterns the model gives the resources this service mints ids for, as
/// `smithy_query(query="shape", shape="RecoveryPlanID,ReplicationConfigurationTemplateID,
/// LaunchConfigurationTemplateID")` states them: the prefix before the suffix, and the
/// suffix lengths the pattern admits.
///
/// * `RecoveryPlanID` — `^plan-[0-9a-zA-Z]{17,59}$`, length 22..64
/// * `ReplicationConfigurationTemplateID` — `^rct-[0-9a-zA-Z]{17}$`, length 21..21
/// * `LaunchConfigurationTemplateID` — `^lct-[0-9a-zA-Z]{17}$`, length 21..21
const ID_PATTERNS: [(&str, &str, usize, usize); 3] = [
    ("RecoveryPlanID", "plan-", 17, 59),
    ("ReplicationConfigurationTemplateID", "rct-", 17, 17),
    ("LaunchConfigurationTemplateID", "lct-", 17, 17),
];

/// Whether `id` satisfies the pattern [`ID_PATTERNS`] records for `shape`, checked
/// without pulling in a regex engine. An id of another kind fails here rather than
/// being read as valid.
fn matches_modelled_id(shape: &str, id: &str) -> bool {
    let Some((_, prefix, shortest, longest)) =
        ID_PATTERNS.iter().find(|(name, _, _, _)| *name == shape)
    else {
        panic!("no modelled id pattern is recorded for {shape}");
    };
    let Some(suffix) = id.strip_prefix(prefix) else {
        return false;
    };
    (*shortest..=*longest).contains(&suffix.len())
        && suffix.chars().all(|c| c.is_ascii_alphanumeric())
}

/// A plan name no other plan of this process holds: a plan's `name` is a key within its
/// Region, so every create of this suite names its plan differently and the name is
/// identity and nothing else.
fn plan_name() -> String {
    static MINTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let minted = MINTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("Identity plan {minted}")
}

/// The `recoveryPlanID` an ARN addresses: what follows the resource type in a Recovery
/// Plan's ARN (`recovery-plan/<recoveryPlanID>`, the `RecoveryPlanResource` ARN
/// template).
fn plan_id_of(plan_arn: &str) -> &str {
    plan_arn
        .split_once(":recovery-plan/")
        .unwrap_or_else(|| panic!("expected a recovery-plan ARN, got {plan_arn:?}"))
        .1
}

/// Create a plan from `body` and answer the ARN it reports.
async fn create_plan(router: &MultiServiceRouter, body: &Value) -> String {
    arn_of(&create(router, REGION, body).await)
}

/// `POST /ListRecoveryPlans`, walking every page, and the ARNs it reports.
async fn listed_plan_arns(router: &MultiServiceRouter) -> Vec<String> {
    let mut arns = Vec::new();
    let mut body = json!({});
    loop {
        let answer = call_in(router, REGION, "ListRecoveryPlans", &body).await;
        assert_eq!(answer.status, 200, "ListRecoveryPlans: got {answer:?}");
        let page = answer
            .member("recoveryPlans")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("expected a recoveryPlans list, got {answer:?}"))
            .clone();
        for summary in &page {
            arns.push(
                summary
                    .get("recoveryPlanArn")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| panic!("expected a recoveryPlanArn, got {summary}"))
                    .to_string(),
            );
        }
        match answer.member("nextToken").and_then(Value::as_str) {
            Some(token) => body = json!({"nextToken": token}),
            None => return arns,
        }
    }
}

/// The id a `CreateReplicationConfigurationTemplate` reports.
async fn create_replication_template(router: &MultiServiceRouter, subnet: &str) -> String {
    let answer = call_in(
        router,
        REGION,
        "CreateReplicationConfigurationTemplate",
        &create_body(subnet, json!({})),
    )
    .await;
    assert_eq!(answer.status, 201, "template create: got {answer:?}");
    text(&answer, "replicationConfigurationTemplateID")
}

/// The id a `CreateLaunchConfigurationTemplate` reports.
async fn create_launch_template(router: &MultiServiceRouter) -> String {
    let answer = call_in(
        router,
        REGION,
        "CreateLaunchConfigurationTemplate",
        &json!({}),
    )
    .await;
    assert_eq!(answer.status, 201, "launch template create: got {answer:?}");
    answer
        .member("launchConfigurationTemplate")
        .and_then(|template| template.get("launchConfigurationTemplateID"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("expected a launchConfigurationTemplateID, got {answer:?}"))
        .to_string()
}

// ---------------------------------------------------------------------------
// Rule 1 — a minted id is the resource's own opaque handle
// ---------------------------------------------------------------------------

/// Every id one store mints satisfies its modelled pattern, no two of them are equal
/// however many kinds of resource the store holds, and within one kind they still
/// ascend with creation. The rows are the three resource kinds whose ids this service
/// mints, each created several times over, interleaved so that one kind's ids are not
/// the only ones the store handed out.
#[tokio::test]
async fn every_minted_identifier_is_the_resources_own_handle() {
    /// How many resources of each kind the store is given. Small on purpose: the rule
    /// is about each id being its resource's own, which a handful already shows.
    const PER_KIND: usize = 4;

    let (router, _engine) = drs_with_engine();
    let mut plans: Vec<String> = Vec::new();
    let mut replication_templates: Vec<String> = Vec::new();
    let mut launch_templates: Vec<String> = Vec::new();

    for index in 0..PER_KIND {
        let arn = create_plan(&router, &json!({"name": plan_name()})).await;
        plans.push(plan_id_of(&arn).to_string());
        let subnet = format!("subnet-0123456789abcdef{index}");
        replication_templates.push(create_replication_template(&router, &subnet).await);
        launch_templates.push(create_launch_template(&router).await);
    }

    let minted: [(&str, &Vec<String>); 3] = [
        ("RecoveryPlanID", &plans),
        ("ReplicationConfigurationTemplateID", &replication_templates),
        ("LaunchConfigurationTemplateID", &launch_templates),
    ];

    for (shape, ids) in minted {
        for id in ids {
            assert!(
                matches_modelled_id(shape, id),
                "case {shape}: {id:?} does not satisfy the modelled id pattern"
            );
        }
        // The store pages its resources in key order, so the ids of one kind have to
        // ascend with creation for a page boundary to be meaningful.
        let mut ascending = ids.clone();
        ascending.sort();
        assert_eq!(
            &ascending, ids,
            "case {shape}: the ids of one kind must ascend with creation, got {ids:?}"
        );
    }

    let all: Vec<&String> = minted.iter().flat_map(|(_, ids)| ids.iter()).collect();
    let distinct: BTreeSet<&&String> = all.iter().collect();
    assert_eq!(
        distinct.len(),
        all.len(),
        "no two resources of one store may carry one id, got {all:?}"
    );
}

// ---------------------------------------------------------------------------
// Rule 2 — the handle is the store's own, not a count of what came before
// ---------------------------------------------------------------------------

/// Two independently booted stores asked for the very same resource report different
/// ids, so a client, a stored record or a comparison across two runs can tell two
/// distinct resources apart. The rows are the resource kinds this service mints ids
/// for, each asked for with a request identical in every store.
#[tokio::test]
async fn independently_booted_stores_mint_different_identifiers() {
    /// How many stores each row is asked of. Enough that one repeated id is a failure
    /// rather than a coincidence, and cheap: each store serves one create per kind.
    const STORES: usize = 6;

    let mut plan_arns: Vec<String> = Vec::new();
    let mut replication_templates: Vec<String> = Vec::new();
    let mut launch_templates: Vec<String> = Vec::new();

    for _ in 0..STORES {
        // A fresh engine is a fresh boot of the emulator: the store starts holding
        // nothing, exactly as the first create of a run finds it.
        let (router, _engine) = drs_with_engine();
        // The SAME request in every store: one name, one subnet, one empty launch
        // template body, so what differs between the ids can only be the store.
        plan_arns.push(create_plan(&router, &json!({"name": "First plan of the run"})).await);
        replication_templates
            .push(create_replication_template(&router, "subnet-0123456789abcdef0").await);
        launch_templates.push(create_launch_template(&router).await);
    }

    let rows: [(&str, &Vec<String>); 3] = [
        ("RecoveryPlanID", &plan_arns),
        ("ReplicationConfigurationTemplateID", &replication_templates),
        ("LaunchConfigurationTemplateID", &launch_templates),
    ];
    for (shape, reported) in rows {
        let distinct: BTreeSet<&String> = reported.iter().collect();
        assert_eq!(
            distinct.len(),
            reported.len(),
            "case {shape}: {STORES} independently booted stores must mint {STORES} \
             different ids for one and the same create, got {reported:?}"
        );
    }

    for arn in &plan_arns {
        assert!(
            matches_modelled_id("RecoveryPlanID", plan_id_of(arn)),
            "case RecoveryPlanID: {arn:?} does not carry a modelled plan id"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 3 — the ARN a create reports is the handle every later call resolves
// ---------------------------------------------------------------------------

/// The ARN a create reports addresses the plan it created for every later call: the
/// read, the tagging route, the update, the enumeration and the delete all resolve THAT
/// plan by it, and the ARN does not move while the plan lives. The rows differ along
/// what a plan can carry: a bare name, a description, tags, and a create carrying a
/// `clientToken`.
#[tokio::test]
async fn the_arn_a_create_reports_is_the_plans_one_handle() {
    let rows: Vec<(&str, Value)> = vec![
        ("a bare name", json!({"name": plan_name()})),
        (
            "a description",
            json!({"name": plan_name(), "description": "Recovers the order tier"}),
        ),
        (
            "tags",
            json!({"name": plan_name(), "tags": {"env": "prod", "tier": "1"}}),
        ),
        (
            "a clientToken",
            json!({"name": plan_name(), "clientToken": "idempotent-handle"}),
        ),
    ];

    for (case, body) in &rows {
        let (router, engine) = drs_with_engine();
        let arn = create_plan(&router, body).await;
        let name = body
            .get("name")
            .and_then(Value::as_str)
            .expect("every row names its plan");

        // The ARN layout is the modelled `StrictDRSARN` over the resource's own ARN
        // template (`recovery-plan/{recoveryPlanID}`), carrying the Region the caller
        // signed for and the emulated account.
        assert_eq!(
            arn,
            format!("arn:aws:drs:{REGION}:{ACCOUNT}:recovery-plan/{}", plan_id_of(&arn)),
            "case {case}: the ARN must be this account's recovery-plan ARN, got {arn:?}"
        );

        // The read resolves that plan — and reports the same ARN, twice over.
        for read in 0..2 {
            let answer = get(&router, REGION, &arn).await;
            assert_eq!(
                answer.status, 200,
                "case {case}, read {read}: expected the create's ARN to read back, got {answer:?}"
            );
            assert_eq!(
                plan_of(&answer).get("recoveryPlanArn"),
                Some(&json!(arn)),
                "case {case}, read {read}: the read must report the ARN the create did, \
                 got {answer:?}"
            );
            assert_eq!(
                plan_of(&answer).get("name"),
                Some(&json!(name)),
                "case {case}, read {read}: the ARN must address the plan this create made, \
                 got {answer:?}"
            );
        }

        // The tagging route addresses a plan by that ARN alone.
        let tagged = tag_resource(&router, REGION, &arn, &json!({"owner": "dr"})).await;
        assert_eq!(
            tagged.status, TAG_MUTATION_SUCCESS_STATUS,
            "case {case}: the tagging route must serve the create's ARN, got {tagged:?}"
        );
        let listed = list_tags(&router, REGION, &arn).await;
        assert_eq!(
            listed.status, 200,
            "case {case}: the tag read must serve the create's ARN, got {listed:?}"
        );
        assert_eq!(
            reported_tags(&listed)
                .and_then(|tags| tags.get("owner"))
                .and_then(Value::as_str),
            Some("dr"),
            "case {case}: the tag written through the ARN must be the one read back, \
             got {listed:?}"
        );

        // The enumeration reports the plan under the very same ARN.
        assert_eq!(
            listed_plan_arns(&router).await,
            vec![arn.clone()],
            "case {case}: the enumeration must report the plan under the create's ARN"
        );

        // An update changes the plan the ARN addresses and keeps reporting that ARN.
        let updated = call_in(
            &router,
            REGION,
            "UpdateRecoveryPlan",
            &json!({"recoveryPlanArn": arn, "description": "Updated through the handle"}),
        )
        .await;
        assert_eq!(
            updated.status, 200,
            "case {case}: the update must serve the create's ARN, got {updated:?}"
        );
        assert_eq!(
            plan_of(&updated).get("recoveryPlanArn"),
            Some(&json!(arn)),
            "case {case}: an update must not move the plan's ARN, got {updated:?}"
        );

        // And the delete takes away exactly the plan that ARN addresses.
        let deleted = call_in(
            &router,
            REGION,
            "DeleteRecoveryPlan",
            &json!({"recoveryPlanArn": arn}),
        )
        .await;
        assert_eq!(
            deleted.status, 200,
            "case {case}: the delete must serve the create's ARN, got {deleted:?}"
        );
        assert_eq!(
            stored_plans(&engine),
            0,
            "case {case}: the delete must take away the plan the ARN addressed"
        );
        let gone = get(&router, REGION, &arn).await;
        assert_eq!(
            gone.status, 404,
            "case {case}: the deleted plan's ARN must address no plan, got {gone:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 4 — a repeated tokened create reports the plan that token minted
// ---------------------------------------------------------------------------

/// A create repeating a `clientToken` reports the ARN of the plan that token already
/// minted — never a freshly minted one — and mints nothing. The rows differ along what
/// the repeated request carries beside its token.
#[tokio::test]
async fn a_repeated_tokened_create_reports_the_plan_that_token_minted() {
    let rows: Vec<(&str, Value)> = vec![
        (
            "a name alone",
            json!({"name": plan_name(), "clientToken": "token-name-only"}),
        ),
        (
            "a name and a description",
            json!({
                "name": plan_name(),
                "description": "Recovers the payments tier",
                "clientToken": "token-with-description",
            }),
        ),
        (
            "a name and tags",
            json!({
                "name": plan_name(),
                "tags": {"env": "dev"},
                "clientToken": "token-with-tags",
            }),
        ),
    ];

    for (case, body) in &rows {
        let (router, engine) = drs_with_engine();
        let first = create_plan(&router, body).await;
        let repeated = create_plan(&router, body).await;
        assert_eq!(
            repeated, first,
            "case {case}: a repeat of one create must report the plan its token already \
             minted"
        );
        assert_eq!(
            stored_plans(&engine),
            1,
            "case {case}: a repeated create must mint nothing"
        );

        // What the repeat reported is still the handle the plan is read back by.
        let answer = get(&router, REGION, &repeated).await;
        assert_eq!(
            answer.status, 200,
            "case {case}: the ARN the repeat reported must read back, got {answer:?}"
        );
    }
}
