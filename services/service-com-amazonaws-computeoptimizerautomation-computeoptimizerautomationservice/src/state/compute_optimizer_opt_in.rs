// SPDX-License-Identifier: CC0-1.0

//! Which accounts have OPTED IN to Compute Optimizer.
//!
//! An organization enrollment configuration of this service "enables Automation
//! for affected member accounts that have opted in to Compute Optimizer"
//! (`smithy_query(query="doc",shape="PutOrganizationEnrollmentConfiguration")`),
//! so the set of accounts a put may enable is restricted by a fact this service
//! does not own: the opt-in Compute Optimizer records, which that service's
//! `UpdateEnrollmentStatus` is the only call that writes.
//!
//! This module is therefore the seam that asks THAT service's store over the one
//! shared engine, the way the organization hierarchy is read from the
//! Organizations store ([`super::OrganizationHierarchy`]), rather than this
//! service keeping a second copy of the flag: a second copy could call an account
//! opted in that Compute Optimizer reports as `Inactive`, and the two services
//! would then disagree about one fact. A pure READ: nothing here writes to either
//! store.

use std::collections::BTreeSet;

use service_com_amazonaws_computeoptimizer_computeoptimizerservice::state as compute_optimizer;

use super::caller_account_id;

/// The accounts Compute Optimizer holds an opt-in for, as a SNAPSHOT: taken once
/// per call, so the lock on that service's store is not held while this
/// service's store is written — exactly how the organization hierarchy is read
/// ([`super::OrganizationHierarchy`]).
///
/// Empty while the engine bears no Compute Optimizer store at all: with no record
/// of an opt-in anywhere, no account has opted in.
#[derive(Debug, Clone, Default)]
pub struct ComputeOptimizerOptIns {
    /// Every account id whose Compute Optimizer enrollment opted it in.
    opted_in: BTreeSet<String>,
}

impl ComputeOptimizerOptIns {
    /// Read the opt-ins out of the Compute Optimizer store reachable from
    /// `engine`. A READ: it stores nothing.
    ///
    /// Compute Optimizer records the enrollment of the account it answers for
    /// and, for an organization, one record per member account of it, so both are
    /// collected: an account with a record in neither has never opted in.
    ///
    /// A member account counts as opted in from the moment the enrollment written
    /// for it opted it in, whether or not that enrollment has finished reaching
    /// it (`MemberAccountEnrollment::is_enrolled`, the transient `Pending` span
    /// included): the account HAS opted in, which is what this restriction asks.
    pub fn read<Eng: Send + Sync + 'static>(engine: &Eng) -> Self {
        let Some(state) = compute_optimizer::service_state(engine) else {
            return Self::default();
        };
        let store = state.lock();
        let mut opted_in: BTreeSet<String> = BTreeSet::new();
        if store.enrollment.is_opted_in() {
            opted_in.insert(caller_account_id());
        }
        for member in store.organization_members.iter_in_order() {
            if member.is_enrolled() {
                opted_in.insert(member.account_id.clone());
            }
        }
        Self { opted_in }
    }

    /// Has `account_id` opted in to Compute Optimizer?
    pub fn includes(&self, account_id: &str) -> bool {
        self.opted_in.contains(account_id)
    }
}
