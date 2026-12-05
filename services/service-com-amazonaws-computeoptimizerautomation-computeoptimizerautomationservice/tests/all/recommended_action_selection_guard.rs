// SPDX-License-Identifier: CC0-1.0

//! The ONE selection over the recommended-ACTION store both retrieval
//! operations report over, and the ONE judgement they make about a request
//! naming it.
//!
//! `ListRecommendedActions` reports the selected actions one by one and
//! `ListRecommendedActionSummaries` totals the very same set into the
//! account-wide aggregate row, so the rule under test is that one query is read
//! identically by both: a query either of them cannot evaluate is refused by the
//! other with the same status, the same error code and the same message; a query
//! either serves is served by both; and the actions the aggregate counts and
//! sums are exactly the actions the listing reports.
//!
//! The rows below drive each query through BOTH operations over the wire — an
//! awsJson1_0 `POST /` through the same router the emulator binary mounts — and
//! differ along what the selection spans: every filter name the model declares
//! (`smithy_query(query="shape",shape="RecommendedActionFilterName")`, asserted
//! covered below), a filter accepting two values, two filters ANDed, an
//! `organizationalUnitIds` restriction naming the organization root, an OU, a
//! nested OU, a sibling OU, several at once, several spelled in another order
//! with a repeat, and one no account sits under — plus every way such a query can
//! be refusable (a filter carrying no value, in first and in second position, and
//! one sent together with an OU restriction).
//!
//! The actions are RECORDED into the shared store, because a recommended action
//! is produced by Compute Optimizer's own analysis and no operation of this API
//! creates one; the organization they are resolved through is written where the
//! Organizations control plane writes it, because the operations that create an
//! OU and place an account under it are not implemented yet.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::ops::types::{
    EstimatedMonthlySavings, RecommendedAction, RECOMMENDED_ACTION_FILTER_NAME_VALUES,
};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state;
use service_com_amazonaws_organizations_awsorganizationsv20161128::state as organizations_state;
use smithy_server_runtime::MultiServiceRouter;

use super::automation_rule_lifecycle::{call, emulator_with_engine, error_code, member};
use super::error_payloads::{constraint_report, error_message};
use super::recommended_actions::{record, stored};

/// The two operations that report over the recommended-action store: the listing
/// and the aggregate of one and the same selection.
const ACTION_OPERATIONS: [&str; 2] = ["ListRecommendedActions", "ListRecommendedActionSummaries"];

/// The `key` every recommended-action aggregate row carries: fixed text naming
/// the account-wide total of the requested selection.
const AGGREGATE_KEY: &str = "ALL_Recommended_Action_Summary";

/// The requirement the service reports for a caller-supplied value list that
/// carries nothing to act on.
const MIN_LENGTH_REQUIREMENT: &str = "Member must have length greater than or equal to 1";

/// Member account ids in the modelled `AccountId` form (`^[0-9]{12}$`), none of
/// them the calling account: one directly under the outer OU, one in the OU
/// nested inside it, and one in a sibling OU beside the outer one.
const UNDER_OUTER: &str = "111111111111";
const UNDER_INNER: &str = "222222222222";
const UNDER_SIBLING: &str = "333333333333";

/// An OU id no account of the fixture sits under, in the form the model's
/// `OrganizationalUnitId` pattern writes one
/// (`^(r-[0-9a-z]{4,32}|ou-[0-9a-z]{4,32}-[a-z0-9]{8,32})$`).
const UNRELATED_OU: &str = "ou-abcd-12345678";

/// The two modelled `RecommendedActionType` values, named so a row reads.
const UPGRADE: &str = "UpgradeEbsVolumeType";
const SNAPSHOT_AND_DELETE: &str = "SnapshotAndDeleteUnattachedEbsVolume";

/// The organization the OU restrictions are resolved through, as the
/// Organizations control plane holds it: the root, an OU under it, an OU nested
/// in that one, and a sibling OU beside it.
#[derive(Debug)]
struct Organization {
    root: String,
    outer: String,
    inner: String,
    sibling: String,
}

/// Seed the organization every OU restriction is resolved through and answer its
/// node ids.
///
/// A test PRECONDITION written where the Organizations control plane writes it:
/// the ids, paths and ARNs are minted by that store's own writers, so the
/// fixture describes a hierarchy `CreateOrganizationalUnit` could have produced,
/// and each member account is recorded the way `CreateOrganization` records the
/// management account — an `AccountRecord` plus the hierarchy edge that says
/// which node holds it. The management account is the one
/// `CreateOrganization` puts directly under the root.
fn seed_organization(engine: &Arc<engine::InMemoryEngine>) -> Organization {
    let organizations = organizations_state::service_state(&**engine)
        .expect("the engine bears the Organizations store");
    let mut guard = organizations.lock();
    guard.create_organization(organizations_state::DEFAULT_FEATURE_SET);
    let root = guard
        .root()
        .expect("a created organization has a root")
        .clone();
    let organization_id = guard
        .organization
        .as_ref()
        .expect("a created organization has a record")
        .id
        .clone();

    let unit = |guard: &mut organizations_state::ComAmazonawsOrganizationsAwsorganizationsv20161128State,
                parent_id: &str,
                name: &str| {
        let id = guard
            .mint_organizational_unit_id(root.suffix())
            .expect("an organizational unit id is minted");
        let path = guard
            .path_under(parent_id, &id)
            .expect("the parent has a path in the organization");
        guard.insert_organizational_unit(organizations_state::OrganizationalUnitRecord {
            arn: engine::emulator_arn(
                organizations_state::ARN_SERVICE,
                organizations_state::ARN_REGION,
                &format!("ou/{organization_id}/{id}"),
            ),
            id: id.clone(),
            name: name.to_string(),
            parent_id: parent_id.to_string(),
            path,
            tags: Vec::new(),
        });
        id
    };
    let outer = unit(&mut guard, &root.id, "Outer");
    let inner = unit(&mut guard, &outer, "Inner");
    let sibling = unit(&mut guard, &root.id, "Sibling");

    for (account_id, parent_id) in [
        (UNDER_OUTER, outer.as_str()),
        (UNDER_INNER, inner.as_str()),
        (UNDER_SIBLING, sibling.as_str()),
    ] {
        guard.accounts.insert(
            account_id.to_string(),
            organizations_state::AccountRecord {
                arn: engine::emulator_arn(
                    organizations_state::ARN_SERVICE,
                    organizations_state::ARN_REGION,
                    &format!("account/{organization_id}/{account_id}"),
                ),
                id: account_id.to_string(),
                email: format!("{account_id}@example.com"),
                name: format!("member-{account_id}"),
                status: organizations_state::ACCOUNT_STATUS_ACTIVE.to_string(),
                joined_method: organizations_state::ACCOUNT_JOINED_METHOD_CREATED.to_string(),
                joined_timestamp: state::now(),
            },
        );
        guard
            .children
            .entry(parent_id.to_string())
            .or_default()
            .push(organizations_state::ChildRef {
                id: account_id.to_string(),
                child_type: organizations_state::CHILD_TYPE_ACCOUNT.to_string(),
            });
    }

    Organization {
        root: root.id.clone(),
        outer,
        inner,
        sibling,
    }
}

/// One `EstimatedMonthlySavings` in the fixture's one currency and mode, so the
/// aggregate of any selection that holds an estimate reports that pair.
///
/// The amounts a row expects are sums of these, and every amount below is an
/// exact binary fraction, so a sum names one figure however the selection is
/// ordered.
fn savings(before: f64, after: f64) -> EstimatedMonthlySavings {
    EstimatedMonthlySavings {
        currency: "USD".to_string(),
        before_discount_savings: before,
        after_discount_savings: after,
        savings_estimation_mode: "AfterDiscount".to_string(),
    }
}

/// The recorded actions, in record order: three accounts' worth plus the
/// caller's own, differing in account, action type, resource id, lookback
/// period, restart flag, current volume type and tags, so no row below can hold
/// by counting alone or by selecting on one dimension. One action carries NO
/// savings estimate, which still counts towards the aggregate's count and adds
/// nothing to its sums.
fn fixture() -> Vec<RecommendedAction> {
    let caller = state::caller_account_id();
    vec![
        RecommendedAction {
            estimated_monthly_savings: Some(savings(12.5, 9.75)),
            ..stored(
                71,
                "vol-aaa1",
                &caller,
                "us-east-1",
                14,
                UPGRADE,
                Some("gp2"),
                false,
                &[("env", "prod")],
            )
        },
        RecommendedAction {
            estimated_monthly_savings: Some(savings(20.0, 16.0)),
            ..stored(
                72,
                "vol-bbb2",
                UNDER_OUTER,
                "us-west-2",
                32,
                SNAPSHOT_AND_DELETE,
                Some("gp3"),
                true,
                &[("env", "test"), ("team", "infra")],
            )
        },
        RecommendedAction {
            estimated_monthly_savings: Some(savings(4.25, 3.5)),
            ..stored(
                73,
                "vol-ccc3",
                UNDER_INNER,
                "eu-west-1",
                93,
                UPGRADE,
                Some("io1"),
                true,
                &[],
            )
        },
        RecommendedAction {
            // An action Compute Optimizer recorded no estimate for.
            estimated_monthly_savings: None,
            ..stored(
                74,
                "vol-ddd4",
                UNDER_SIBLING,
                "us-east-1",
                14,
                UPGRADE,
                None,
                false,
                &[("env", "prod")],
            )
        },
        RecommendedAction {
            estimated_monthly_savings: Some(savings(8.0, 6.25)),
            ..stored(
                75,
                "vol-eee5",
                &caller,
                "ap-south-1",
                14,
                SNAPSHOT_AND_DELETE,
                Some("gp2"),
                false,
                &[("owner", "platform")],
            )
        },
    ]
}

/// The query ONE row names: the two members both operations select by.
#[derive(Debug, Default, Clone)]
struct Query {
    /// The `filters` the request carries, or `None` when it carries none.
    filters: Option<Value>,
    /// The `organizationalUnitIds` restriction, or `None` when it names none.
    organizational_unit_ids: Option<Vec<String>>,
}

impl Query {
    /// This query as a request body. Both operations take the two members under
    /// the same names, so one body drives both.
    fn request(&self) -> Value {
        let mut body = json!({});
        if let Some(filters) = &self.filters {
            body["filters"] = filters.clone();
        }
        if let Some(unit_ids) = &self.organizational_unit_ids {
            body["organizationalUnitIds"] = json!(unit_ids);
        }
        body
    }
}

/// A query carrying `filters` and nothing else.
fn with_filters(filters: Value) -> Query {
    Query {
        filters: Some(filters),
        ..Query::default()
    }
}

/// A query restricting the selection to `unit_ids` and nothing else.
fn with_units(unit_ids: &[&str]) -> Query {
    Query {
        organizational_unit_ids: Some(unit_ids.iter().map(ToString::to_string).collect()),
        ..Query::default()
    }
}

/// One filter on `name` accepting `values`.
fn filter(name: &str, values: &[&str]) -> Value {
    json!([{ "name": name, "values": values }])
}

/// What a query is judged to be by both operations.
#[derive(Debug)]
enum Verdict {
    /// The query is evaluable, so both answer HTTP 200 over exactly the actions
    /// at these positions of [`fixture`].
    Served(Vec<usize>),
    /// The query cannot be evaluated, so both refuse it with
    /// `InvalidParameterValueException` carrying this message.
    Refused(String),
}

/// One row of the table: what a failing assertion calls it, the query, and the
/// verdict both operations must reach on it.
struct Row {
    case: &'static str,
    query: Query,
    verdict: Verdict,
}

/// The queries the selection spans, with the verdict both operations must reach
/// on each.
fn rows(organization: &Organization) -> Vec<Row> {
    let caller = state::caller_account_id();
    vec![
        Row {
            case: "no narrowing at all",
            query: Query::default(),
            verdict: Verdict::Served(vec![0, 1, 2, 3, 4]),
        },
        Row {
            case: "a filter on AccountId",
            query: with_filters(filter("AccountId", &[UNDER_OUTER])),
            verdict: Verdict::Served(vec![1]),
        },
        Row {
            case: "a filter on AccountId accepting two accounts",
            query: with_filters(filter("AccountId", &[UNDER_INNER, UNDER_SIBLING])),
            verdict: Verdict::Served(vec![2, 3]),
        },
        Row {
            case: "a filter on RecommendedActionType",
            query: with_filters(filter("RecommendedActionType", &[UPGRADE])),
            verdict: Verdict::Served(vec![0, 2, 3]),
        },
        Row {
            case: "a filter on ResourceType, the one value the model declares",
            query: with_filters(filter("ResourceType", &["EbsVolume"])),
            verdict: Verdict::Served(vec![0, 1, 2, 3, 4]),
        },
        Row {
            case: "a filter on ResourceId, selecting the action with no savings estimate",
            query: with_filters(filter("ResourceId", &["vol-ddd4"])),
            verdict: Verdict::Served(vec![3]),
        },
        Row {
            case: "a filter on LookBackPeriodInDays",
            query: with_filters(filter("LookBackPeriodInDays", &["14"])),
            verdict: Verdict::Served(vec![0, 3, 4]),
        },
        Row {
            case: "a filter on LookBackPeriodInDays spelled with padding and a leading zero",
            query: with_filters(filter("LookBackPeriodInDays", &[" 014 "])),
            verdict: Verdict::Served(vec![0, 3, 4]),
        },
        Row {
            case: "a filter on RestartNeeded, spelled in another case",
            query: with_filters(filter("RestartNeeded", &["TRUE"])),
            verdict: Verdict::Served(vec![1, 2]),
        },
        Row {
            case: "a filter on ResourceTagsKey",
            query: with_filters(filter("ResourceTagsKey", &["team"])),
            verdict: Verdict::Served(vec![1]),
        },
        Row {
            case: "a filter on ResourceTagsValue, matching inside a tag value",
            query: with_filters(filter("ResourceTagsValue", &["pro"])),
            verdict: Verdict::Served(vec![0, 3]),
        },
        Row {
            case: "a filter on CurrentResourceDetailsEbsVolumeType, matching inside the type",
            query: with_filters(filter("CurrentResourceDetailsEbsVolumeType", &["gp"])),
            verdict: Verdict::Served(vec![0, 1, 4]),
        },
        Row {
            case: "two filters ANDed",
            query: with_filters(json!([
                { "name": "RecommendedActionType", "values": [UPGRADE] },
                { "name": "RestartNeeded", "values": ["true"] },
            ])),
            verdict: Verdict::Served(vec![2]),
        },
        Row {
            case: "a restriction to the organization root",
            query: with_units(&[&organization.root]),
            verdict: Verdict::Served(vec![0, 1, 2, 3, 4]),
        },
        Row {
            case: "a restriction to an OU, which reaches its child OU too",
            query: with_units(&[&organization.outer]),
            verdict: Verdict::Served(vec![1, 2]),
        },
        Row {
            case: "a restriction to the nested OU alone",
            query: with_units(&[&organization.inner]),
            verdict: Verdict::Served(vec![2]),
        },
        Row {
            case: "a restriction to the sibling OU alone",
            query: with_units(&[&organization.sibling]),
            verdict: Verdict::Served(vec![3]),
        },
        Row {
            case: "a restriction naming two OUs",
            query: with_units(&[&organization.inner, &organization.sibling]),
            verdict: Verdict::Served(vec![2, 3]),
        },
        Row {
            // The restriction is read by MEMBERSHIP, so the order it is spelled
            // in and a node named twice select the same actions.
            case: "the same two OUs, reordered and with a repeat",
            query: with_units(&[
                &organization.sibling,
                &organization.inner,
                &organization.sibling,
            ]),
            verdict: Verdict::Served(vec![2, 3]),
        },
        Row {
            case: "a restriction to an OU no account sits under",
            query: with_units(&[UNRELATED_OU]),
            verdict: Verdict::Served(Vec::new()),
        },
        Row {
            case: "a restriction and a filter together",
            query: Query {
                filters: Some(filter("RecommendedActionType", &[UPGRADE])),
                organizational_unit_ids: Some(vec![organization.outer.clone()]),
            },
            verdict: Verdict::Served(vec![2]),
        },
        Row {
            case: "a filter on the caller's own account, which no OU restriction names",
            query: with_filters(filter("AccountId", &[&caller])),
            verdict: Verdict::Served(vec![0, 4]),
        },
        Row {
            case: "a filter carrying no value to select on",
            query: with_filters(json!([{ "name": "AccountId", "values": [] }])),
            verdict: Verdict::Refused(constraint_report(
                "filters.1.member.values",
                MIN_LENGTH_REQUIREMENT,
            )),
        },
        Row {
            case: "the SECOND filter carrying no value",
            query: with_filters(json!([
                { "name": "RecommendedActionType", "values": [UPGRADE] },
                { "name": "AccountId", "values": [] },
            ])),
            verdict: Verdict::Refused(constraint_report(
                "filters.2.member.values",
                MIN_LENGTH_REQUIREMENT,
            )),
        },
        Row {
            // A refusable filter list is refused whatever else the query names,
            // and both operations name the same one refusal.
            case: "a value-less filter sent WITH an OU restriction",
            query: Query {
                filters: Some(json!([{ "name": "AccountId", "values": [] }])),
                organizational_unit_ids: Some(vec![organization.inner.clone()]),
            },
            verdict: Verdict::Refused(constraint_report(
                "filters.1.member.values",
                MIN_LENGTH_REQUIREMENT,
            )),
        },
    ]
}

/// The `recommendedActionId`s one `ListRecommendedActions` response reports, in
/// response order.
fn listed_ids(body: &Value) -> Vec<String> {
    member(body, "recommendedActions")
        .as_array()
        .unwrap_or_else(|| panic!("recommendedActions must be a list, got {body}"))
        .iter()
        .map(|action| {
            action
                .get("recommendedActionId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// The one aggregate row a `ListRecommendedActionSummaries` response reports, as
/// `(key, count, before, after, currency, mode)`.
fn aggregate_row(body: &Value, case: &str) -> (String, i64, f64, f64, String, String) {
    let rows = member(body, "recommendedActionSummaries")
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        rows.len(),
        1,
        "case {case:?}: the summary reports exactly one aggregate row, got {body}"
    );
    let total = rows[0].get("total").unwrap_or(&Value::Null);
    let estimate = total.get("estimatedMonthlySavings").unwrap_or(&Value::Null);
    (
        rows[0]
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        total
            .get("recommendedActionCount")
            .and_then(Value::as_i64)
            .unwrap_or(-1),
        estimate
            .get("beforeDiscountSavings")
            .and_then(Value::as_f64)
            .unwrap_or(f64::NAN),
        estimate
            .get("afterDiscountSavings")
            .and_then(Value::as_f64)
            .unwrap_or(f64::NAN),
        estimate
            .get("currency")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        estimate
            .get("savingsEstimationMode")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    )
}

/// The aggregate the actions at `expected` total up to: the count of all of
/// them, the sums of the estimates those of them carry, and the currency and
/// mode those estimates agree on — none, for a selection holding no estimate at
/// all, which reports no currency and the conservative before-discount mode.
fn expected_aggregate(
    actions: &[RecommendedAction],
    expected: &[usize],
) -> (i64, f64, f64, String, String) {
    let estimates: Vec<&EstimatedMonthlySavings> = expected
        .iter()
        .filter_map(|index| actions[*index].estimated_monthly_savings.as_ref())
        .collect();
    let before = estimates
        .iter()
        .map(|estimate| estimate.before_discount_savings)
        .sum();
    let after = estimates
        .iter()
        .map(|estimate| estimate.after_discount_savings)
        .sum();
    let (currency, mode) = if estimates.is_empty() {
        (String::new(), "BeforeDiscount".to_string())
    } else {
        ("USD".to_string(), "AfterDiscount".to_string())
    };
    (
        i64::try_from(expected.len()).expect("a small fixture set"),
        before,
        after,
        currency,
        mode,
    )
}

/// A router with the fixture's actions in its store and the fixture's
/// organization beside it, plus the actions and that organization.
fn seeded_emulator() -> (MultiServiceRouter, Vec<RecommendedAction>, Organization) {
    let (router, engine) = emulator_with_engine();
    let organization = seed_organization(&engine);
    let actions = fixture();
    record(&engine, actions.clone());
    (router, actions, organization)
}

/// The table drives every filter name the model declares, so it cannot fall
/// behind the model's value set.
#[tokio::test]
async fn the_table_spans_every_modelled_filter_name() {
    let (_router, _actions, organization) = seeded_emulator();
    let driven: BTreeSet<String> = rows(&organization)
        .iter()
        .filter_map(|row| row.query.filters.clone())
        .flat_map(|filters| filters.as_array().cloned().unwrap_or_default())
        .map(|filter| {
            filter
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    let modelled: BTreeSet<String> = RECOMMENDED_ACTION_FILTER_NAME_VALUES
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        driven, modelled,
        "case \"filter-name coverage\": the table must drive every modelled filter name, drove \
         {driven:?} against {modelled:?}"
    );
}

/// Both retrieval operations reach the SAME verdict on one query: the same
/// refusal, down to its message, or the same service of it.
#[tokio::test]
async fn both_action_operations_judge_one_selection_the_same_way() {
    let (router, _actions, organization) = seeded_emulator();

    for row in rows(&organization) {
        let mut answers: Vec<(u16, String, String)> = Vec::new();
        for operation in ACTION_OPERATIONS {
            let (status, body) = call(&router, operation, &row.query.request()).await;
            let case = format!("{} via {operation}", row.case);
            match &row.verdict {
                Verdict::Served(_) => assert_eq!(
                    status, 200,
                    "case {case:?}: an evaluable selection must be served, got {status} and {body}"
                ),
                Verdict::Refused(message) => {
                    assert_eq!(
                        status, 400,
                        "case {case:?}: expected HTTP 400, got {status} and {body}"
                    );
                    assert_eq!(
                        error_code(&body),
                        "InvalidParameterValueException",
                        "case {case:?}: expected InvalidParameterValueException, got {body}"
                    );
                    assert_eq!(
                        &error_message(&body),
                        message,
                        "case {case:?}: expected message {message:?}, got {:?}",
                        error_message(&body)
                    );
                }
            }
            answers.push((status, error_code(&body), error_message(&body)));
        }
        let case = row.case;
        assert_eq!(
            answers[0], answers[1],
            "case {case:?}: both recommended-action operations must judge one selection alike, \
             got {:?} from {} and {:?} from {}",
            answers[0], ACTION_OPERATIONS[0], answers[1], ACTION_OPERATIONS[1]
        );
    }
}

/// The aggregate counts and sums exactly the actions the listing reports, for
/// every query the selection spans: one selection, two projections of it.
#[tokio::test]
async fn both_action_operations_report_over_the_same_selected_actions() {
    let (router, actions, organization) = seeded_emulator();

    for row in rows(&organization) {
        let Verdict::Served(expected) = &row.verdict else {
            continue;
        };
        let case = row.case;
        let expected_ids: Vec<String> = expected
            .iter()
            .map(|index| {
                actions[*index]
                    .recommended_action_id
                    .clone()
                    .expect("a recorded action carries its id")
            })
            .collect();

        let (status, listed) = call(&router, ACTION_OPERATIONS[0], &row.query.request()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from {}, got {status} and {listed}",
            ACTION_OPERATIONS[0]
        );
        assert_eq!(
            listed_ids(&listed),
            expected_ids,
            "case {case:?}: the listing must report exactly the selected actions, in store order, \
             got {listed}"
        );

        let (status, summarised) = call(&router, ACTION_OPERATIONS[1], &row.query.request()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from {}, got {status} and {summarised}",
            ACTION_OPERATIONS[1]
        );
        let (key, count, before, after, currency, mode) = aggregate_row(&summarised, case);
        let (expected_count, expected_before, expected_after, expected_currency, expected_mode) =
            expected_aggregate(&actions, expected);
        assert_eq!(
            key, AGGREGATE_KEY,
            "case {case:?}: the aggregate row carries the fixed key, got {summarised}"
        );
        assert_eq!(
            count, expected_count,
            "case {case:?}: the aggregate must count the {} actions the listing reports, got \
             {count}",
            expected_ids.len()
        );
        // Summed floating point, compared far below the smallest amount any
        // fixture estimate carries.
        assert!(
            (before - expected_before).abs() < 1e-9,
            "case {case:?}: expected beforeDiscountSavings {expected_before}, got {before}"
        );
        assert!(
            (after - expected_after).abs() < 1e-9,
            "case {case:?}: expected afterDiscountSavings {expected_after}, got {after}"
        );
        assert_eq!(
            currency, expected_currency,
            "case {case:?}: expected currency {expected_currency:?}, got {currency:?}"
        );
        assert_eq!(
            mode, expected_mode,
            "case {case:?}: expected savingsEstimationMode {expected_mode:?}, got {mode:?}"
        );
    }
}

/// A walk of the listing continues under ANOTHER spelling of one OU restriction
/// — the restriction being read by membership, in the one home both operations
/// read it through — and is refused under a restriction that really is
/// different.
#[tokio::test]
async fn a_walk_continues_under_another_spelling_of_one_restriction() {
    let (router, actions, organization) = seeded_emulator();
    let selected = [&organization.inner, &organization.sibling];
    let expected_ids: Vec<String> = [2usize, 3]
        .iter()
        .map(|index| {
            actions[*index]
                .recommended_action_id
                .clone()
                .expect("a recorded action carries its id")
        })
        .collect();

    let first = call(
        &router,
        ACTION_OPERATIONS[0],
        &json!({
            "maxResults": 1,
            "organizationalUnitIds": [selected[0], selected[1]],
        }),
    )
    .await;
    assert_eq!(
        first.0, 200,
        "case \"first page\": expected HTTP 200, got {} and {}",
        first.0, first.1
    );
    assert_eq!(
        listed_ids(&first.1),
        expected_ids[..1],
        "case \"first page\": expected the first selected action, got {}",
        first.1
    );
    let token = first
        .1
        .get("nextToken")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert!(
        !token.is_empty(),
        "case \"first page\": a truncated page carries a nextToken, got {}",
        first.1
    );

    // The same restriction, reordered and carrying a repeat: one selection, so
    // the walk continues.
    let resumed = call(
        &router,
        ACTION_OPERATIONS[0],
        &json!({
            "maxResults": 1,
            "organizationalUnitIds": [selected[1], selected[0], selected[1]],
            "nextToken": token,
        }),
    )
    .await;
    assert_eq!(
        resumed.0, 200,
        "case \"resumed under another spelling\": expected HTTP 200, got {} and {}",
        resumed.0, resumed.1
    );
    assert_eq!(
        listed_ids(&resumed.1),
        expected_ids[1..],
        "case \"resumed under another spelling\": expected the next selected action, got {}",
        resumed.1
    );

    // A restriction that really is different is another selection, so the token
    // is one that walk never issued.
    let elsewhere = call(
        &router,
        ACTION_OPERATIONS[0],
        &json!({
            "maxResults": 1,
            "organizationalUnitIds": [selected[0]],
            "nextToken": first
                .1
                .get("nextToken")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        }),
    )
    .await;
    assert_eq!(
        elsewhere.0, 400,
        "case \"resumed under a different restriction\": expected HTTP 400, got {} and {}",
        elsewhere.0, elsewhere.1
    );
    assert_eq!(
        error_code(&elsewhere.1),
        "InvalidParameterValueException",
        "case \"resumed under a different restriction\": expected \
         InvalidParameterValueException, got {}",
        elsewhere.1
    );
}
