// SPDX-License-Identifier: CC0-1.0

//! `ListHookResults` filtered by the CATEGORY of the Hook that was invoked, over the
//! awsQuery wire.
//!
//! The rule every case here holds the service to: **a Hook invocation result carries the
//! category of the Hook it is an invocation of, so every summary reports that category from
//! the record, and `HookCategory` selects the recorded invocations carrying it — alone
//! ("Returns summaries for the specified category") or together with a change-set target
//! ("Returns summaries for the specified category and change set") — while a request
//! combining it with `TypeArn`, with `Status` or with any other target is refused rather
//! than served by ignoring a member.**
//!
//! The table is one row per supported category form, over seeded records spanning both
//! categories, two change sets, three target types (one of them not a filterable one) and
//! two Regions, so each row's expected ids distinguish its filter from every other.
//!
//! The store's WRITER is a Hook INVOCATION, which nothing in this emulator performs (see
//! `state::hook_results`), so the records are seeded straight into the store, the same
//! device `hook_result_invocations.rs` uses. Every READ goes through the real request path
//! (form-encoded body in, XML envelope out), so what is asserted is what a client sees.

use std::time::{Duration, SystemTime};

use service_com_amazonaws_cloudformation_cloudformation::state::hook_results::{
    hook_category, hook_status, target_type, StoredHookResult,
};
use service_com_amazonaws_cloudformation_cloudformation::state::registry::{
    registry_type, type_arn,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::stack_lifecycle::{
    call, member, router_with_engine, store, xml_text, xml_texts, ACCOUNT_ID, REGION,
};

/// The Region whose record holds a read to the Region it was signed for.
const OTHER_REGION: &str = "us-west-2";

/// A Hook Amazon Web Services manages, and one the account activated: the two the seeded
/// invocations belong to. `HookTypeName` is `@length(10..196)`, which both satisfy.
const MANAGED_HOOK: &str = "AWS::Sample::ManagedHook";
const CUSTOM_HOOK: &str = "MyCompany::Custom::GuardHook";

/// The version of the Hook that was invoked (`HookTypeVersionId`,
/// `@pattern("^[A-Za-z0-9-]+$")`).
const VERSION_ID: &str = "00000001";

/// A `HookInvocationId`: `@length(36..36)` in the 8-4-4-4-12 lowercase-hex form, built from
/// an index so a case can name the record it expects.
fn hook_result_id(index: usize) -> String {
    format!("00000000-0000-4000-8000-{index:012}")
}

/// The ARN of a change set, which is what `TargetId` carries for a change-set target: "For
/// change sets, this is the change set ARN."
fn change_set_arn(name: &str) -> String {
    format!(
        "arn:aws:cloudformation:{REGION}:{ACCOUNT_ID}:changeSet/{name}/{}",
        hook_result_id(9)
    )
}

/// A stack's ARN, for the record whose target type is one no request may filter on.
fn stack_arn(name: &str) -> String {
    format!(
        "arn:aws:cloudformation:{REGION}:{ACCOUNT_ID}:stack/{name}/{}",
        hook_result_id(8)
    )
}

/// The `HookRequestToken` a Cloud Control API operation answers, which is what `TargetId`
/// carries for a `CLOUD_CONTROL` target.
const CLOUD_CONTROL_TOKEN: &str = "11111111-2222-4333-8444-555555555555";

/// One instant per record, so no two records share an invocation time.
fn invoked_at(index: usize) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + index as u64)
}

/// The change set two of the seeded invocations were recorded against.
const AUDITED_CHANGE_SET: &str = "audited-change-set";
/// Another change set, so a category-and-target row is narrower than the category alone.
const OTHER_CHANGE_SET: &str = "other-change-set";

/// One seeded record: its index, the Hook and category it belongs to, and the target it was
/// invoked against.
struct Seed {
    index: usize,
    region: &'static str,
    type_name: &'static str,
    hook_category: &'static str,
    target_type: &'static str,
    target_id: String,
}

/// The invocations this suite's table is written against, in the order they were recorded:
/// both categories against one change set, each category against a second target, and one
/// record in another Region.
fn seeds() -> Vec<Seed> {
    vec![
        Seed {
            index: 1,
            region: REGION,
            type_name: MANAGED_HOOK,
            hook_category: hook_category::MANAGED,
            target_type: target_type::CHANGE_SET,
            target_id: change_set_arn(AUDITED_CHANGE_SET),
        },
        Seed {
            index: 2,
            region: REGION,
            type_name: CUSTOM_HOOK,
            hook_category: hook_category::CUSTOM,
            target_type: target_type::CHANGE_SET,
            target_id: change_set_arn(AUDITED_CHANGE_SET),
        },
        Seed {
            index: 3,
            region: REGION,
            type_name: MANAGED_HOOK,
            hook_category: hook_category::MANAGED,
            target_type: target_type::CHANGE_SET,
            target_id: change_set_arn(OTHER_CHANGE_SET),
        },
        Seed {
            index: 4,
            region: REGION,
            type_name: CUSTOM_HOOK,
            hook_category: hook_category::CUSTOM,
            target_type: target_type::CLOUD_CONTROL,
            target_id: CLOUD_CONTROL_TOKEN.to_string(),
        },
        // A target type no request may filter on, so only a category or the unfiltered read
        // reports it.
        Seed {
            index: 5,
            region: REGION,
            type_name: MANAGED_HOOK,
            hook_category: hook_category::MANAGED,
            target_type: target_type::STACK,
            target_id: stack_arn("hooked"),
        },
        // Another Region's record, of the same category and the same target id as the first.
        Seed {
            index: 6,
            region: OTHER_REGION,
            type_name: MANAGED_HOOK,
            hook_category: hook_category::MANAGED,
            target_type: target_type::CHANGE_SET,
            target_id: change_set_arn(AUDITED_CHANGE_SET),
        },
    ]
}

/// One seed as the record the store holds.
fn stored(seed: &Seed) -> StoredHookResult {
    StoredHookResult::new(
        hook_result_id(seed.index),
        seed.region,
        seed.type_name,
        type_arn(seed.region, registry_type::HOOK, seed.type_name),
        VERSION_ID,
        seed.hook_category,
        hook_status::COMPLETE_SUCCEEDED,
        seed.target_type,
        seed.target_id.clone(),
        invoked_at(seed.index),
    )
}

/// The router with every seeded record already in its store.
fn router_with_seeded_results() -> MultiServiceRouter {
    let (router, engine) = router_with_engine();
    {
        let state = store(&engine);
        let mut held = state.lock();
        for seed in seeds() {
            held.record_hook_result(stored(&seed));
        }
    }
    router
}

/// The `HookResultId`s one response reports, in the order it reports them.
fn reported_ids(body: &str) -> Vec<String> {
    xml_texts(body, "HookResultId")
}

/// One row of the supported-form table: the case name, the request's members, and the
/// indexes of the seeded records the response must report.
type Row = (&'static str, Vec<(String, String)>, Vec<usize>);

/// The rows: `HookCategory` alone, and `HookCategory` with a change-set target, for each of
/// the two categories the model admits.
fn rows() -> Vec<Row> {
    vec![
        (
            "HookCategory only: the managed Hooks' invocations",
            vec![member("HookCategory", hook_category::MANAGED)],
            vec![1, 3, 5],
        ),
        (
            "HookCategory only: the custom Hooks' invocations",
            vec![member("HookCategory", hook_category::CUSTOM)],
            vec![2, 4],
        ),
        (
            "HookCategory with a CHANGE_SET target: the managed one of that change set",
            vec![
                member("HookCategory", hook_category::MANAGED),
                member("TargetType", target_type::CHANGE_SET),
                member("TargetId", &change_set_arn(AUDITED_CHANGE_SET)),
            ],
            vec![1],
        ),
        (
            "HookCategory with a CHANGE_SET target: the custom one of that change set",
            vec![
                member("HookCategory", hook_category::CUSTOM),
                member("TargetType", target_type::CHANGE_SET),
                member("TargetId", &change_set_arn(AUDITED_CHANGE_SET)),
            ],
            vec![2],
        ),
        (
            "HookCategory with a CHANGE_SET target: the other change set's managed one",
            vec![
                member("HookCategory", hook_category::MANAGED),
                member("TargetType", target_type::CHANGE_SET),
                member("TargetId", &change_set_arn(OTHER_CHANGE_SET)),
            ],
            vec![3],
        ),
        (
            "HookCategory with a CHANGE_SET target: a category that change set holds none of",
            vec![
                member("HookCategory", hook_category::CUSTOM),
                member("TargetType", target_type::CHANGE_SET),
                member("TargetId", &change_set_arn(OTHER_CHANGE_SET)),
            ],
            vec![],
        ),
        (
            "HookCategory with a CHANGE_SET target: a change set never invoked against",
            vec![
                member("HookCategory", hook_category::MANAGED),
                member("TargetType", target_type::CHANGE_SET),
                member("TargetId", &change_set_arn("never-hooked-change-set")),
            ],
            vec![],
        ),
    ]
}

#[tokio::test]
async fn each_supported_category_form_reports_the_invocations_it_names() {
    let router = router_with_seeded_results();

    for (case, members, expected) in rows() {
        let expected_ids: Vec<String> = expected.iter().copied().map(hook_result_id).collect();
        let (status, body) = call(&router, "ListHookResults", &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} {body}"
        );
        assert_eq!(
            reported_ids(&body),
            expected_ids,
            "case {case:?}: expected {expected_ids:?}, got {body}"
        );
        assert_eq!(
            xml_text(&body, "NextToken"),
            None,
            "case {case:?}: one page holds every match, so no NextToken, got {body}"
        );

        // The read reports, it does not consume: the same request answers the same records
        // the second time.
        let (status, again) = call(&router, "ListHookResults", &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 on the repeat read, got {status} {again}"
        );
        assert_eq!(
            reported_ids(&again),
            expected_ids,
            "case {case:?}: the repeat read must report {expected_ids:?}, got {again}"
        );
    }
}

#[tokio::test]
async fn every_summary_reports_the_category_of_its_own_record() {
    let router = router_with_seeded_results();

    // Each summary's category is the one its record carries, under the unfiltered read and
    // under each filter — including the target form, which withholds two OTHER members and
    // not this one.
    let forms: Vec<(&str, Vec<(String, String)>)> = vec![
        ("the unfiltered read", vec![]),
        (
            "the Hook form",
            vec![member(
                "TypeArn",
                &type_arn(REGION, registry_type::HOOK, MANAGED_HOOK),
            )],
        ),
        (
            "the target form",
            vec![
                member("TargetType", target_type::CHANGE_SET),
                member("TargetId", &change_set_arn(AUDITED_CHANGE_SET)),
            ],
        ),
        (
            "the category form",
            vec![member("HookCategory", hook_category::CUSTOM)],
        ),
    ];

    for (case, members) in forms {
        let (status, body) = call(&router, "ListHookResults", &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} {body}"
        );
        let reported: Vec<(String, String)> = reported_ids(&body)
            .into_iter()
            .zip(xml_texts(&body, "HookCategory"))
            .collect();
        assert_eq!(
            reported.len(),
            reported_ids(&body).len(),
            "case {case:?}: every summary reports a HookCategory, got {body}"
        );
        assert!(
            !reported.is_empty(),
            "case {case:?}: the form must select at least one record, got {body}"
        );
        for (id, category) in &reported {
            let expected = seeds()
                .into_iter()
                .find(|seed| &hook_result_id(seed.index) == id)
                .map(|seed| seed.hook_category)
                .unwrap_or_else(|| panic!("case {case:?}: unknown HookResultId {id:?}"));
            assert_eq!(
                category, expected,
                "case {case:?}: record {id:?} carries {expected:?}, got {category:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_two_categories_partition_the_recorded_invocations() {
    let router = router_with_seeded_results();

    // The categories are exhaustive and disjoint: each record is in exactly one of them, so
    // the two filtered reads together are the unfiltered one, in the same order.
    let (status, unfiltered) = call(&router, "ListHookResults", &[]).await;
    assert_eq!(
        status, 200,
        "case \"the unfiltered read\": expected 200, got {status} {unfiltered}"
    );
    let all = reported_ids(&unfiltered);

    let mut partitioned: Vec<String> = Vec::new();
    for category in [hook_category::MANAGED, hook_category::CUSTOM] {
        let (status, body) =
            call(&router, "ListHookResults", &[member("HookCategory", category)]).await;
        assert_eq!(
            status, 200,
            "case {category:?}: expected 200, got {status} {body}"
        );
        let ids = reported_ids(&body);
        assert!(
            ids.iter().all(|id| all.contains(id)),
            "case {category:?}: every id it reports is one the unfiltered read reports, got \
             {ids:?} against {all:?}"
        );
        partitioned.extend(ids);
    }

    let mut sorted_partitioned = partitioned.clone();
    sorted_partitioned.sort();
    let mut sorted_all = all.clone();
    sorted_all.sort();
    assert_eq!(
        sorted_partitioned, sorted_all,
        "case \"the two categories together\": expected {sorted_all:?}, got \
         {sorted_partitioned:?}"
    );
}

#[tokio::test]
async fn a_category_filter_the_operation_does_not_support_is_refused() {
    let router = router_with_seeded_results();
    let managed_hook = type_arn(REGION, registry_type::HOOK, MANAGED_HOOK);

    // `HookCategory` "can be used alone or with a CHANGE_SET target" and "can't be used with
    // TypeArn or Status", so every other combination carrying it is refused — and a value
    // outside the modelled enum never reaches the handler at all.
    let cases: Vec<(&str, Vec<(String, String)>)> = vec![
        (
            "HookCategory with TypeArn",
            vec![
                member("HookCategory", hook_category::MANAGED),
                member("TypeArn", &managed_hook),
            ],
        ),
        (
            "HookCategory with Status",
            vec![
                member("HookCategory", hook_category::MANAGED),
                member("Status", hook_status::COMPLETE_SUCCEEDED),
            ],
        ),
        (
            "HookCategory with TypeArn and Status",
            vec![
                member("HookCategory", hook_category::CUSTOM),
                member("TypeArn", &managed_hook),
                member("Status", hook_status::COMPLETE_SUCCEEDED),
            ],
        ),
        (
            "HookCategory with a CLOUD_CONTROL target",
            vec![
                member("HookCategory", hook_category::CUSTOM),
                member("TargetType", target_type::CLOUD_CONTROL),
                member("TargetId", CLOUD_CONTROL_TOKEN),
            ],
        ),
        (
            "HookCategory with a STACK target, which is not a supported filter option",
            vec![
                member("HookCategory", hook_category::MANAGED),
                member("TargetType", target_type::STACK),
                member("TargetId", &stack_arn("hooked")),
            ],
        ),
        (
            "HookCategory with a target type but no target id",
            vec![
                member("HookCategory", hook_category::MANAGED),
                member("TargetType", target_type::CHANGE_SET),
            ],
        ),
        (
            "HookCategory with a target id but no target type",
            vec![
                member("HookCategory", hook_category::MANAGED),
                member("TargetId", &change_set_arn(AUDITED_CHANGE_SET)),
            ],
        ),
        (
            "a HookCategory outside the modelled enum",
            vec![member("HookCategory", "NOT_A_REAL_CATEGORY")],
        ),
    ];

    for (case, members) in cases {
        let (status, body) = call(&router, "ListHookResults", &members).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} {body}"
        );
        assert_eq!(
            xml_text(&body, "Code").as_deref(),
            Some("ValidationError"),
            "case {case:?}: expected ValidationError, got {body}"
        );
        // A refusal says which members are at fault, because that is all the caller has to
        // fix the request from.
        let message = xml_text(&body, "Message").unwrap_or_default();
        assert!(
            !message.is_empty(),
            "case {case:?}: a refusal carries a message, got {body}"
        );
    }

    // Refusing the combination leaves the store alone: the supported reads still report
    // every record afterwards.
    let (status, body) = call(&router, "ListHookResults", &[]).await;
    assert_eq!(
        status, 200,
        "case \"after the refusals\": expected 200, got {status} {body}"
    );
    assert_eq!(
        reported_ids(&body).len(),
        seeds().iter().filter(|seed| seed.region == REGION).count(),
        "case \"after the refusals\": every record this Region holds, got {body}"
    );
}

#[tokio::test]
async fn the_category_forms_name_the_target_only_when_the_request_does() {
    let router = router_with_seeded_results();

    // `TargetId` and `TargetType` on the response report "the unique identifier of the Hook
    // invocation target" and "the target type" — the target the response is about, which the
    // category-alone form does not name.
    let (status, category_only) = call(
        &router,
        "ListHookResults",
        &[member("HookCategory", hook_category::CUSTOM)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the category form\": expected 200, got {status} {category_only}"
    );
    let summaries = reported_ids(&category_only).len();
    assert_eq!(
        xml_texts(&category_only, "TargetId").len(),
        summaries,
        "case \"the category form\": one TargetId per summary and none echoed, got \
         {category_only}"
    );
    assert_eq!(
        xml_texts(&category_only, "InvokedAt").len(),
        summaries,
        "case \"the category form\": it names no target, so every summary reports InvokedAt, \
         got {category_only}"
    );

    // With a change-set target it does name one, and the two members the model makes
    // conditional on the target filters are withheld.
    let audited = change_set_arn(AUDITED_CHANGE_SET);
    let (status, with_target) = call(
        &router,
        "ListHookResults",
        &[
            member("HookCategory", hook_category::MANAGED),
            member("TargetType", target_type::CHANGE_SET),
            member("TargetId", &audited),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the category and target form\": expected 200, got {status} {with_target}"
    );
    let targeted = reported_ids(&with_target).len();
    assert_eq!(
        xml_texts(&with_target, "TargetId").len(),
        targeted + 1,
        "case \"the category and target form\": the response echoes TargetId beside each \
         summary's, got {with_target}"
    );
    assert_eq!(
        xml_text(&with_target, "TargetType").as_deref(),
        Some(target_type::CHANGE_SET),
        "case \"the category and target form\": the response echoes the target type, got \
         {with_target}"
    );
    for tag in ["InvokedAt", "HookExecutionTarget"] {
        assert_eq!(
            xml_text(&with_target, tag),
            None,
            "case \"the category and target form\": {tag} is withheld, got {with_target}"
        );
    }
}
