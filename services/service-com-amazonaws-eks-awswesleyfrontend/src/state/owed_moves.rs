// SPDX-License-Identifier: CC0-1.0

//! The asynchronous moves this service's clock owes its records: WHEN they fall due, and
//! what a caller reading inside the span one runs in is told.
//!
//! Every asynchronous move of this service is recorded the same way: the call that accepts
//! it writes the transient status onto the record together with the instant the clock owes
//! the next status at, and whichever later call finds that instant passed materialises the
//! move ([`ComAmazonawsEksAwswesleyfrontendState::materialize_due_transitions`]).
//!
//! THE RULE, for a reporting call as much as for a mutating one: a call is answered from
//! the store as it stands at the instant the request ARRIVES. It materialises the
//! transitions that are already due by then — a move the clock owed at that instant
//! whether or not anybody called — and nothing else: no call starts, skips, brings forward
//! or WAITS OUT a transition that is not yet due. So the transient status a record carries
//! from the accepting call until the clock owes the next one is reported to every caller
//! that reads inside that span (`CREATING`, `UPDATING`, `DELETING`, a certificate
//! authority's `ACTIVATING` signing status, its `IN_PROGRESS` trust distribution, an
//! insights refresh's `IN_PROGRESS`, an `Update`'s `InProgress`), and every state refusal
//! that goes with it — the second change refused while an update runs, the activation
//! refused before the trust distribution completes — stands for that whole span. Amazon
//! EKS publishes those statuses as the ones a client polls on ("During an update, the
//! cluster status moves to UPDATING... When the update is complete... the cluster status
//! moves to Active", `UpdateClusterConfig`; "you can track this through the CA's
//! distributionStatus", `CreateCertificateAuthority`), which a caller can only read if the
//! call it makes inside the span answers with them.

use super::*;

/// The window inside which every move this service's clock owes a record falls due: the
/// LONGEST span it owes any of them ([`CLUSTER_DELETION_DELAY`], which is also
/// [`NODEGROUP_DELETION_DELAY`] and [`FARGATE_PROFILE_DELETION_DELAY`]).
///
/// Nothing that is NOT one of this service's compressed transitions — a term, a validity
/// period, a window measured in days — falls inside it, so an instant further out than
/// this window is one no transition of this service is owed at.
pub const OWED_MOVE_SETTLEMENT_WINDOW: Duration = CLUSTER_DELETION_DELAY;
