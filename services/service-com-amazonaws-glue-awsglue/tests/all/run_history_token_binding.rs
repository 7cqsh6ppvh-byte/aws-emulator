// SPDX-License-Identifier: CC0-1.0

//! The continuation tokens the RUN-HISTORY listings of this service hand out, and which
//! values they honour.
//!
//! RULE: a paginated listing's `NextToken` is an OPAQUE value this store minted for THAT
//! listing of THAT parent — the position it names travels authenticated inside it, so the
//! token carries no stored id and no caller can write one — and it resumes only the listing
//! that minted it: a value minted for another parent, for another operation or by another
//! store, and any value a caller assembled, names no position at all and is refused with the
//! operation's modelled `InvalidInputException` and the service's invalid-token wording.
//!
//! The listings under test are the per-parent run histories this service pages by the shared
//! newest-first history cursor — `GetJobRuns` (the runs of one job definition),
//! `GetWorkflowRuns` (the runs of one workflow) and `GetBlueprintRuns` (the runs of one
//! blueprint) — each of which models `InvalidInputException` at HTTP 400
//! (`smithy_query(query="operation", operation="GetJobRuns,GetWorkflowRuns,GetBlueprintRuns")`).
//! The statements of one session are the same rule on `ListStatements`, asserted in
//! [`crate::statement_listing`].
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! The rows differ along what the rule generalises over: which listing minted the token,
//! which parent of that listing it is replayed against, which OTHER listing it is replayed
//! against, whether the store that minted it is the store it is sent to, and how a value a
//! caller assembled is shaped (empty, a plain name, not hexadecimal at all, a minted token
//! with a byte dropped, and the exact byte shape of a token with its authenticator zeroed).

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::state::messages::INVALID_PAGINATION_TOKEN;
use smithy_server_runtime::MultiServiceRouter;

use crate::blueprint_runs::{register_active, start};
use crate::job_runs::{far_future, job_body, set_due_instant, start_run};
use crate::wire::{call, error_code, error_message, ok};
use crate::workflow_run_listing::given_workflow_with_runs;

/// A role ARN the starts below accept (`OrchestrationIAMRoleArn`'s pattern).
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/glue-history-token-role";

/// How many runs each parent of a row holds: more than one page at [`PAGE`], so the first
/// page leaves something unreported and the listing has to hand out a token.
const RUNS_PER_PARENT: usize = 2;

/// The start instants the workflow rows give their runs, one per run the row holds, so the
/// newest-first order is fixed by the row rather than by how close two starts landed on the
/// clock.
const WORKFLOW_START_OFFSETS: &[u64] = &[10, 20];

/// The page size every row asks for, so one run is served per page.
const PAGE: i64 = 1;

/// One run-history listing of this service: the operation, how a request addresses the parent
/// whose history it is, and how the answer reports the runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Listing {
    /// `GetJobRuns`: the runs of one job definition of this Region.
    Job,
    /// `GetWorkflowRuns`: the runs of one workflow of this account.
    Workflow,
    /// `GetBlueprintRuns`: the runs of one blueprint of this account.
    Blueprint,
}

/// Every listing the rule covers, so each row below is one of them.
const LISTINGS: [Listing; 3] = [Listing::Job, Listing::Workflow, Listing::Blueprint];

impl Listing {
    /// The operation a request names.
    fn operation(self) -> &'static str {
        match self {
            Self::Job => "GetJobRuns",
            Self::Workflow => "GetWorkflowRuns",
            Self::Blueprint => "GetBlueprintRuns",
        }
    }

    /// The input member the parent is addressed by.
    fn parent_member(self) -> &'static str {
        match self {
            Self::Job => "JobName",
            Self::Workflow => "Name",
            Self::Blueprint => "BlueprintName",
        }
    }

    /// The output member the runs are reported in.
    fn list_member(self) -> &'static str {
        match self {
            Self::Job => "JobRuns",
            Self::Workflow => "Runs",
            Self::Blueprint => "BlueprintRuns",
        }
    }

    /// The member of one reported run that carries its own id.
    fn id_member(self) -> &'static str {
        match self {
            Self::Job => "Id",
            Self::Workflow => "WorkflowRunId",
            Self::Blueprint => "RunId",
        }
    }

    /// A parent name of this listing, distinct per listing so one emulator can hold the
    /// parents of every row.
    fn parent(self, which: &str) -> String {
        format!("{}-{which}", self.operation().to_lowercase())
    }

    /// Give this listing a parent named `parent` holding [`RUNS_PER_PARENT`] runs, each held
    /// in the state it was started in, so two reads of the history report the same runs.
    async fn given_history(
        self,
        router: &MultiServiceRouter,
        engine: &Arc<engine::InMemoryEngine>,
        parent: &str,
    ) {
        match self {
            Self::Job => {
                ok(
                    router,
                    "CreateJob",
                    &job_body(
                        parent,
                        json!({ "ExecutionProperty": { "MaxConcurrentRuns": 10 } }),
                    ),
                )
                .await;
                for _ in 0..RUNS_PER_PARENT {
                    start_run(router, &json!({ "JobName": parent })).await;
                }
                // Hold what the clock owes every run far out, so the history a row reads is
                // the one its starts wrote.
                set_due_instant(engine, parent, far_future());
            }
            Self::Workflow => {
                assert_eq!(
                    WORKFLOW_START_OFFSETS.len(),
                    RUNS_PER_PARENT,
                    "the workflow rows name one start instant per run they hold"
                );
                given_workflow_with_runs(router, engine, parent, WORKFLOW_START_OFFSETS).await;
            }
            Self::Blueprint => {
                register_active(router, engine, parent).await;
                for index in 0..RUNS_PER_PARENT {
                    start(
                        router,
                        &json!({
                            "BlueprintName": parent,
                            "RoleArn": ROLE_ARN,
                            "Parameters":
                                format!("{{\"WorkflowName\":\"{parent}-wf-{index:03}\"}}"),
                        }),
                    )
                    .await;
                }
            }
        }
    }

    /// One page of this listing, resumed from `token` when there is one.
    async fn page(
        self,
        router: &MultiServiceRouter,
        parent: &str,
        token: Option<&str>,
    ) -> (u16, Value) {
        let mut request = json!({ self.parent_member(): parent, "MaxResults": PAGE });
        if let Some(cursor) = token {
            request["NextToken"] = json!(cursor);
        }
        call(router, self.operation(), &request).await
    }

    /// The ids one answer of this listing reports, in the order it reported them.
    fn ids(self, page: &Value) -> Vec<String> {
        page.get(self.list_member())
            .and_then(Value::as_array)
            .unwrap_or_else(|| {
                panic!(
                    "{} must answer {} as a list, got {page}",
                    self.operation(),
                    self.list_member()
                )
            })
            .iter()
            .map(|run| {
                run[self.id_member()]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("a run carries {}, got {run}", self.id_member())
                    })
                    .to_string()
            })
            .collect()
    }
}

/// The `NextToken` one answer carries, if it carries one.
fn token_of(page: &Value) -> Option<String> {
    page.get("NextToken")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Assert that one read is the invalid-token refusal: HTTP 400, the operation's modelled
/// `InvalidInputException`, the service's fixed invalid-token sentence, and no page at all.
fn assert_token_refused(case: &str, listing: Listing, status: u16, body: &Value) {
    assert_eq!(
        status, 400,
        "case {case:?} ({}): a token this listing did not mint names no position, got {status} \
         with {body}",
        listing.operation()
    );
    assert!(
        error_code(body).ends_with("InvalidInputException"),
        "case {case:?} ({}): expected InvalidInputException, got {body}",
        listing.operation()
    );
    assert_eq!(
        error_message(body),
        INVALID_PAGINATION_TOKEN,
        "case {case:?} ({}): expected the invalid-token wording, got {body}",
        listing.operation()
    );
    assert!(
        body.get(listing.list_member()).is_none(),
        "case {case:?} ({}): a refusal reports no page, got {body}",
        listing.operation()
    );
}

/// A token resumes the listing that minted it: the page it serves starts where the previous
/// one stopped, the walk reports every run exactly once, and replaying the token serves the
/// same page again.
#[tokio::test]
async fn a_minted_token_resumes_the_listing_that_minted_it() {
    for listing in LISTINGS {
        let (router, engine) = crate::job_runs::emulator_with_engine();
        let parent = listing.parent("alpha");
        listing.given_history(&router, &engine, &parent).await;

        let (status, first) = listing.page(&router, &parent, None).await;
        assert_eq!(
            status, 200,
            "case first page ({}): expected 200, got {status} with {first}",
            listing.operation()
        );
        let first_ids = listing.ids(&first);
        assert_eq!(
            first_ids.len(),
            1,
            "case first page ({}): MaxResults {PAGE} bounds the page, got {first}",
            listing.operation()
        );
        let token = token_of(&first).unwrap_or_else(|| {
            panic!(
                "case first page ({}): a page leaving runs unreported hands out a token, got \
                 {first}",
                listing.operation()
            )
        });

        // Opaque: the token discloses no id the listing reported, and it is long enough to
        // carry the authenticator over its cursor.
        for id in &first_ids {
            assert!(
                !token.contains(id.as_str()),
                "case opacity ({}): a token must disclose no stored id, but {token:?} carries \
                 {id:?}",
                listing.operation()
            );
        }
        assert!(
            token.len() >= 2 * service_common::page_tokens::AUTHENTICATOR_BYTES,
            "case opacity ({}): a token carries an authenticator over its cursor, got \
             {token:?}",
            listing.operation()
        );

        let (status, second) = listing.page(&router, &parent, Some(&token)).await;
        assert_eq!(
            status, 200,
            "case resumed page ({}): expected 200, got {status} with {second}",
            listing.operation()
        );
        let second_ids = listing.ids(&second);
        let walked: Vec<String> = first_ids
            .iter()
            .chain(second_ids.iter())
            .cloned()
            .collect();

        // The walk is exactly the listing ONE page reports when no page size bounds it:
        // every run once, in the same order.
        let whole = ok(
            &router,
            listing.operation(),
            &json!({ listing.parent_member(): &parent }),
        )
        .await;
        assert_eq!(
            walked,
            listing.ids(&whole),
            "case the whole walk ({}): following the token must report every run exactly \
             once, got {walked:?}",
            listing.operation()
        );

        // A token is a position, not a one-shot: the same token serves the same page again.
        let (status, again) = listing.page(&router, &parent, Some(&token)).await;
        assert_eq!(
            status, 200,
            "case the same token twice ({}): expected 200, got {status} with {again}",
            listing.operation()
        );
        assert_eq!(
            second, again,
            "case the same token twice ({}): a token names the same position on every call, \
             got {second} and {again}",
            listing.operation()
        );
    }
}

/// A token is honoured only by the listing that minted it: replayed against another parent of
/// the same listing, against another listing, or against another store, it names no position
/// and is refused — and so is every value a caller could assemble.
#[tokio::test]
async fn a_token_from_another_listing_or_store_is_refused() {
    for listing in LISTINGS {
        let (router, engine) = crate::job_runs::emulator_with_engine();
        let alpha = listing.parent("alpha");
        let beta = listing.parent("beta");
        listing.given_history(&router, &engine, &alpha).await;
        listing.given_history(&router, &engine, &beta).await;

        let (_, first) = listing.page(&router, &alpha, None).await;
        let token = token_of(&first).unwrap_or_else(|| {
            panic!(
                "a page leaving runs unreported hands out a token, got {first} from {}",
                listing.operation()
            )
        });

        // ANOTHER store: a second emulator holding the same parents mints its tokens under a
        // secret of its own, so neither store resolves the other's token.
        let (other_router, other_engine) = crate::job_runs::emulator_with_engine();
        listing
            .given_history(&other_router, &other_engine, &alpha)
            .await;
        let (_, elsewhere) = listing.page(&other_router, &alpha, None).await;
        let minted_elsewhere = token_of(&elsewhere).unwrap_or_else(|| {
            panic!("the other store's listing hands out a token too, got {elsewhere}")
        });

        // (case, the parent the token is replayed against, the value sent as the token)
        let rows: Vec<(&str, &str, String)> = vec![
            (
                "a token minted for another parent of this listing",
                beta.as_str(),
                token.clone(),
            ),
            (
                "a token minted by another store for the same listing",
                alpha.as_str(),
                minted_elsewhere,
            ),
            ("the empty token", alpha.as_str(), String::new()),
            (
                "a token spelled as a stored id",
                alpha.as_str(),
                listing.ids(&first).first().cloned().unwrap_or_default(),
            ),
            (
                "a value that is not hexadecimal",
                alpha.as_str(),
                "zzzz".to_string(),
            ),
            (
                "a minted token with its last byte dropped",
                alpha.as_str(),
                token[..token.len() - 2].to_string(),
            ),
            (
                "the byte shape of a token, authenticator and cursor all zero",
                alpha.as_str(),
                hex::encode(vec![
                    0_u8;
                    service_common::page_tokens::AUTHENTICATOR_BYTES + 4
                ]),
            ),
        ];

        for (case, parent, sent) in &rows {
            let (status, body) = listing.page(&router, parent, Some(sent)).await;
            assert_token_refused(case, listing, status, &body);
        }

        // The token still resumes the listing that minted it: the refusals above are about
        // the value sent and not about the operation.
        let (status, resumed) = listing.page(&router, &alpha, Some(&token)).await;
        assert_eq!(
            status, 200,
            "case the minting listing ({}): its own token must still resume it, got {status} \
             with {resumed}",
            listing.operation()
        );

        // And a token of ONE listing is no position in ANOTHER listing's order, whichever
        // parent of the other listing it is sent to.
        for other in LISTINGS.iter().copied().filter(|other| *other != listing) {
            let other_parent = other.parent("alpha");
            other
                .given_history(&router, &engine, &other_parent)
                .await;
            let (status, body) = other.page(&router, &other_parent, Some(&token)).await;
            assert_token_refused(
                &format!("a token minted by {}", listing.operation()),
                other,
                status,
                &body,
            );
        }
    }
}
