// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for how every operation that resolves a modelled `BatchId` WORDS
//! the `ResourceNotFoundException` it answers when no batch this emulator holds carries
//! that id.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes.
//!
//! The rule under test: the refusal names the resource CLASS the id failed to resolve, and
//! this API's `BatchId` names a `Batch` — the noun the modelled shapes (`BatchId`,
//! `BatchArn`, `BatchStatus`) and the operations that resolve it are named after. So the
//! sentence is `Batch ` + the `batchId` the REQUEST carried + ` not found`, for every
//! operation that resolves one and for every id shape the modelled `BatchId` admits; the
//! operation's own name never enters it.
//!
//! The operations the rule covers are every one whose input declares a `batchId` the
//! handler resolves: `GetBatch`, `ListRunsInBatch`, `CancelRunBatch`, `DeleteBatch` and the
//! `batchId` filter of `ListRuns`.
//! Source: `smithy_query(query="operation",operation="GetBatch,ListRunsInBatch,
//! CancelRunBatch,DeleteBatch,ListRuns")`.

use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

use crate::private_workflow_runs::{emulator, error_code, list_runs};
use crate::run_batches::{
    batch_on_its_own_workflow, cancel_batch, delete_batch, get_batch, list_runs_in_batch,
};

/// The published width of the modelled `BatchId` (`@length(1..18)`, `^[0-9]+$`), so each row
/// presents an id the centralized constraint walk admits and the handler really answers for,
/// and so the row one past the top can be asserted to be refused before the lookup.
/// Source: `smithy_query(query="shape",shape="BatchId")`.
const BATCH_ID_WIDTH: (usize, usize) = (1, 18);

/// One operation that resolves a `batchId`, driven over the wire.
#[derive(Debug, Clone, Copy)]
enum BatchOperation {
    Get,
    ListRunsInBatch,
    Cancel,
    Delete,
    ListRunsFilter,
}

impl BatchOperation {
    /// Every operation the rule covers, so each row is asserted against all of them.
    const ALL: [Self; 5] = [
        Self::Get,
        Self::ListRunsInBatch,
        Self::Cancel,
        Self::Delete,
        Self::ListRunsFilter,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Get => "GetBatch",
            Self::ListRunsInBatch => "ListRunsInBatch",
            Self::Cancel => "CancelRunBatch",
            Self::Delete => "DeleteBatch",
            Self::ListRunsFilter => "ListRuns?batchId",
        }
    }

    /// Send this operation against `batch_id` and answer its (status, body).
    async fn send(self, router: &MultiServiceRouter, batch_id: &str) -> (u16, Value) {
        match self {
            Self::Get => get_batch(router, batch_id).await,
            Self::ListRunsInBatch => list_runs_in_batch(router, batch_id, "").await,
            Self::Cancel => cancel_batch(router, batch_id).await,
            Self::Delete => delete_batch(router, batch_id).await,
            Self::ListRunsFilter => list_runs(router, &format!("?batchId={batch_id}")).await,
        }
    }
}

/// Assert `batch_id` is one the modelled `BatchId` admits, so the row reaches the handler's
/// lookup rather than being refused by the constraint walk.
fn assert_modelled_batch_id(case: &str, batch_id: &str) {
    let (min, max) = BATCH_ID_WIDTH;
    assert!(
        batch_id.len() >= min
            && batch_id.len() <= max
            && batch_id.bytes().all(|byte| byte.is_ascii_digit()),
        "case {case:?}: expected a {min}..{max} digit decimal batchId, got {batch_id:?}"
    );
}

/// Assert one refusal: the modelled status and error shape, and the message verbatim —
/// `Batch <batchId> not found`, with the id echoed from the request and nothing else of it.
fn assert_not_found(case: &str, batch_id: &str, answer: (u16, Value)) {
    let (status, body) = answer;
    assert_eq!(
        status, 404,
        "case {case:?}: expected HTTP 404 for batch id {batch_id:?}, got {status} \
         with {body:?}"
    );
    assert_eq!(
        error_code(&body),
        "ResourceNotFoundException",
        "case {case:?}: expected ResourceNotFoundException, got {body:?}"
    );
    let expected = format!("Batch {batch_id} not found");
    let message = body.get("message").and_then(Value::as_str);
    assert_eq!(
        message,
        Some(expected.as_str()),
        "case {case:?}: expected the message {expected:?}, got {body:?}"
    );
}

#[tokio::test]
async fn an_id_no_batch_carries_is_refused_as_batch_not_found_by_every_operation() {
    let case = "batch id wording";
    let router = emulator();

    // One real batch, so the rows can present an id adjacent to a minted one and so the
    // found path is shown to be untouched by the refusals below.
    let (workflow_id, minted) = batch_on_its_own_workflow(&router, case, &["only"]).await;
    let next: u64 = minted.parse::<u64>().expect("a minted batch id is a number") + 1;

    // The rows differ along what makes an id one no batch carries: its value, its width at
    // each published bound of the modelled `BatchId`, how a `^[0-9]+$` id is spelled, and
    // the resource class the id really belongs to.
    let rows: Vec<(String, String)> = vec![
        (
            "the narrowest id the model admits".to_string(),
            "1".to_string(),
        ),
        (
            "the widest id the model admits".to_string(),
            "9".repeat(BATCH_ID_WIDTH.1),
        ),
        (
            "an id this emulator has not minted".to_string(),
            "424242424242".to_string(),
        ),
        (
            "the id one past the batch this suite started".to_string(),
            next.to_string(),
        ),
        (
            "that same unminted id spelled with leading zeros".to_string(),
            format!("000{next}"),
        ),
        (
            "a workflow id, which no batch carries".to_string(),
            workflow_id.clone(),
        ),
    ];

    for (row, batch_id) in &rows {
        assert_modelled_batch_id(row, batch_id);
        for operation in BatchOperation::ALL {
            let case = format!("{row} on {}", operation.name());
            assert_not_found(&case, batch_id, operation.send(&router, batch_id).await);
        }
    }

    // An id one digit past the modelled width never reaches a lookup: the constraint walk
    // refuses it as the modelled 400, so the not-found sentence is not its answer.
    let too_wide = "9".repeat(BATCH_ID_WIDTH.1 + 1);
    let (status, body) = get_batch(&router, &too_wide).await;
    assert_eq!(
        status, 400,
        "case {case:?}: a batchId wider than the model admits must be the modelled 400, \
         got {status} with {body:?}"
    );
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "case {case:?}: expected ValidationException for {too_wide:?}, got {body:?}"
    );

    // The batch this suite really started is still served, so the wording above is the
    // answer to an UNRESOLVED id and not to every id.
    let (status, body) = get_batch(&router, &minted).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the batch this suite started must still be served, got {body:?}"
    );
    assert_eq!(
        body.get("id").and_then(Value::as_str),
        Some(minted.as_str()),
        "case {case:?}: GetBatch must report the id it was asked for, got {body:?}"
    );
}
