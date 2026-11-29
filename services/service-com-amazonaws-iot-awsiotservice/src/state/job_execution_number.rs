// SPDX-License-Identifier: CC0-1.0

//! WHICH `executionNumber` a request may address a job execution by.
//!
//! The ordinals are the shared store's
//! (`service_common::iot_job_executions::is_modeled_execution_number`: a device's
//! executions of a job are numbered from the first ordinal upward), so what belongs to
//! this plane is the WORDING of the refusal — a number outside them is a request this
//! service cannot act on (`InvalidRequestException`, HTTP 400) and not a lookup that
//! missed (`ResourceNotFoundException`, HTTP 404), which is the answer for a number that
//! IS an ordinal and addresses no execution the named pair holds.
//!
//! It is the rule for every operation of this plane that binds the member — the read
//! (`DescribeJobExecution$executionNumber`, where it selects one of a re-targeted job's
//! executions) and the delete (`DeleteJobExecution$executionNumber`, where the triple
//! addresses exactly one record) — because what the member MEANS does not change with
//! where the request carried it.

use ::service_common::iot_job_executions::is_modeled_execution_number;

/// How this plane states that an `executionNumber` names no execution ordinal at all.
///
/// FIXED text with no variable part: the member is a number the request made up, so the
/// refusal says that the number is not one of a device's execution ordinals and echoes
/// nothing of the request back.
pub const INVALID_EXECUTION_NUMBER_MESSAGE: &str = "Execution number is invalid.";

/// Check an `executionNumber` a request carries against the ordinals an execution can
/// carry ([`is_modeled_execution_number`]), and answer `Err` with
/// [`INVALID_EXECUTION_NUMBER_MESSAGE`] for the caller to report as its modelled
/// `InvalidRequestException` (HTTP 400).
///
/// Decided from the REQUEST alone — nothing of the store enters it — so every operation
/// that binds the member runs it ahead of the thing/job lookup and a number below the
/// first ordinal is refused as malformed whether or not the named pair has an execution.
/// An absent member selects no particular execution ("the latest job execution is
/// returned") and is therefore always acceptable, and nothing bounds the ordinals from
/// above: a number higher than any execution the pair holds is a lookup that misses.
pub fn check_execution_number(execution_number: Option<i64>) -> Result<(), String> {
    match execution_number {
        Some(number) if !is_modeled_execution_number(number) => {
            Err(INVALID_EXECUTION_NUMBER_MESSAGE.to_string())
        }
        _ => Ok(()),
    }
}
