// SPDX-License-Identifier: CC0-1.0

//! A job's CRITERIA ABOUT FAILURE — its `abortConfig` and its `jobExecutionsRetryConfig` —
//! between the shapes this model declares and the records the shared job store holds.
//!
//! Both pieces of configuration are ACTED ON when an execution of the job reaches a
//! terminal failure ([`::service_common::iot_job_rollout`]), so each creator persists them
//! on the job and each reader reports them from the same record. This module is the one
//! place the two forms meet, so a job created with criteria, one updated with them and one
//! read back cannot disagree about what the job carries.
//!
//! Neither structure has an EMPTY form — the model makes each one's `criteriaList`
//! `@required` and `length 1..` (`smithy_query(query="shape",
//! shape="AbortConfig,JobExecutionsRetryConfig")`) — so a job that carries no criteria
//! reports no structure at all rather than one with an empty list, which is why these two
//! do not come through [`super::reported_configuration`].

use ::service_common::iot_job_rollout::{AbortCriterion, RetryCriterion};
use crate::ops::types::{AbortConfig, AbortCriteria, JobExecutionsRetryConfig, RetryCriteria};

/// The ABORT criteria to store for a request that carried `config`: the criteria list
/// exactly as it was supplied, in order, and no criteria at all for a request that named no
/// `abortConfig`.
///
/// Every member of `AbortCriteria` is `@required`, and the framework's constraint walk has
/// already held `thresholdPercentage` to `range max 100` and `minNumberOfExecutedThings` to
/// `range min 1` by the time this runs, so each value is taken as supplied.
pub fn stored_abort_criteria(config: Option<&AbortConfig>) -> Vec<AbortCriterion> {
    config
        .map(|config| {
            config
                .criteria_list
                .iter()
                .map(|criteria| AbortCriterion {
                    failure_type: criteria.failure_type.clone(),
                    action: criteria.action.clone(),
                    threshold_percentage: criteria.threshold_percentage,
                    min_number_of_executed_things: i64::from(
                        criteria.min_number_of_executed_things,
                    ),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The RETRY criteria to store for a request that carried `config`, read the same way.
pub fn stored_retry_criteria(config: Option<&JobExecutionsRetryConfig>) -> Vec<RetryCriterion> {
    config
        .map(|config| {
            config
                .criteria_list
                .iter()
                .map(|criteria| RetryCriterion {
                    failure_type: criteria.failure_type.clone(),
                    number_of_retries: i64::from(criteria.number_of_retries),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The `abortConfig` a reader reports for a job holding `criteria`, or `None` for a job
/// that holds none — the member has no empty form, as the module docs state.
pub fn reported_abort_config(criteria: &[AbortCriterion]) -> Option<AbortConfig> {
    (!criteria.is_empty()).then(|| AbortConfig {
        criteria_list: criteria
            .iter()
            .map(|criterion| AbortCriteria {
                failure_type: criterion.failure_type.clone(),
                action: criterion.action.clone(),
                threshold_percentage: criterion.threshold_percentage,
                min_number_of_executed_things: i32::try_from(
                    criterion.min_number_of_executed_things,
                )
                .unwrap_or(i32::MAX),
            })
            .collect(),
    })
}

/// The `jobExecutionsRetryConfig` a reader reports for a job holding `criteria`, or `None`
/// for a job that holds none.
pub fn reported_retry_config(criteria: &[RetryCriterion]) -> Option<JobExecutionsRetryConfig> {
    (!criteria.is_empty()).then(|| JobExecutionsRetryConfig {
        criteria_list: criteria
            .iter()
            .map(|criterion| RetryCriteria {
                failure_type: criterion.failure_type.clone(),
                number_of_retries: i32::try_from(criterion.number_of_retries)
                    .unwrap_or(i32::MAX),
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the criteria a request carries are the criteria a reader reports, member for
    /// member and in order; a request that carries none leaves the job with none, and a job
    /// with none reports no structure at all.
    #[test]
    fn the_criteria_a_request_carries_round_trip_through_the_stored_record() {
        // The rows span what the round trip generalises over: each failure type the two
        // enums declare (`JobExecutionFailureType`: FAILED, REJECTED, TIMED_OUT, ALL;
        // `RetryableFailureType`: FAILED, TIMED_OUT, ALL), a threshold at the published
        // maximum (`range max 100`) and one with two decimal digits, the minimum number of
        // executed things at its published floor (`range min 1`) and above it, and a retry
        // count at each end of `range 0..10`.
        let abort = AbortConfig {
            criteria_list: vec![
                AbortCriteria {
                    failure_type: "FAILED".to_string(),
                    action: "CANCEL".to_string(),
                    threshold_percentage: 10.99,
                    min_number_of_executed_things: 1,
                },
                AbortCriteria {
                    failure_type: "ALL".to_string(),
                    action: "CANCEL".to_string(),
                    threshold_percentage: 100.0,
                    min_number_of_executed_things: 7,
                },
            ],
        };
        let stored = stored_abort_criteria(Some(&abort));
        let reported = reported_abort_config(&stored).expect("a job holding criteria reports them");
        assert_eq!(
            reported.criteria_list.len(),
            abort.criteria_list.len(),
            "case \"the abort criteria\": expected every criterion reported, got {reported:?}"
        );
        for (index, (carried, read)) in abort
            .criteria_list
            .iter()
            .zip(reported.criteria_list.iter())
            .enumerate()
        {
            assert_eq!(
                (
                    read.failure_type.as_str(),
                    read.action.as_str(),
                    read.threshold_percentage,
                    read.min_number_of_executed_things,
                ),
                (
                    carried.failure_type.as_str(),
                    carried.action.as_str(),
                    carried.threshold_percentage,
                    carried.min_number_of_executed_things,
                ),
                "case \"abort criterion {index}\": expected the criterion as carried, got {read:?}"
            );
        }

        let retry = JobExecutionsRetryConfig {
            criteria_list: vec![
                RetryCriteria {
                    failure_type: "TIMED_OUT".to_string(),
                    number_of_retries: 0,
                },
                RetryCriteria {
                    failure_type: "ALL".to_string(),
                    number_of_retries: 10,
                },
            ],
        };
        let stored = stored_retry_criteria(Some(&retry));
        let reported = reported_retry_config(&stored).expect("a job holding criteria reports them");
        let read: Vec<(String, i32)> = reported
            .criteria_list
            .iter()
            .map(|criteria| (criteria.failure_type.clone(), criteria.number_of_retries))
            .collect();
        let carried: Vec<(String, i32)> = retry
            .criteria_list
            .iter()
            .map(|criteria| (criteria.failure_type.clone(), criteria.number_of_retries))
            .collect();
        assert_eq!(
            read, carried,
            "case \"the retry criteria\": expected the criteria as carried, got {read:?}"
        );

        assert!(
            stored_abort_criteria(None).is_empty() && stored_retry_criteria(None).is_empty(),
            "case \"a request carrying neither\": expected a job holding no criteria"
        );
        assert!(
            reported_abort_config(&[]).is_none() && reported_retry_config(&[]).is_none(),
            "case \"a job holding neither\": expected no structure reported at all"
        );
    }
}
