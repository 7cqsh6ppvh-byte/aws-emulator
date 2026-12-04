// SPDX-License-Identifier: CC0-1.0

//! The application runtimes this service publishes, and the data processing unit sizes
//! each one supports.
//!
//! `ListApplicationDPUSizes` is documented "Returns the supported DPU sizes for the
//! supported application runtimes (for example, Athena notebook version 1)", so the set
//! this module holds IS the catalog that listing reports: it is the service's own rather
//! than anything a request wrote — no operation adds to it or takes from it, which is why
//! two listings of it report the same entries.
//!
//! Each side of an entry has its own source:
//!
//! * the runtime ids are the RUNTIMES a Spark application of this service is composed of —
//!   the coordinator that orchestrates the work, the notebook server that serves the
//!   notebook, and the worker that runs the application code — which is the catalog Athena
//!   publishes. `ApplicationDPUSizes$ApplicationRuntimeId` names "Athena notebook version 1"
//!   only as an EXAMPLE of such an id (it is the notebook version a session names under
//!   `StartSessionRequest$NotebookVersion`), so the member's example is not the catalog's
//!   content;
//! * its supported sizes are the DPU counts a unit of that runtime's compute may be asked
//!   for, which `EngineConfiguration$CoordinatorDpuSize` and
//!   `EngineConfiguration$DefaultExecutorDpuSize` bound with a `@range` of 1 to 1 — "An
//!   executor is the smallest unit of compute that a notebook session can request from
//!   Athena. The default is 1."
//!
//! So the sizes this catalog publishes are exactly the sizes a `StartSession` naming them
//! is accepted with, and the ones it refuses are the ones outside that modelled range.

use super::*;

use crate::ops::types::ApplicationDPUSizes;

/// The coordinator runtime: "A coordinator is a special executor that orchestrates processing
/// work and manages other executors in a notebook session"
/// (`EngineConfiguration$CoordinatorDpuSize`). The id is the service's own spelling, which is
/// what a client looking a runtime up by id matches on. Within the 1 to 128 characters
/// `ApplicationDPUSizes$ApplicationRuntimeId` admits.
pub const PYSPARK_COORDINATOR_RUNTIME_ID: &str = "PySpark Cordinator";

/// The notebook-server runtime: the Jupyter server a session downloads and serves a notebook
/// through (`EngineConfiguration$AdditionalConfigs`).
pub const NOTEBOOK_SERVER_RUNTIME_ID: &str = "Notebook Server";

/// The worker runtime: "An executor is the smallest unit of compute that a notebook session
/// can request from Athena" (`EngineConfiguration$DefaultExecutorDpuSize`).
pub const PYSPARK_WORKER_RUNTIME_ID: &str = "PySpark Worker";

/// The smallest number of data processing units a unit of a notebook runtime's compute can
/// be asked for: the `@range` minimum of `CoordinatorDpuSize` and `DefaultExecutorDpuSize`,
/// which is also the default those members document.
pub const MIN_RUNTIME_DPU_SIZE: i32 = 1;

/// The largest such number: the `@range` maximum of those same two members. The range is a
/// single point today, so the catalog below publishes one size per runtime.
pub const MAX_RUNTIME_DPU_SIZE: i32 = 1;

/// Every application runtime this service publishes, in the order a listing reports them,
/// each paired with the DPU sizes it supports.
///
/// One ROW PER RUNTIME, and the sizes of each row are derived from the modelled bounds above
/// rather than written out, so the sizes a listing publishes cannot drift from the sizes a
/// session start is accepted with.
pub fn supported_application_dpu_sizes() -> Vec<ApplicationDPUSizes> {
    [
        PYSPARK_COORDINATOR_RUNTIME_ID,
        NOTEBOOK_SERVER_RUNTIME_ID,
        PYSPARK_WORKER_RUNTIME_ID,
    ]
    .into_iter()
    .map(|runtime| ApplicationDPUSizes {
        application_runtime_id: Some(runtime.to_string()),
        supported_dpu_sizes: Some((MIN_RUNTIME_DPU_SIZE..=MAX_RUNTIME_DPU_SIZE).collect()),
    })
    .collect()
}

/// The cursor a `ListApplicationDPUSizes` page hands back: the catalog it is paging — one
/// the whole account shares, since the operation models no member that narrows it — and the
/// position to resume at.
fn application_dpu_sizes_cursor(position: usize) -> String {
    format!("applicationdpusizes{CURSOR_SEPARATOR}{ACCOUNT_SCOPE}{CURSOR_SEPARATOR}{position}")
}

impl ComAmazonawsAthenaAmazonathenaState {
    /// The `NextToken` a `ListApplicationDPUSizes` page resumed at `position` hands back.
    pub fn application_dpu_sizes_page_token(&self, position: usize) -> String {
        ::hex::encode(
            self.page_token_key
                .mint(&application_dpu_sizes_cursor(position)),
        )
    }

    /// The position `token` resumes an application-runtime listing at, or `None` for a token
    /// this store did not mint for THAT listing.
    pub fn application_dpu_sizes_page_position(&self, token: &str) -> Option<usize> {
        let cursor = self.page_cursor(token)?;
        cursor_position(&cursor, "applicationdpusizes", ACCOUNT_SCOPE)
    }
}
