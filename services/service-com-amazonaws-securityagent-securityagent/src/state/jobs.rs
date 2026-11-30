// SPDX-License-Identifier: CC0-1.0

//! The lifecycle vocabulary every JOB class of this service shares: the `JobStatus`
//! values a job carries and the span a clock-owed change of status takes.
//!
//! One concern, one module: the model gives the pentest jobs and the code review jobs ONE
//! `JobStatus` enum (`smithy_query(query="shape",shape="JobStatus")`), so the values and
//! the settle span are stated here once rather than per job class, and no two job classes
//! can disagree about the text of a status or about when an owed transition falls due.

use std::time::Duration;

/// The `JobStatus` a job that is running carries — the status a start leaves, and the one
/// a resume returns the job to.
pub const JOB_STATUS_IN_PROGRESS: &str = "IN_PROGRESS";

/// The `JobStatus` a stop leaves while cleanup runs: "Pentest job is being stopped"
/// (source: `smithy_query(query="shape",shape="JobStatus")`).
pub const JOB_STATUS_STOPPING: &str = "STOPPING";

/// The `JobStatus` a stopped job settles in: "Pentest job was stopped by the user".
pub const JOB_STATUS_STOPPED: &str = "STOPPED";

/// The `JobStatus` a pause leaves while the job checkpoints: "Pentest job is being
/// paused".
pub const JOB_STATUS_PAUSING: &str = "PAUSING";

/// The `JobStatus` a paused job settles in: "Pentest job is paused. A paused job can be
/// resumed from its last saved checkpoint within 7 days of the job's creation".
pub const JOB_STATUS_PAUSED: &str = "PAUSED";

/// The `JobStatus` a job that ran to the end of its own work settles in: "Pentest job
/// completed successfully" — the terminal status of a job nothing stopped.
pub const JOB_STATUS_COMPLETED: &str = "COMPLETED";

/// How long after the call that puts a job in a transient status its settled one falls
/// due: the span the real service spends on the cleanup, the checkpoint or the analysis
/// the transient status names ("The job transitions to a stopping state and then to
/// stopped after cleanup completes", source: the `StopPentestJob` operation doc).
///
/// CHOSEN, not cited: the model states the transitions but not their duration. It is the
/// same span this service's other clock-owed outcome uses
/// ([`super::VERIFICATION_SETTLE_AFTER`]), and it is never zero, so a caller that reads a
/// job straight after the call that started the transition still sees the transient
/// status the real service shows it.
pub const JOB_SETTLE_AFTER: Duration = Duration::from_secs(3);
