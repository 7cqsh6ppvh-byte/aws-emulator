// SPDX-License-Identifier: CC0-1.0

//! The `CapacityReservation` and `CapacityAllocation` shapes as the WIRE carries them.
//!
//! A read of a capacity reservation reports the allocation it last asked for under two names
//! and, once its capacity is locked, the instant that happened — and each of those extra
//! members is one the on-disk model does not declare on the shape, so neither shape can be
//! declared through `#[smithy_macros::smithy(shape = ...)]` at all (see
//! `types::recorded_member_wire` for why, and for what the macros below emit in the derive's
//! place).
//!
//! Both shapes live HERE, in a file no model refresh writes, rather than beside the other
//! shapes several operations reach (`types::shared_types`, which is rendered from the model and
//! rewritten whenever the model is refreshed): a declaration that has to carry a member the
//! model does not have cannot survive in a generated file. `types/mod.rs` re-exports this
//! module like every other, so both names resolve unchanged wherever they are named.
//!
//! Neither shape is an operation INPUT — both are only ever REPORTED
//! ([`crate::state::CapacityReservationRecord::to_capacity_reservation`]) — so no member here
//! names a constraint trait map: there is no request value for the validating walk to measure.
//! Every recorded member is declared `out` for the same reason.
#![allow(unused_imports)]

use super::*;

/// One reservation as a read reports it: the modelled members, plus `CapacityLockTime` and
/// `LastCapacityAllocation`.
///
/// Member set, order and requiredness from
/// `smithy_query(query="shape", shape="com.amazonaws.athena#CapacityReservation")`, plus the
/// two trailing members, which are RECORDED BEHAVIOUR rather than modelled.
#[derive(Debug, Clone)]
pub struct CapacityReservation {
    pub name: String,
    pub status: String,
    pub target_dpus: i32,
    pub allocated_dpus: i32,
    pub last_allocation: Option<CapacityAllocation>,
    pub last_successful_allocation_time: Option<::aws_smithy_types::DateTime>,
    pub creation_time: ::aws_smithy_types::DateTime,
    pub capacity_lock_time: Option<::aws_smithy_types::DateTime>,
    pub last_capacity_allocation: Option<CapacityAllocation>,
}

ath_schema_and_codec!(
    CapacityReservation,
    CAPACITY_RESERVATION_SCHEMA,
    "com.amazonaws.athena#CapacityReservation",
    "com.amazonaws.athena",
    "CapacityReservation",
    (M_NAME, name, "Name", 0, req, string),
    (M_STATUS, status, "Status", 1, req, string),
    (M_TARGET_DPUS, target_dpus, "TargetDpus", 2, req, integer),
    (
        M_ALLOCATED_DPUS,
        allocated_dpus,
        "AllocatedDpus",
        3,
        req,
        integer
    ),
    (
        M_LAST_ALLOCATION,
        last_allocation,
        "LastAllocation",
        4,
        opt,
        struct_of(CapacityAllocation)
    ),
    (
        M_LAST_SUCCESSFUL_ALLOCATION_TIME,
        last_successful_allocation_time,
        "LastSuccessfulAllocationTime",
        5,
        opt,
        date_time
    ),
    (
        M_CREATION_TIME,
        creation_time,
        "CreationTime",
        6,
        req,
        date_time
    ),
    (
        M_CAPACITY_LOCK_TIME,
        capacity_lock_time,
        "CapacityLockTime",
        7,
        out,
        recorded(date_time)
    ),
    (
        M_LAST_CAPACITY_ALLOCATION,
        last_capacity_allocation,
        "LastCapacityAllocation",
        8,
        out,
        recorded(struct_of(CapacityAllocation))
    ),
);

/// One allocation request as a read reports it: the modelled members, plus
/// `LastAllocationStatus` and `SubmissionTime`.
///
/// Member set, order and requiredness from
/// `smithy_query(query="shape", shape="com.amazonaws.athena#CapacityAllocation")`, plus the
/// two trailing members, which are RECORDED BEHAVIOUR rather than modelled: the same status
/// `Status` reports and the same instant `RequestTime` reports, under the names the wire also
/// carries them under.
#[derive(Debug, Clone)]
pub struct CapacityAllocation {
    pub status: String,
    pub status_message: Option<String>,
    pub request_time: ::aws_smithy_types::DateTime,
    pub request_completion_time: Option<::aws_smithy_types::DateTime>,
    pub last_allocation_status: Option<String>,
    pub submission_time: Option<::aws_smithy_types::DateTime>,
}

ath_schema_and_codec!(
    CapacityAllocation,
    CAPACITY_ALLOCATION_SCHEMA,
    "com.amazonaws.athena#CapacityAllocation",
    "com.amazonaws.athena",
    "CapacityAllocation",
    (M_STATUS, status, "Status", 0, req, string),
    (
        M_STATUS_MESSAGE,
        status_message,
        "StatusMessage",
        1,
        opt,
        string
    ),
    (
        M_REQUEST_TIME,
        request_time,
        "RequestTime",
        2,
        req,
        date_time
    ),
    (
        M_REQUEST_COMPLETION_TIME,
        request_completion_time,
        "RequestCompletionTime",
        3,
        opt,
        date_time
    ),
    (
        M_LAST_ALLOCATION_STATUS,
        last_allocation_status,
        "LastAllocationStatus",
        4,
        out,
        recorded(string)
    ),
    (
        M_SUBMISSION_TIME,
        submission_time,
        "SubmissionTime",
        5,
        out,
        recorded(date_time)
    ),
);
