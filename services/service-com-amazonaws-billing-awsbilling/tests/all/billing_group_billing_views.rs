// SPDX-License-Identifier: CC0-1.0

//! The `BILLING_GROUP` billing views an account that uses Billing Conductor
//! has, end to end over the awsJson1_0 wire.
//!
//! RULE under test: an account that uses Billing Conductor has one
//! `BILLING_GROUP` billing view per billing group that service holds for it —
//! "Accounts that use Billing Conductor also have BILLING_GROUP billing views
//! representing pro forma costs associated with each created billing group" —
//! so every read of this plane reports such a view off the group's own record,
//! for as long as that service holds the group, and the period the view is
//! active over (what `activeTimeRange` selects on) is the group's own.
//!
//! The rows differ along what the rule generalises over: how many billing groups
//! the other service holds (none, one, several), the shape of a group's id and
//! name, whether it carries a description, whether it designates a primary
//! account, the instant it was created, where a requested window sits relative
//! to that instant, and which filter the listing narrows by.
//!
//! The worlds are established by writing Billing Conductor's own records, the way
//! its `CreateBillingGroup` writes them; the whole wire path — a client calling
//! `BillingConductor:CreateBillingGroup` and then reading the billing views back
//! — is pinned in
//! `core/router/tests/all/billing_group_billing_views_follow_billing_conductor.rs`.
//!
//! The harness (`call`, `standalone_emulator_with_engine`, `error_code`,
//! `ACCOUNT_ID`, `PRIMARY_ARN`) is the one `billing_views.rs` owns.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_billingconductor_awsbillingconductor::state as billing_conductor;
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_views::{
    call, error_code, standalone_emulator_with_engine, ACCOUNT_ID, PRIMARY_ARN,
};

/// The `BillingViewType` values this suite tells apart
/// (`smithy_query(query="shape", shape="BillingViewType")`).
const BILLING_GROUP: &str = "BILLING_GROUP";
const PRIMARY: &str = "PRIMARY";

/// The `BillingViewStatus` a healthy view reports.
const HEALTHY: &str = "HEALTHY";

/// Four UTC instants in the past, far enough back that the clock cannot move
/// them: the first instants of three calendar months and one day inside the
/// second of them, used as the instant a billing group was created at.
const JANUARY: i64 = 1_735_689_600; // 2025-01-01T00:00:00Z
const JANUARY_END: i64 = 1_738_281_600; // 2025-01-31T00:00:00Z
const FEBRUARY: i64 = 1_738_368_000; // 2025-02-01T00:00:00Z
const FEBRUARY_TENTH: i64 = 1_739_145_600; // 2025-02-10T00:00:00Z
const MARCH: i64 = 1_740_787_200; // 2025-03-01T00:00:00Z
const MARCH_END: i64 = 1_743_379_200; // 2025-03-31T00:00:00Z

/// One billing group the other service holds: the id its ARN carries, its name,
/// its description, the account it designates as primary, and the instant it was
/// created at.
///
/// The ids and names span what Billing Conductor's own model admits for them:
/// `BillingGroupArn` spells an id `[a-zA-Z0-9]{10,12}` and `BillingGroupName` a
/// name `[a-zA-Z0-9_\+=\.\-@]+` of 1..128 characters
/// (`smithy_query(query="operation", operation="CreateBillingGroup")`).
#[derive(Debug, Clone)]
pub(crate) struct Group {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) description: Option<&'static str>,
    pub(crate) primary_account_id: Option<&'static str>,
    pub(crate) created_secs: i64,
}

/// The billing groups the multi-group worlds below hold: three groups whose ids
/// are 10, 11 and 12 characters long, one of them alphanumeric rather than
/// numeric, with and without a description and with and without a primary
/// account, created at three different instants.
pub(crate) fn groups() -> Vec<Group> {
    vec![
        Group {
            id: "1000000001",
            name: "finance-group",
            description: Some("the finance pro forma group"),
            primary_account_id: Some("210987654321"),
            created_secs: JANUARY,
        },
        Group {
            id: "Ab12cd34Ef5",
            name: "ops_group=2",
            description: None,
            primary_account_id: None,
            created_secs: FEBRUARY_TENTH,
        },
        Group {
            id: "100000000012",
            name: "research.group-3@eu",
            description: Some("research"),
            primary_account_id: Some("321098765432"),
            created_secs: MARCH,
        },
    ]
}

/// Record `group` in Billing Conductor's own store, as its `CreateBillingGroup`
/// records one: the group under its ARN, with the name, description, primary
/// account and creation instant that call persisted.
pub(crate) fn record_group(engine: &Arc<engine::InMemoryEngine>, group: &Group) {
    let state =
        engine.state::<billing_conductor::ComAmazonawsBillingconductorAwsbillingconductorState>();
    let mut state = state.lock();
    let arn = billing_conductor::billing_group_arn(group.id);
    state.billing_groups.insert(
        arn.clone(),
        billing_conductor::BillingGroupRecord {
            arn,
            name: group.name.to_string(),
            description: group.description.map(str::to_string),
            primary_account_id: group.primary_account_id.map(str::to_string),
            creation_time_millis: group.created_secs * 1_000,
            last_modified_time_millis: group.created_secs * 1_000,
            ..billing_conductor::BillingGroupRecord::default()
        },
    );
}

/// Take `group` out of Billing Conductor's store, as a `DeleteBillingGroup`
/// takes it: the group is no resource of that service any more.
pub(crate) fn forget_group(engine: &Arc<engine::InMemoryEngine>, group: &Group) {
    let state =
        engine.state::<billing_conductor::ComAmazonawsBillingconductorAwsbillingconductorState>();
    let mut state = state.lock();
    state
        .billing_groups
        .remove(&billing_conductor::billing_group_arn(group.id));
}

/// The ARN of the billing view a billing group with id `group_id` has: the
/// modelled `BillingViewArn` form, with the group's id in the resource id.
pub(crate) fn group_view_arn(group_id: &str) -> String {
    format!("arn:aws:billing::{ACCOUNT_ID}:billingview/billing-group-{group_id}")
}

/// A fresh emulator holding every group of `world` in Billing Conductor's store.
fn world(groups: &[Group]) -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let (router, engine) = standalone_emulator_with_engine();
    for group in groups {
        record_group(&engine, group);
    }
    (router, engine)
}

/// One billing view as a listing reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Listed {
    arn: Option<String>,
    name: Option<String>,
    description: Option<String>,
    view_type: Option<String>,
    owner_account_id: Option<String>,
    source_account_id: Option<String>,
    health: Option<String>,
}

/// The entry `group` is expected to be listed as: the group's own name and
/// description, under the view ARN derived from the group's id, owned by the
/// account the group belongs to, drawing from no billing view at all.
fn expected(group: &Group) -> Listed {
    Listed {
        arn: Some(group_view_arn(group.id)),
        name: Some(group.name.to_string()),
        description: group.description.map(str::to_string),
        view_type: Some(BILLING_GROUP.to_string()),
        owner_account_id: Some(ACCOUNT_ID.to_string()),
        source_account_id: None,
        health: Some(HEALTHY.to_string()),
    }
}

/// The views `request` lists, in the order the answer carries them, asserted to
/// have been answered on one page.
async fn listed(router: &MultiServiceRouter, case: &str, request: &Value) -> Vec<Listed> {
    let (status, body) = call(router, "ListBillingViews", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from ListBillingViews, got {status} {body:?}"
    );
    assert!(
        body["nextToken"].is_null(),
        "case {case:?}: one page holds every view of this account, got {body:?}"
    );
    body["billingViews"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the answer carries no billingViews: {body:?}"))
        .iter()
        .map(|view| Listed {
            arn: view["arn"].as_str().map(str::to_string),
            name: view["name"].as_str().map(str::to_string),
            description: view["description"].as_str().map(str::to_string),
            view_type: view["billingViewType"].as_str().map(str::to_string),
            owner_account_id: view["ownerAccountId"].as_str().map(str::to_string),
            source_account_id: view["sourceAccountId"].as_str().map(str::to_string),
            health: view["healthStatus"]["statusCode"].as_str().map(str::to_string),
        })
        .collect()
}

/// The ARNs `request` lists, in the order the answer carries them.
async fn listed_arns(router: &MultiServiceRouter, case: &str, request: &Value) -> Vec<String> {
    listed(router, case, request)
        .await
        .into_iter()
        .map(|view| view.arn.unwrap_or_default())
        .collect()
}

#[tokio::test]
async fn every_billing_group_has_a_billing_view_the_listing_reports() {
    // (case, the groups the other service holds)
    let rows: Vec<(&str, Vec<Group>)> = vec![
        ("an account that uses no billing group", Vec::new()),
        ("one billing group", groups()[..1].to_vec()),
        ("two billing groups", groups()[..2].to_vec()),
        ("three billing groups", groups()),
    ];

    for (case, held) in rows {
        let (router, _engine) = world(&held);

        // Every group's view, plus the account's own default view: the views are
        // reported in ARN order, and a derived resource id opens with
        // `billing-group-`, which sorts below `primary`.
        let mut want: Vec<Listed> = held.iter().map(expected).collect();
        want.sort_by(|left, right| left.arn.cmp(&right.arn));
        let primary = Listed {
            arn: Some(PRIMARY_ARN.to_string()),
            name: Some("Primary View".to_string()),
            description: Some(format!("Primary billing view for accountId: {ACCOUNT_ID}")),
            view_type: Some(PRIMARY.to_string()),
            owner_account_id: Some(ACCOUNT_ID.to_string()),
            source_account_id: None,
            health: Some(HEALTHY.to_string()),
        };
        want.push(primary.clone());

        let got = listed(&router, case, &json!({})).await;
        assert_eq!(got, want, "case {case:?}: expected {want:?}, got {got:?}");

        // The type filter selects exactly those views, and the account's default
        // view is no `BILLING_GROUP` view.
        let by_type = listed(
            &router,
            case,
            &json!({ "billingViewTypes": [BILLING_GROUP] }),
        )
        .await;
        let group_views: Vec<Listed> = want
            .iter()
            .filter(|view| view.view_type.as_deref() == Some(BILLING_GROUP))
            .cloned()
            .collect();
        assert_eq!(
            by_type, group_views,
            "case {case:?}: billingViewTypes=[{BILLING_GROUP}] must select every group's \
             view and nothing else, expected {group_views:?}, got {by_type:?}"
        );
        let by_primary = listed(&router, case, &json!({ "billingViewTypes": [PRIMARY] })).await;
        assert_eq!(
            by_primary,
            vec![primary],
            "case {case:?}: billingViewTypes=[{PRIMARY}] must select the default view alone, \
             got {by_primary:?}"
        );

        // A name search selects a group's view by the group's own name.
        for group in &held {
            let prefix: String = group.name.chars().take(4).collect();
            let by_name = listed(
                &router,
                case,
                &json!({ "names": [{ "searchOption": "STARTS_WITH", "searchValue": prefix }] }),
            )
            .await;
            assert!(
                by_name.contains(&expected(group)),
                "case {case:?}: a name search for {prefix:?} must select the view of the \
                 group named {:?}, got {by_name:?}",
                group.name
            );
        }
    }
}

#[tokio::test]
async fn a_billing_group_view_reads_back_through_get_and_the_arns_filter() {
    let held = groups();
    let (router, _engine) = world(&held);

    for group in &held {
        let case = group.name;
        let arn = group_view_arn(group.id);

        let (status, body) = call(&router, "GetBillingView", &json!({ "arn": arn })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetBillingView({arn}), got {status} {body:?}"
        );
        let view = &body["billingView"];
        assert_eq!(
            view["arn"].as_str(),
            Some(arn.as_str()),
            "case {case:?}: the read must report the ARN it was asked about, got {body:?}"
        );
        assert_eq!(
            view["name"].as_str(),
            Some(group.name),
            "case {case:?}: the view carries the billing group's own name, got {body:?}"
        );
        assert_eq!(
            view["description"].as_str(),
            group.description,
            "case {case:?}: the view carries the billing group's own description, got {body:?}"
        );
        assert_eq!(
            view["billingViewType"].as_str(),
            Some(BILLING_GROUP),
            "case {case:?}: expected a {BILLING_GROUP} view, got {body:?}"
        );
        assert_eq!(
            view["ownerAccountId"].as_str(),
            Some(ACCOUNT_ID),
            "case {case:?}: the view is owned by the account the group belongs to, got {body:?}"
        );
        assert_eq!(
            view["healthStatus"]["statusCode"].as_str(),
            Some(HEALTHY),
            "case {case:?}: expected a {HEALTHY} view, got {body:?}"
        );
        // A view the service manages on the account's behalf carries none of the
        // lifecycle metadata of a caller-created one — the rule the default view
        // already follows.
        for member in ["createdAt", "sourceViewCount", "derivedViewCount"] {
            assert!(
                view[member].is_null(),
                "case {case:?}: a managed view reports no {member}, got {body:?}"
            );
        }

        // The `arns` filter resolves the same ARN: a listing narrowed to it
        // answers with that one view rather than refusing it as unknown.
        let got = listed_arns(&router, case, &json!({ "arns": [arn] })).await;
        assert_eq!(
            got,
            vec![arn.clone()],
            "case {case:?}: arns=[{arn}] must select that view alone, got {got:?}"
        );

        // The view draws from no other billing view — its data is the group's
        // own pro forma costs — so the source-view read answers with the view
        // itself, exactly as it does for the default view.
        let (status, sources) =
            call(&router, "ListSourceViewsForBillingView", &json!({ "arn": arn })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListSourceViewsForBillingView, got \
             {status} {sources:?}"
        );
        assert_eq!(
            sources["sourceViews"].as_array().map(Vec::as_slice),
            Some([Value::from(arn.clone())].as_slice()),
            "case {case:?}: a billing group's view draws on its own data, got {sources:?}"
        );
    }
}

#[tokio::test]
async fn a_group_view_is_listed_for_the_ranges_its_group_was_active_over() {
    // One group, created inside February, so a window can sit before, exactly
    // on, or after the instant it came into existence. Every window stays inside
    // the one calendar month the `activeTimeRange` member bounds it by.
    let group = Group {
        id: "2000000002",
        name: "window-group",
        description: None,
        primary_account_id: None,
        created_secs: FEBRUARY_TENTH,
    };
    let (router, _engine) = world(std::slice::from_ref(&group));
    let arn = group_view_arn(group.id);

    // (case, activeAfterInclusive, activeBeforeInclusive, whether the group's
    // view is listed)
    let windows: Vec<(&str, i64, i64, bool)> = vec![
        ("a window in the month before the group existed", JANUARY, JANUARY_END, false),
        ("a window ending one second before the group was created", FEBRUARY, FEBRUARY_TENTH - 1, false),
        ("a window ending exactly on the instant the group was created", FEBRUARY, FEBRUARY_TENTH, true),
        ("a window ending one second after the group was created", FEBRUARY, FEBRUARY_TENTH + 1, true),
        ("a window in the month after the group was created", MARCH, MARCH_END, true),
        ("a degenerate window: one instant after the group was created", MARCH, MARCH, true),
    ];

    for (case, after, before, group_listed) in windows {
        let request = json!({
            "activeTimeRange": { "activeAfterInclusive": after, "activeBeforeInclusive": before }
        });
        let got = listed_arns(&router, case, &request).await;
        let mut want = vec![PRIMARY_ARN.to_string()];
        if group_listed {
            want.push(arn.clone());
        }
        want.sort();
        assert_eq!(
            got, want,
            "case {case:?}: expected {want:?}, got {got:?}"
        );
    }
}

#[tokio::test]
async fn a_group_view_is_no_resource_this_surface_writes() {
    let held = groups();
    let (router, _engine) = world(&held);
    let arn = group_view_arn(held[0].id);

    // (case, operation, request, the sentence the refusal carries)
    let refusals: Vec<(&str, &str, Value, &str)> = vec![
        (
            "tag a group's view",
            "TagResource",
            json!({ "resourceArn": arn, "resourceTags": [{ "key": "env", "value": "prod" }] }),
            "Managed billing views cannot be tagged",
        ),
        (
            "untag a group's view",
            "UntagResource",
            json!({ "resourceArn": arn, "resourceTagKeys": ["env"] }),
            "Managed billing views cannot be tagged",
        ),
        (
            "read a group's view's tags",
            "ListTagsForResource",
            json!({ "resourceArn": arn }),
            "Managed billing views cannot be tagged",
        ),
        (
            "associate a source view to a group's view",
            "AssociateSourceViews",
            json!({ "arn": arn, "sourceViews": [PRIMARY_ARN] }),
            "Managed billing views cannot be modified",
        ),
        (
            "list the segments of a group's view",
            "ListBillingViewSegments",
            json!({ "arn": arn }),
            "The ARN must reference a primary billing view. Custom billing views aren't \
             supported.",
        ),
    ];

    for (case, operation, request, sentence) in refusals {
        let (status, body) = call(&router, operation, &request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 from {operation}, got {status} {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected a ValidationException from {operation}, got {body:?}"
        );
        let message = body["message"]
            .as_str()
            .or_else(|| body["Message"].as_str())
            .unwrap_or_default();
        assert!(
            message.contains(sentence),
            "case {case:?}: the refusal of {operation} must say {sentence:?}, got {body:?}"
        );
    }

    // The lifecycle writers refuse it as a view that is not the caller's to
    // edit, rather than as one that does not exist.
    for operation in ["UpdateBillingView", "DeleteBillingView"] {
        let (status, body) = call(&router, operation, &json!({ "arn": arn })).await;
        assert_eq!(
            status, 400,
            "case \"write a group's view\": expected 400 from {operation}, got {status} {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case \"write a group's view\": expected a ValidationException from {operation}, \
             got {body:?}"
        );
    }

    // Nothing any of those calls did changed what the next caller reads.
    let got = listed(&router, "after every refused write", &json!({})).await;
    assert!(
        got.contains(&expected(&held[0])),
        "case \"after every refused write\": the group's view is reported unchanged, got {got:?}"
    );
}

#[tokio::test]
async fn a_group_the_other_service_no_longer_holds_has_no_view() {
    let held = groups();
    let (router, engine) = world(&held);
    let removed = &held[1];
    let arn = group_view_arn(removed.id);

    let before = listed_arns(&router, "while every group is held", &json!({})).await;
    assert!(
        before.contains(&arn),
        "case \"while every group is held\": expected {arn} to be listed, got {before:?}"
    );

    forget_group(&engine, removed);

    let after = listed_arns(&router, "after the group is gone", &json!({})).await;
    assert!(
        !after.contains(&arn),
        "case \"after the group is gone\": {arn} must be listed no more, got {after:?}"
    );
    let mut want: Vec<String> = held
        .iter()
        .filter(|group| group.id != removed.id)
        .map(|group| group_view_arn(group.id))
        .collect();
    want.push(PRIMARY_ARN.to_string());
    want.sort();
    assert_eq!(
        after, want,
        "case \"after the group is gone\": expected {want:?}, got {after:?}"
    );

    let (status, body) = call(&router, "GetBillingView", &json!({ "arn": arn })).await;
    assert_eq!(
        status, 404,
        "case \"after the group is gone\": expected 404 from GetBillingView({arn}), got \
         {status} {body:?}"
    );
    assert_eq!(
        error_code(&body),
        "ResourceNotFoundException",
        "case \"after the group is gone\": expected a ResourceNotFoundException, got {body:?}"
    );
}

#[tokio::test]
async fn a_page_walk_reports_every_view_of_the_account_exactly_once() {
    let held = groups();
    let (router, _engine) = world(&held);
    let mut want: Vec<String> = held.iter().map(|group| group_view_arn(group.id)).collect();
    want.push(PRIMARY_ARN.to_string());
    want.sort();

    for page_size in 1..=want.len() {
        let case = format!("maxResults={page_size}");
        let mut seen: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        // One more request than pages, so a walk that never ends fails here
        // rather than looping.
        for _ in 0..want.len() + 1 {
            let mut request = json!({ "maxResults": page_size });
            if let Some(token) = &token {
                request["nextToken"] = Value::String(token.clone());
            }
            let (status, body) = call(&router, "ListBillingViews", &request).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from ListBillingViews, got {status} {body:?}"
            );
            seen.extend(
                body["billingViews"]
                    .as_array()
                    .unwrap_or_else(|| panic!("case {case:?}: no billingViews in {body:?}"))
                    .iter()
                    .map(|view| view["arn"].as_str().unwrap_or_default().to_string()),
            );
            token = body["nextToken"].as_str().map(str::to_string);
            if token.is_none() {
                break;
            }
        }
        assert!(
            token.is_none(),
            "case {case:?}: the walk must end, got a token after {} entries",
            seen.len()
        );
        assert_eq!(
            seen, want,
            "case {case:?}: expected every view exactly once in ARN order, got {seen:?}"
        );
    }
}
