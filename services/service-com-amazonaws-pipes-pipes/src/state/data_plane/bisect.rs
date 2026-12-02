// SPDX-License-Identifier: CC0-1.0

//! What a pipe whose STREAM source asks for `AUTOMATIC_BISECT` does with a batch its target
//! could not process: it halves the batch instead of giving up on the whole of it.
//!
//! "Define how to handle item process failures. `AUTOMATIC_BISECT` halves each batch and retry
//! each half until all the records are processed or there is one failed message left in the
//! batch" (`OnPartialBatchItemFailure`, carried by both stream sources'
//! parameters). So a batch of several records that the target reported a failure about is not
//! one verdict about all of them: it is split in two, each half is delivered on its own, and
//! each half that still fails is split again — until every record has reached the target in
//! some half, or a record that fails stands ALONE. Only that one-record batch is given up on,
//! and only it is pointed at by the dead letter the pipe's `DeadLetterConfig` destination
//! receives ([`dead_letter`]), so the records beside a poison record are delivered rather than
//! discarded with it and a client reading the destination is told WHICH record the pipe could
//! not process.
//!
//! WHEN that splitting happens is the retries the same parameters allow: "discard records
//! after the specified number of retries" (`MaximumRetryAttempts`) is what a batch is
//! attempted as it stands for, and the attempt that would otherwise discard the whole of it is
//! the one that halves it instead ([`super::discarded_or_failed`]). Each half is then
//! delivered with an allowance of its own — the first attempt and the retries the pipe allows
//! beyond it — because each half is a batch in its own right. A pipe that allows INFINITE
//! retries gives up on nothing, so there is no batch to halve: it keeps attempting the batch
//! as it stands, exactly as a pipe that configures no `OnPartialBatchItemFailure` does.
//!
//! Only a failure the target reported ABOUT THE RECORDS it was handed is split on
//! ([`super::FailedAttempt::names_item_failure`]): a stage the pipe could not get through at
//! all — a call its role may not make, a resource that is not there — says nothing about any
//! one record, and halving such a batch would only make the same call twice.
//!
//! The whole of a halving runs inside ONE pass, so the records that get through are delivered
//! once and the source moves past the batch when the splitting is done: everything the pass
//! finished with — delivered or given up on — is what its source moves past
//! ([`super::finish_batch`]), and a half the pass could not resolve at all is left where it
//! is, so the shard stands at the first record still to be moved and a later pass reads it
//! again.

use std::collections::BTreeSet;

use super::{
    dead_letter, deliver_records, execution_log, finish_batch, Batch, Clients, FailedAttempt,
    Finished, LiveRecord, Polled, RunningPipe, SourcePositions, Stage,
};

/// The one value `OnPartialBatchItemFailure` takes. Source: `OnPartialBatchItemFailureStreams`
/// in `smithy-model/com-amazonaws-pipes-pipes.json`, whose only member it is.
const AUTOMATIC_BISECT: &str = "AUTOMATIC_BISECT";

/// The most attempts ONE half of a split batch is given in a pass.
///
/// The attempts a half gets are the pipe's own — its first attempt and the retries
/// `MaximumRetryAttempts` allows beyond it — and this is the EMULATOR's bound on them, not an
/// AWS number: that member reaches 10000, and a half is delivered inside the pass that split
/// it, so a configuration naming a very large number is attempted this many times per half
/// instead of holding one pass open for all of them. A half that is still failing is split or
/// given up on exactly as it would be.
const MAX_ATTEMPTS_PER_HALF: u32 = 4;

/// The most deliveries ONE resolution of a split batch makes.
///
/// Also the EMULATOR's bound: isolating one failing record out of a batch of `n` costs about
/// `2 log2(n)` deliveries, so this is far above what a batch holding a few failing records
/// comes to, and it bounds the work a batch of failing records can buy in one pass. The halves
/// a spent budget leaves undelivered are left AT THEIR SOURCE — never counted as delivered or
/// as given up on — so a later pass reads them again.
const MAX_DELIVERIES: usize = 100;

/// Whether the `OnPartialBatchItemFailure` value `configured` asks for a failed batch to be
/// halved: the one value the member takes, and nothing for a source whose parameters name none.
pub(super) fn halves_a_failed_batch(configured: Option<&str>) -> bool {
    configured == Some(AUTOMATIC_BISECT)
}

/// The two halves `selected` splits into, pushed onto `pending` so the EARLIER records are
/// delivered first: the records of one shard reach the target in the order they were put,
/// which is what reading a shard in order is for.
///
/// A selection of one record splits into nothing — it is as isolated as a batch gets — and
/// an odd count puts the extra record in the first half.
fn halve_onto(pending: &mut Vec<Vec<usize>>, selected: &[usize]) {
    if selected.len() < 2 {
        return;
    }
    let middle = selected.len().div_ceil(2);
    pending.push(selected[middle..].to_vec());
    pending.push(selected[..middle].to_vec());
}

/// The batch a halving is run over: the poll it came from, the configuration it was decided
/// under, the attempts each half of it is allowed and the failure it had as it stood.
pub(super) struct Failed<'a> {
    /// The configuration the batch was decided under, which is what says where a record given
    /// up on is recorded and what each half is handed to.
    pub(super) decided: &'a RunningPipe,
    /// The poll the batch came from, whose records the halves are taken out of.
    pub(super) polled: &'a Polled,
    /// `MaximumRetryAttempts`: what each half's own attempts are counted against.
    pub(super) allowed: u32,
    /// The failure of the batch AS IT STOOD, which is what the pass reports if a half is left
    /// undelivered.
    pub(super) failure: FailedAttempt,
}

/// Deliver the batch `failed` names in HALVES, isolating the records its target cannot process,
/// and finish the batch with its source for everything this resolution settled.
pub(super) async fn isolate(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    clients: &mut Clients,
    positions: &mut SourcePositions,
    record: &LiveRecord<'_>,
    failed: Failed<'_>,
) -> Batch {
    let Failed {
        decided,
        polled,
        allowed,
        failure,
    } = failed;
    let taken = polled.len();
    let checked_out = polled.checked_out();
    // The attempts each half gets: its own first attempt, plus the retries the pipe allows
    // beyond it.
    let per_half = allowed.saturating_add(1).clamp(1, MAX_ATTEMPTS_PER_HALF);
    // The halves still to deliver, the next one on top: the batch is split before anything is
    // delivered, because the attempts it was allowed as it stood are already spent.
    let mut pending: Vec<Vec<usize>> = Vec::new();
    halve_onto(&mut pending, &polled.places());
    let mut deliveries = 0usize;
    // The records this resolution is FINISHED with: delivered in some half, or given up on.
    let mut finished: BTreeSet<String> = BTreeSet::new();
    let mut dead_lettered: Option<String> = None;
    // The failure a record was given up for, and the failure records were left at their source
    // for: the first of each, which is what the pass reports.
    let mut given_up: Option<FailedAttempt> = None;
    let mut left_behind: Option<FailedAttempt> = None;
    // The failure of the batch as it stood, for the halves a spent delivery budget leaves
    // undelivered.
    let mut batch_failure = Some(failure);
    while let Some(half) = pending.pop() {
        if deliveries >= MAX_DELIVERIES {
            ::tracing::warn!(
                pipe = %record.pipe,
                records = half.len(),
                "a pipe spent this emulator's delivery budget halving a failed batch; the \
                 records it had not reached are left on their source and read again"
            );
            left_behind = left_behind.or_else(|| batch_failure.take());
            break;
        }
        let mut attempt = None;
        for _ in 0..per_half {
            deliveries += 1;
            attempt = Some(delivered_once(callback, clients, record, decided, polled, &half).await);
            if matches!(attempt, Some(Ok(_))) || deliveries >= MAX_DELIVERIES {
                break;
            }
        }
        match attempt {
            // The half got through the pipe's stages: the records of it the target reported it
            // processed are finished with their source. A record it reported it did not — or
            // one the enrichment withheld — stays there, because that report is about that
            // record and needs no isolating.
            Some(Ok(delivered)) => {
                let handed = polled.identifiers_of(&half);
                let kept = handed
                    .iter()
                    .any(|identifier| !delivered.processed.contains(identifier));
                finished.extend(delivered.processed);
                if kept {
                    left_behind = left_behind.or_else(|| {
                        Some(FailedAttempt::unprocessed(
                            Stage::Target,
                            format!(
                                "the target {} reported records of a half of the batch as \
                                 unprocessed, so they stay on their source",
                                decided.target_arn
                            ),
                        ))
                    });
                }
                if let Some(withholding) = delivered.withholding {
                    left_behind = left_behind.or(Some(withholding));
                }
            }
            Some(Err(failed)) => {
                // A failure the target reported about the records it was handed is one a split
                // can tell apart: the half is halved again, until the record that fails stands
                // alone.
                if !failed.names_item_failure() {
                    left_behind = left_behind.or(Some(failed));
                    continue;
                }
                if half.len() > 1 {
                    halve_onto(&mut pending, &half);
                    continue;
                }
                // One record the target cannot process, with the attempts it was allowed
                // spent: the pipe gives up on it, and the record of it goes to the destination
                // its source parameters configure.
                match given_up_on(callback, clients, record, decided, polled, &half, &failed).await
                {
                    Ok(destination) => {
                        finished.extend(polled.identifiers_of(&half));
                        dead_lettered = dead_lettered.or(destination);
                        given_up = given_up.or(Some(failed));
                    }
                    // A dead letter that could not be written is a record that is NOT given up
                    // on: it stays on its source and the pipe attempts it again, because
                    // dropping it with nothing holding the record of it is the silent loss the
                    // destination exists to prevent.
                    Err(detail) => {
                        ::tracing::warn!(
                            pipe = %record.pipe,
                            detail = %detail,
                            "a pipe could not record the record it isolated at its dead-letter \
                             destination; it keeps that record and attempts it again"
                        );
                        left_behind = left_behind.or(Some(failed));
                    }
                }
            }
            // Unreachable: every half is attempted at least once.
            None => {}
        }
    }
    // Which records the pass may move its source past: everything it finished with, delivered
    // or given up on. A half it could not resolve is not among them, so a shard stands at the
    // first record still to be moved.
    let identifiers = polled.identifiers();
    let finish = if finished.len() >= identifiers.len() {
        Finished::WholeBatch
    } else {
        Finished::Records(finished.iter().map(String::as_str).collect())
    };
    let advance =
        finish_batch(callback, clients, positions, record, decided, polled, &finish).await;
    if let Some(failed) = left_behind {
        return failed.into_batch(taken, checked_out);
    }
    match (
        super::moved_or_standing_still(advance, decided, taken, checked_out),
        given_up,
    ) {
        // The source did not move on, so the same records are the next thing it hands over:
        // the pass is the failure it was, whatever the halves came to.
        (Err(failed), _) => failed.into_batch(taken, checked_out),
        // The records the pipe gave up on are behind the source now, and so is everything it
        // delivered: the pass made progress and the discarded records are not read again.
        (Ok(_), Some(failed)) => Batch::Discarded {
            stage: failed.stage,
            events: taken,
            detail: failed.detail,
            dead_lettered,
        },
        // Every record got through in some half: the batch moved.
        (Ok(moved), None) => moved,
    }
}

/// ONE delivery of the polled records `selected` names, as an execution of its own: each half
/// of a split batch is a batch the pipe moves, so it mints its own execution id and writes its
/// own records to the destination the pipe's `LogConfiguration` names
/// ([`execution_log`]).
async fn delivered_once(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    clients: &mut Clients,
    record: &LiveRecord<'_>,
    decided: &RunningPipe,
    polled: &Polled,
    selected: &[usize],
) -> Result<super::Delivered, FailedAttempt> {
    let mut log = execution_log::Execution::start(decided);
    let delivered =
        deliver_records(callback, clients, record, decided, polled, selected, &mut log).await;
    let verdict = match &delivered {
        Ok(_) => Ok(Batch::Moved {
            events: selected.len(),
        }),
        Err(failed) => Err(failed.clone()),
    };
    log.verdict(&verdict);
    log.write(callback, record).await;
    delivered
}

/// Give up on the polled records `selected` names: write the record of them to the pipe's
/// dead-letter destination, answering the destination it went to, or `None` for a pipe that
/// configures none and a source a dead letter cannot point at.
///
/// `Err` is a destination that did not take it, which is a record the caller does NOT give up
/// on.
async fn given_up_on(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    clients: &mut Clients,
    record: &LiveRecord<'_>,
    decided: &RunningPipe,
    polled: &Polled,
    selected: &[usize],
    failure: &FailedAttempt,
) -> Result<Option<String>, String> {
    let Some(destination) = &decided.dead_letter else {
        return Ok(None);
    };
    let Some(batch) = polled.discarded_records(selected) else {
        return Ok(None);
    };
    let body = dead_letter::payload(decided, &batch, failure);
    dead_letter::send(callback, clients, record, destination, &body).await?;
    Ok(Some(destination.arn().to_string()))
}

#[cfg(test)]
mod tests {
    use super::{halve_onto, halves_a_failed_batch};

    /// One row of the split table: the case, the records of the batch, and the two halves it
    /// splits into — both empty for a batch that splits into nothing.
    struct Split {
        case: &'static str,
        batch: &'static [usize],
        first: &'static [usize],
        second: &'static [usize],
    }

    /// RULE: a batch of more than one record splits into two halves that together hold exactly
    /// the records it held, in the order they were polled, with the earlier half delivered
    /// first; a batch of one record splits into nothing.
    ///
    /// The rows differ along how many records the batch holds — one, two, an odd count, an even
    /// count, a count that halves several times — which is what the rule generalises over.
    #[test]
    fn a_failed_batch_splits_into_halves_that_cover_it() {
        let rows: [Split; 6] = [
            Split {
                case: "one record, as isolated as a batch gets",
                batch: &[7],
                first: &[],
                second: &[],
            },
            Split {
                case: "two records",
                batch: &[0, 1],
                first: &[0],
                second: &[1],
            },
            Split {
                case: "three records, the extra one in the first half",
                batch: &[0, 1, 2],
                first: &[0, 1],
                second: &[2],
            },
            Split {
                case: "four records",
                batch: &[0, 1, 2, 3],
                first: &[0, 1],
                second: &[2, 3],
            },
            Split {
                case: "five records",
                batch: &[2, 3, 4, 5, 6],
                first: &[2, 3, 4],
                second: &[5, 6],
            },
            Split {
                case: "a half of a larger batch",
                batch: &[4, 5],
                first: &[4],
                second: &[5],
            },
        ];
        for Split {
            case,
            batch,
            first,
            second,
        } in rows
        {
            let mut pending: Vec<Vec<usize>> = Vec::new();
            halve_onto(&mut pending, batch);
            if first.is_empty() {
                assert!(
                    pending.is_empty(),
                    "case {case:?}: expected no split, got {pending:?}"
                );
                continue;
            }
            assert_eq!(
                pending.len(),
                2,
                "case {case:?}: expected two halves, got {pending:?}"
            );
            // The stack is popped, so the half on TOP is the one delivered first.
            assert_eq!(
                pending.pop().as_deref(),
                Some(first),
                "case {case:?}: expected the earlier records first, got {pending:?}"
            );
            assert_eq!(
                pending.pop().as_deref(),
                Some(second),
                "case {case:?}: expected the later records second, got {pending:?}"
            );
        }
    }

    /// RULE: a failed batch is halved only for the one value `OnPartialBatchItemFailure` takes,
    /// and a source whose parameters name none is attempted as it stands.
    #[test]
    fn only_automatic_bisect_halves_a_failed_batch() {
        // (the configured value, whether a failed batch is halved)
        let rows: [(Option<&str>, bool); 5] = [
            (Some("AUTOMATIC_BISECT"), true),
            (None, false),
            (Some(""), false),
            (Some("automatic_bisect"), false),
            (Some("AUTOMATIC_BISECT_ALL"), false),
        ];
        for (configured, halves) in rows {
            let answered = halves_a_failed_batch(configured);
            assert_eq!(
                answered, halves,
                "case {configured:?}: expected halves={halves}, got {answered}"
            );
        }
    }
}
