// SPDX-License-Identifier: CC0-1.0

//! @op ListTextTranslationJobs
//!
//! Lists the batch translation jobs this account has submitted, as
//! `DescribeTextTranslationJob` reports each one: the records come from this
//! service's store and every property — the status the clock owes the job, the
//! documents it read and translated, the locations it was submitted with — is
//! derived from the stored record, so a submission is listed as what it was
//! started as.
//!
//! A listing answers ONE page and a cursor to resume it with, and it reads only
//! the jobs that page holds, so the work one request does is the page the
//! caller asked for rather than the whole store.
//!
//! Shared types live in `super::types`; the stored job and the status it reports
//! live in [`crate::state::batch_translation`].
//!
//! ---
//!
//! # Modeled contract for `ListTextTranslationJobs`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-translate-awsshinefrontendservice-20170701/smithy-model/com-amazonaws-translate-awsshinefrontendservice-20170701.json")
//! ```
//!
//! Gets a list of the batch translation jobs that you have submitted.
//!
//! ## Input
//!
//! * `Filter` (TextTranslationJobFilter) — The parameters that specify which batch
//!   translation jobs to retrieve. Filters include job name, job status, and submission time.
//!   You can only set one filter at a time.
//! * `MaxResults` (MaxResultsInteger, range 1..500) — The maximum number of results to return
//!   in each page. The default value is 100.
//! * `NextToken` (NextToken, len 0..8192, pattern ^\p{ASCII}{0,8192}$) — The token to request
//!   the next page of results.
//!
//! ## Output
//!
//! * `NextToken` (NextToken, len 0..8192, pattern ^\p{ASCII}{0,8192}$) — The token to use to
//!   retrieve the next page of results. This value is null when there are no more results to
//!   return.
//! * `TextTranslationJobPropertiesList` (TextTranslationJobPropertiesList) — A list
//!   containing the properties of each job that is returned.
//!
//! ## Errors
//!
//! * `InternalServerException` (HTTP 500) — An internal server error occurred. Retry your
//!   request.
//! * `InvalidFilterException` (HTTP 400) — The filter specified for the operation is not
//!   valid. Specify a different filter.
//! * `InvalidRequestException` (HTTP 400) — The request that you made is not valid. Check
//!   your request to determine why it's not valid and then retry the request.
//! * `TooManyRequestsException` (HTTP 429) — You have made too many requests within a short
//!   period of time. Wait for a short time and then try your request again.

#[allow(unused_imports)]
use super::types::*;

use std::time::SystemTime;

use crate::state::{
    decode_page_token, encode_page_token, invalid_request, page_size, service_state,
    JOB_PAGE_TOKEN,
};

/// How many jobs a page holds when the request names no `MaxResults`: "The
/// default value is 100" (`smithy_query shape=ListTextTranslationJobsRequest
/// member=MaxResults`).
const DEFAULT_PAGE_SIZE: i32 = 100;

/// The `InvalidFilterException` a request stating more than one filter is
/// refused with: "You can only set one filter at a time"
/// (`smithy_query shape=ListTextTranslationJobsRequest member=Filter`), stated
/// as the sentence the model documents for the error class
/// (`smithy_query shape=InvalidFilterException`).
fn invalid_filter() -> ListTextTranslationJobsError {
    ListTextTranslationJobsErrorModeled::InvalidFilterException(InvalidFilterException {
        message: Some(
            "The filter specified for the operation is not valid. Specify a different filter."
                .to_string(),
        ),
    })
    .into()
}

/// A stored instant as the seconds since the epoch a filter's timestamp is
/// compared against.
fn epoch_seconds(at: SystemTime) -> f64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

/// Whether one stored job is in the listing the request asked for.
///
/// A filter admits the jobs it names and no others: by the name the submission
/// gave the job, by the status the job is in AT THIS INSTANT — the one a
/// describe of it reports — or by when it was submitted.
fn matches(
    job: &crate::state::batch_translation::TranslationJob,
    filter: Option<&TextTranslationJobFilter>,
    now: SystemTime,
) -> bool {
    let Some(filter) = filter else {
        return true;
    };
    if let Some(name) = filter.job_name.as_deref() {
        if job.job_name.as_deref() != Some(name) {
            return false;
        }
    }
    if let Some(status) = filter.job_status.as_deref() {
        if job.status(now) != status {
            return false;
        }
    }
    let submitted = epoch_seconds(job.submitted_at);
    if let Some(before) = filter.submitted_before_time.as_ref() {
        if submitted >= before.as_secs_f64() {
            return false;
        }
    }
    if let Some(after) = filter.submitted_after_time.as_ref() {
        if submitted <= after.as_secs_f64() {
            return false;
        }
    }
    true
}

/// How many of a filter's members the request stated.
fn stated_filters(filter: Option<&TextTranslationJobFilter>) -> usize {
    let Some(filter) = filter else {
        return 0;
    };
    usize::from(filter.job_name.is_some())
        + usize::from(filter.job_status.is_some())
        + usize::from(filter.submitted_before_time.is_some())
        + usize::from(filter.submitted_after_time.is_some())
}

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `ListTextTranslationJobsError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-translate-awsshinefrontendservice-20170701.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `ListTextTranslationJobsError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.translate#ListTextTranslationJobs")]
#[derive(Debug)]
pub enum ListTextTranslationJobsErrorModeled {
    InternalServerException(InternalServerException),
    InvalidFilterException(InvalidFilterException),
    InvalidRequestException(InvalidRequestException),
    TooManyRequestsException(TooManyRequestsException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::list_text_translation_jobs::ListTextTranslationJobsError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type ListTextTranslationJobsError = crate::scaffolded::Scaffolded<ListTextTranslationJobsErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<ListTextTranslationJobsErrorModeled> for ListTextTranslationJobsError {
    fn from(modeled: ListTextTranslationJobsErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `ListTextTranslationJobs` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct ListTextTranslationJobs<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> ListTextTranslationJobs<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for ListTextTranslationJobs<Eng>
{
    type Input = ListTextTranslationJobsInput;
    type Output = ListTextTranslationJobsOutput;
    type Error = ListTextTranslationJobsError;

    const NAME: &'static str = "ListTextTranslationJobs";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::LIST_TEXT_TRANSLATION_JOBS_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::LIST_TEXT_TRANSLATION_JOBS_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let _ = ctx;
        let state = service_state(&*self.engine).ok_or_else(|| {
            ListTextTranslationJobsErrorModeled::InternalServerException(
                InternalServerException {
                    message: Some("the batch translation job store is unavailable".to_string()),
                },
            )
        })?;
        let now = SystemTime::now();

        // "You can only set one filter at a time."
        if stated_filters(input.filter.as_ref()) > 1 {
            return Err(invalid_filter());
        }

        // A cursor this listing never issued is refused rather than read as a
        // job id: the token is opaque to the caller, so the only tokens that
        // can resume a page are the ones a previous page handed back.
        let resume_after = match input.next_token.as_deref().filter(|token| !token.is_empty()) {
            None => None,
            Some(token) => match decode_page_token(JOB_PAGE_TOKEN, token) {
                Some(job_id) => Some(job_id),
                None => {
                    return Err(ListTextTranslationJobsErrorModeled::InvalidRequestException(
                        invalid_request(),
                    )
                    .into())
                }
            },
        };

        // The page size the caller asked for bounds the work this request does,
        // whatever the store holds.
        let page_size = page_size(Some(input.max_results.unwrap_or(DEFAULT_PAGE_SIZE)));

        let store = state.lock();
        let mut page = Vec::new();
        let mut next_token = None;
        let mut last_included: Option<&str> = None;
        for (job_id, job) in &store.jobs {
            if resume_after
                .as_deref()
                .is_some_and(|last| job_id.as_str() <= last)
            {
                continue;
            }
            if !matches(job, input.filter.as_ref(), now) {
                continue;
            }
            if page.len() >= page_size {
                // At least one job is left over, so hand back a cursor that
                // resumes strictly after the job this page ENDED on — not
                // after the one that did not fit, which would skip it.
                next_token =
                    last_included.map(|job_id| encode_page_token(JOB_PAGE_TOKEN, job_id));
                break;
            }
            page.push(job.properties(now));
            last_included = Some(job_id.as_str());
        }

        Ok(ListTextTranslationJobsOutput {
            text_translation_job_properties_list: Some(page),
            next_token,
        })
    }
}
