// SPDX-License-Identifier: CC0-1.0

//! `ListStackRefactors`, end to end over the awsQuery wire: "all account stack refactor
//! operations and their statuses", answered from the records the account's own calls wrote.
//!
//! The rule under test: the listing reports ONE `StackRefactorSummary` per stack refactor
//! record of the Region the request was signed for, every member read off that record — the id
//! it is addressed by, the description it was created with, and the creation and execution
//! statuses beside the reason each one carries — narrowed to the execution status codes
//! `ExecutionStatusFilter` names (all of them when it names none), carried one bounded page at
//! a time as large as `MaxResults` asks for, and the read leaves every record as the next
//! caller finds it.
//!
//! Three tables span that class rather than one recorded case:
//!
//! 1. **What a summary reports.** Refactors with a description and without, one whose creation
//!    COMPLETED, one whose creation FAILED with the reason it could not be carried out, and
//!    one that was EXECUTED — each summary held to the record `DescribeStackRefactor` reads
//!    back, and a refactor another Region holds reported by neither Region's listing but its
//!    own.
//! 2. **The filter.** Every value the model's `StackRefactorExecutionStatus` carries, asked
//!    for on its own, two codes asked for together, and no filter at all: the listing is
//!    exactly the refactors whose execution status the request named. A value the enum does not
//!    carry is refused 400 `ValidationError`.
//! 3. **The page.** `MaxResults` at each published bound and between them, walked to the end
//!    through the `NextToken` each page hands out: every refactor is seen exactly once, no page
//!    is larger than what was asked for, and a token only comes back while refactors remain. A
//!    `MaxResults` past either published bound, and a `NextToken` this service never issued,
//!    are refused.
//!
//! Nothing here waits out a span: every wait polls for the CONDITION — a record whose creation
//! or execution has concluded — under the harness's own generous deadline.

use std::time::Instant;

use service_com_amazonaws_cloudformation_cloudformation::ops::types::STACK_REFACTOR_EXECUTION_STATUS_VALUES;
use service_com_amazonaws_cloudformation_cloudformation::state::stack_refactors as refactors;
use service_com_amazonaws_cloudformation_cloudformation::state::PAGE_SIZE;
use smithy_server_runtime::MultiServiceRouter;

use crate::generated_templates::error_code;
use crate::harness::{SETTLE_DEADLINE, SETTLE_POLL_INTERVAL};
use crate::stack_lifecycle::{call_in, list_members, member, router, xml_text, REGION};
use crate::stack_refactors::{NO_RESOURCES, ONE_TOPIC};

/// A second Region, for the case that pins a refactor's summary to the Region its create was
/// signed for.
const OTHER_REGION: &str = "us-west-2";

/// `CreateStackRefactor` signed for one Region, over ONE stack definition and no move.
///
/// The shared builder beside it (`stack_refactors.rs`) signs every create for [`REGION`], and
/// what these tables need is the same request signed for another Region too, so the one
/// definition each row submits is spelled here. A refactor over a stack this Region holds none
/// of is what keeps the tables cheap: whether its creation can be carried out at all is then
/// decided by `EnableStackCreation` alone ("determines if a new stack is created with the
/// refactor"), with no stack to deploy first.
async fn create_refactor_in(
    router: &MultiServiceRouter,
    region: &str,
    description: Option<&str>,
    enable_stack_creation: bool,
    stack_name: &str,
    template_body: &str,
) -> (u16, String) {
    let mut members = vec![
        member("EnableStackCreation", &enable_stack_creation.to_string()),
        member("StackDefinitions.member.1.StackName", stack_name),
        member("StackDefinitions.member.1.TemplateBody", template_body),
    ];
    if let Some(description) = description {
        members.push(member("Description", description));
    }
    call_in(router, region, "CreateStackRefactor", &members).await
}

/// [`create_refactor_in`] for [`REGION`], answering the `StackRefactorId` it minted.
async fn created_refactor(
    router: &MultiServiceRouter,
    case: &str,
    description: Option<&str>,
    enable_stack_creation: bool,
    stack_name: &str,
    template_body: &str,
) -> String {
    let (code, body) = create_refactor_in(
        router,
        REGION,
        description,
        enable_stack_creation,
        stack_name,
        template_body,
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStackRefactor must answer 200, got {code} {body}"
    );
    xml_text(&body, "StackRefactorId")
        .unwrap_or_else(|| panic!("case {case:?}: expected a StackRefactorId, got {body}"))
}

/// `ListStackRefactors` signed for one Region, with whatever members the case submits.
async fn list_stack_refactors_in(
    router: &MultiServiceRouter,
    region: &str,
    members: &[(String, String)],
) -> (u16, String) {
    call_in(router, region, "ListStackRefactors", members).await
}

/// [`list_stack_refactors_in`] for [`REGION`], asserted to be served.
async fn listed(router: &MultiServiceRouter, case: &str, members: &[(String, String)]) -> String {
    let (code, body) = list_stack_refactors_in(router, REGION, members).await;
    assert_eq!(
        code, 200,
        "case {case:?}: ListStackRefactors must answer 200, got {code} {body}"
    );
    body
}

/// `ExecuteStackRefactor` for one refactor, by the id its create answered.
async fn execute_refactor(router: &MultiServiceRouter, case: &str, stack_refactor_id: &str) {
    let (code, body) = call_in(
        router,
        REGION,
        "ExecuteStackRefactor",
        &[member("StackRefactorId", stack_refactor_id)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: ExecuteStackRefactor must answer 200, got {code} {body}"
    );
}

/// One `ExecutionStatusFilter` as the awsQuery list spelling an SDK sends
/// (`ExecutionStatusFilter.member.1`).
fn filter_members(codes: &[&str]) -> Vec<(String, String)> {
    codes
        .iter()
        .enumerate()
        .map(|(index, code)| {
            member(
                &format!("ExecutionStatusFilter.member.{}", index + 1),
                code,
            )
        })
        .collect()
}

/// One `StackRefactorSummary`, as the response reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Summary {
    stack_refactor_id: String,
    description: Option<String>,
    status: Option<String>,
    status_reason: Option<String>,
    execution_status: Option<String>,
    execution_status_reason: Option<String>,
}

/// The summaries one answer carries, in the order it reports them.
fn summaries(body: &str) -> Vec<Summary> {
    list_members(body, "StackRefactorSummaries")
        .iter()
        .map(|entry| Summary {
            stack_refactor_id: xml_text(entry, "StackRefactorId").unwrap_or_default(),
            description: xml_text(entry, "Description"),
            status: xml_text(entry, "Status"),
            status_reason: xml_text(entry, "StatusReason"),
            execution_status: xml_text(entry, "ExecutionStatus"),
            execution_status_reason: xml_text(entry, "ExecutionStatusReason"),
        })
        .collect()
}

/// The ids of a list of summaries, in the order they were reported.
fn ids(listed: &[Summary]) -> Vec<String> {
    listed
        .iter()
        .map(|summary| summary.stack_refactor_id.clone())
        .collect()
}

/// What `DescribeStackRefactor` reports for one refactor, as the same value a summary is read
/// into — so a summary and the record's own read can be compared member by member.
async fn described(router: &MultiServiceRouter, case: &str, stack_refactor_id: &str) -> Summary {
    let (code, body) = call_in(
        router,
        REGION,
        "DescribeStackRefactor",
        &[member("StackRefactorId", stack_refactor_id)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: DescribeStackRefactor must answer 200, got {code} {body}"
    );
    Summary {
        stack_refactor_id: xml_text(&body, "StackRefactorId").unwrap_or_default(),
        description: xml_text(&body, "Description"),
        status: xml_text(&body, "Status"),
        status_reason: xml_text(&body, "StatusReason"),
        execution_status: xml_text(&body, "ExecutionStatus"),
        execution_status_reason: xml_text(&body, "ExecutionStatusReason"),
    }
}

/// Whether a summary reports work still in flight: a creation that has not concluded, or an
/// execution that has not.
fn in_flight(summary: &Summary) -> bool {
    summary.status.as_deref() == Some(refactors::status::CREATE_IN_PROGRESS)
        || summary.execution_status.as_deref() == Some(refactors::execution_status::EXECUTE_IN_PROGRESS)
}

/// The listing of [`REGION`], read once every id in `awaiting` reports a conclusion.
///
/// A refactor's creation and its execution each conclude at an INSTANT this service records, so
/// what this waits for is that conclusion appearing — never a span — under the harness's own
/// generous deadline.
async fn listed_once_concluded(
    router: &MultiServiceRouter,
    case: &str,
    awaiting: &[String],
) -> Vec<Summary> {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let body = listed(router, case, &[]).await;
        let reported = summaries(&body);
        let unconcluded: Vec<&Summary> = awaiting
            .iter()
            .filter_map(|id| {
                reported
                    .iter()
                    .find(|summary| &summary.stack_refactor_id == id)
            })
            .filter(|summary| in_flight(summary))
            .collect();
        let all_reported = awaiting.iter().all(|id| {
            reported
                .iter()
                .any(|summary| &summary.stack_refactor_id == id)
        });
        if all_reported && unconcluded.is_empty() {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected every refactor to conclude, still in flight: \
             {unconcluded:?}, reported {reported:?}"
        );
        tokio::time::sleep(SETTLE_POLL_INTERVAL).await;
    }
}

/// One row of the summary table.
struct SummaryCase {
    case: &'static str,
    description: Option<&'static str>,
    /// "Determines if a new stack is created with the refactor": without it, a refactor over a
    /// stack this Region holds none of cannot be carried out.
    enable_stack_creation: bool,
    /// The stack the one definition names, which this Region holds no stack of.
    stack_name: &'static str,
    template_body: &'static str,
    /// Whether the row EXECUTES its refactor once the creation has concluded.
    execute: bool,
    status: &'static str,
    execution_status: &'static str,
    /// Whether the record's `StatusReason` has to name the stack the refactor could not be
    /// carried out over, or carry nothing at all.
    status_reason_names_the_stack: bool,
}

/// The rows of the summary table: a description and none, a creation that completed and one
/// that failed, and an execution that concluded.
fn summary_cases() -> Vec<SummaryCase> {
    vec![
        SummaryCase {
            case: "a refactor that can be carried out, with a description",
            description: Some("split the topic out into its own stack"),
            enable_stack_creation: true,
            stack_name: "listing-fresh",
            template_body: ONE_TOPIC,
            execute: false,
            status: refactors::status::CREATE_COMPLETE,
            execution_status: refactors::execution_status::AVAILABLE,
            status_reason_names_the_stack: false,
        },
        SummaryCase {
            case: "a refactor created without a description",
            description: None,
            enable_stack_creation: true,
            stack_name: "listing-plain",
            template_body: NO_RESOURCES,
            execute: false,
            status: refactors::status::CREATE_COMPLETE,
            execution_status: refactors::execution_status::AVAILABLE,
            status_reason_names_the_stack: false,
        },
        SummaryCase {
            // The stack the refactor names does not exist and the request did not ask for one
            // to be created, so the creation concludes failed with the reason it could not be
            // carried out — and leaves nothing executable.
            case: "a refactor whose creation failed",
            description: Some("refactor a stack that is not there"),
            enable_stack_creation: false,
            stack_name: "listing-absent",
            template_body: ONE_TOPIC,
            execute: false,
            status: refactors::status::CREATE_FAILED,
            execution_status: refactors::execution_status::UNAVAILABLE,
            status_reason_names_the_stack: true,
        },
        SummaryCase {
            case: "a refactor that was executed",
            description: Some("carry the refactor out"),
            enable_stack_creation: true,
            stack_name: "listing-executed",
            template_body: NO_RESOURCES,
            execute: true,
            status: refactors::status::CREATE_COMPLETE,
            execution_status: refactors::execution_status::EXECUTE_COMPLETE,
            status_reason_names_the_stack: false,
        },
    ]
}

/// The listing reports one summary per refactor of its OWN Region, with every member read off
/// the record `DescribeStackRefactor` reads back, and reading it changes nothing.
#[tokio::test]
async fn the_listing_reports_each_refactor_of_its_region_as_its_record_stands() {
    let router = router();
    let rows = summary_cases();

    // Every refactor of this Region, created in the order the table states them: a refactor is
    // a record of its own, so the listing is the set of records this account and Region holds.
    let mut minted: Vec<String> = Vec::new();
    for row in &rows {
        minted.push(
            created_refactor(
                &router,
                row.case,
                row.description,
                row.enable_stack_creation,
                row.stack_name,
                row.template_body,
            )
            .await,
        );
    }
    // A refactor ANOTHER Region holds, created the same way: a refactor belongs to the Region
    // its own call was signed for.
    let (code, body) = create_refactor_in(
        &router,
        OTHER_REGION,
        Some("a refactor of another Region"),
        true,
        "listing-elsewhere",
        NO_RESOURCES,
    )
    .await;
    assert_eq!(
        code, 200,
        "case \"another Region's refactor\": CreateStackRefactor must answer 200, got {code} \
         {body}"
    );
    let elsewhere = xml_text(&body, "StackRefactorId").unwrap_or_else(|| {
        panic!("case \"another Region's refactor\": expected a StackRefactorId, got {body}")
    });

    // The creations first, then the one execution the table asks for: a refactor is executable
    // only once its creation has concluded and left a plan.
    listed_once_concluded(&router, "every creation", &minted).await;
    let mut executed: Vec<String> = Vec::new();
    for (row, id) in rows.iter().zip(&minted) {
        if row.execute {
            execute_refactor(&router, row.case, id).await;
            executed.push(id.clone());
        }
    }
    let reported = listed_once_concluded(&router, "every execution", &executed).await;

    // Exactly the refactors of this Region, in the order the account created them.
    assert_eq!(
        ids(&reported),
        minted,
        "case \"the listing of one Region\": expected the refactors of {REGION} in creation \
         order, got {reported:?}"
    );

    for (row, id) in rows.iter().zip(&minted) {
        let case = row.case;
        let summary = reported
            .iter()
            .find(|summary| &summary.stack_refactor_id == id)
            .unwrap_or_else(|| panic!("case {case:?}: expected a summary for {id}, got {reported:?}"));
        assert_eq!(
            summary.status.as_deref(),
            Some(row.status),
            "case {case:?}: expected Status {:?}, got {:?}",
            row.status,
            summary.status
        );
        assert_eq!(
            summary.execution_status.as_deref(),
            Some(row.execution_status),
            "case {case:?}: expected ExecutionStatus {:?}, got {:?}",
            row.execution_status,
            summary.execution_status
        );
        assert_eq!(
            summary.description.as_deref(),
            row.description,
            "case {case:?}: expected Description {:?}, got {:?}",
            row.description,
            summary.description
        );
        if row.status_reason_names_the_stack {
            let reason = summary.status_reason.clone().unwrap_or_default();
            assert!(
                reason.contains(row.stack_name),
                "case {case:?}: expected a StatusReason naming {:?}, got {reason:?}",
                row.stack_name
            );
        } else {
            assert_eq!(
                summary.status_reason, None,
                "case {case:?}: expected no StatusReason, got {:?}",
                summary.status_reason
            );
        }
        // The summary and the record's own read are one record: what the listing reports is
        // what `DescribeStackRefactor` reports for the same id.
        let record = described(&router, case, id).await;
        assert_eq!(
            summary, &record,
            "case {case:?}: expected the summary to report the record \
             DescribeStackRefactor reads, got {summary:?} against {record:?}"
        );
    }

    // Neither Region reports the other's refactor, and each reports its own.
    assert!(
        !ids(&reported).contains(&elsewhere),
        "case \"another Region's refactor\": expected {elsewhere} to be absent from {REGION}, \
         got {reported:?}"
    );
    let (code, body) = list_stack_refactors_in(&router, OTHER_REGION, &[]).await;
    assert_eq!(
        code, 200,
        "case \"the listing of the other Region\": expected 200, got {code} {body}"
    );
    assert_eq!(
        ids(&summaries(&body)),
        vec![elsewhere.clone()],
        "case \"the listing of the other Region\": expected only {elsewhere}, got {body}"
    );

    // A read changes nothing a later caller sees: the same listing, twice.
    let again = summaries(&listed(&router, "a second listing", &[]).await);
    assert_eq!(
        again, reported,
        "case \"a second listing\": expected the listing to be unchanged, got {again:?} after \
         {reported:?}"
    );
}

/// `ExecutionStatusFilter` narrows the listing to the execution status codes it names, and a
/// request that names none lists them all.
#[tokio::test]
async fn the_execution_status_filter_narrows_the_listing_to_the_codes_it_names() {
    let router = router();

    // A store holding refactors in three execution statuses: two with a plan `AVAILABLE`, one
    // whose failed creation left nothing executable, and one that was executed.
    let available = vec![
        created_refactor(&router, "the first available plan", None, true, "filter-one", NO_RESOURCES)
            .await,
        created_refactor(
            &router,
            "the second available plan",
            Some("a second plan"),
            true,
            "filter-two",
            ONE_TOPIC,
        )
        .await,
    ];
    let unavailable = created_refactor(
        &router,
        "a creation that failed",
        None,
        false,
        "filter-absent",
        ONE_TOPIC,
    )
    .await;
    let executed = created_refactor(
        &router,
        "a refactor to execute",
        None,
        true,
        "filter-executed",
        NO_RESOURCES,
    )
    .await;
    let mut minted = available.clone();
    minted.push(unavailable.clone());
    minted.push(executed.clone());
    listed_once_concluded(&router, "every creation", &minted).await;
    execute_refactor(&router, "a refactor to execute", &executed).await;
    let reported =
        listed_once_concluded(&router, "the execution", std::slice::from_ref(&executed)).await;

    // What each refactor's execution status is now, read off the unfiltered listing rather than
    // assumed: the filter is then held to those statuses.
    let holds: Vec<(String, String)> = reported
        .iter()
        .map(|summary| {
            (
                summary.stack_refactor_id.clone(),
                summary.execution_status.clone().unwrap_or_default(),
            )
        })
        .collect();

    // The filters: none at all, every value the model's `StackRefactorExecutionStatus` carries
    // asked for on its own (`smithy_query(query="shape",
    // shape="StackRefactorExecutionStatus")`, as this crate carries the enum), and two codes
    // asked for together.
    let mut filters: Vec<Vec<&str>> = vec![vec![]];
    filters.extend(
        STACK_REFACTOR_EXECUTION_STATUS_VALUES
            .iter()
            .map(|code| vec![*code]),
    );
    filters.push(vec![
        refactors::execution_status::AVAILABLE,
        refactors::execution_status::EXECUTE_COMPLETE,
    ]);
    filters.push(vec![
        refactors::execution_status::UNAVAILABLE,
        refactors::execution_status::OBSOLETE,
    ]);

    for filter in &filters {
        let case = format!("the filter {filter:?}");
        let expected: Vec<String> = holds
            .iter()
            .filter(|(_, status)| filter.is_empty() || filter.contains(&status.as_str()))
            .map(|(id, _)| id.clone())
            .collect();
        let body = listed(&router, &case, &filter_members(filter)).await;
        let answered = ids(&summaries(&body));
        assert_eq!(
            answered, expected,
            "case {case:?}: expected {expected:?} of {holds:?}, got {answered:?}"
        );
    }

    // A value the modelled enum does not carry is a bad request, not an empty page.
    let case = "a filter value the enum does not carry";
    let (code, body) =
        list_stack_refactors_in(&router, REGION, &filter_members(&["NOT_A_STATUS"])).await;
    assert_eq!(
        code, 400,
        "case {case:?}: expected HTTP 400, got {code} {body}"
    );
    assert_eq!(
        error_code(case, &body),
        "ValidationError",
        "case {case:?}: expected a ValidationError, got {body}"
    );
}

/// How many refactors the page table walks: more than its smallest page, so a walk takes
/// several pages, and few enough that each one is created by a call of its own.
const PAGED_REFACTORS: usize = 5;

/// One request the page table expects refused: what it is, the members it sends, and the error
/// code the refusal has to carry.
type Refusal = (&'static str, Vec<(String, String)>, &'static str);

/// One response carries one page as large as `MaxResults` asks for, and the `NextToken` it
/// hands out walks the rest — each refactor seen exactly once.
#[tokio::test]
async fn one_page_is_as_large_as_max_results_asks_for_and_its_token_walks_the_rest() {
    let router = router();

    let mut minted: Vec<String> = Vec::new();
    for index in 0..PAGED_REFACTORS {
        let stack_name = format!("paged-{index}");
        minted.push(
            created_refactor(
                &router,
                "a paged refactor",
                Some(&format!("page row {index}")),
                true,
                &stack_name,
                NO_RESOURCES,
            )
            .await,
        );
    }
    listed_once_concluded(&router, "every creation", &minted).await;

    // `MaxResults` is modelled `range 1..100`, so each published bound is walked, a size
    // between them, one that is exactly the whole collection, and a request that names none —
    // which gets this service's own page size.
    let sizes: &[Option<usize>] = &[
        Some(1),
        Some(2),
        Some(PAGED_REFACTORS),
        Some(100),
        None,
    ];
    for size in sizes {
        let case = format!("MaxResults {size:?} over {PAGED_REFACTORS} refactors");
        let page_size = size.unwrap_or(PAGE_SIZE);
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut members: Vec<(String, String)> = Vec::new();
            if let Some(size) = size {
                members.push(member("MaxResults", &size.to_string()));
            }
            if let Some(token) = &token {
                members.push(member("NextToken", token));
            }
            let body = listed(&router, &case, &members).await;
            let page = summaries(&body);
            assert!(
                page.len() <= page_size,
                "case {case:?}: expected at most {page_size} summaries in one page, got {}",
                page.len()
            );
            walked.extend(ids(&page));
            token = xml_text(&body, "NextToken");
            match &token {
                // A token comes back only while refactors remain past this page.
                Some(token) => assert!(
                    walked.len() < minted.len(),
                    "case {case:?}: expected no NextToken past the last refactor, got \
                     {token:?} after {} of {}",
                    walked.len(),
                    minted.len()
                ),
                None => break,
            }
        }
        assert_eq!(
            walked, minted,
            "case {case:?}: expected the walk to report every refactor exactly once, got \
             {walked:?}"
        );
    }

    // One past each published bound of `MaxResults`, and a `NextToken` this service never
    // issued: each a bad request.
    let refusals: &[Refusal] = &[
        (
            "MaxResults below its published minimum",
            vec![member("MaxResults", "0")],
            "ValidationError",
        ),
        (
            "MaxResults past its published maximum",
            vec![member("MaxResults", "101")],
            "ValidationError",
        ),
        (
            "a NextToken this service never issued",
            vec![member("NextToken", "not-a-token")],
            "ValidationError",
        ),
    ];
    for (case, members, expected) in refusals {
        let (code, body) = list_stack_refactors_in(&router, REGION, members).await;
        assert_eq!(
            code, 400,
            "case {case:?}: expected HTTP 400, got {code} {body}"
        );
        assert_eq!(
            &error_code(case, &body),
            expected,
            "case {case:?}: expected {expected}, got {body}"
        );
    }
}
