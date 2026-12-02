// SPDX-License-Identifier: CC0-1.0

//! How this service refuses a request it cannot take one of its JOBS from.
//!
//! Every job this service mints is addressed by one input member — an archive export's
//! `ExportId`, an archive search's `SearchId`, an address-list import job's `JobId` — and
//! each way a request fails to identify a job through one has its own sentence, carried by
//! the modelled `ValidationException` and so by its `Message` member: `Invalid ` followed by
//! the member's name as the model spells it when the value is one this service will not take
//! ([`crate::state::invalid_identifier_message`]), and
//! [`crate::state::NO_RESOURCE_IDENTIFIER`] when the request carries no value for the member
//! at all.
//!
//! The handlers already state the first for a value that names no job — this service has no
//! job to speak about either way, so what it refuses is the MEMBER. The other half — a value
//! outside the member's own modelled constraint (`ExportId` and `SearchId` are `@length
//! 1..64`, `JobId` is `@length 1..255` with `@pattern ^[a-zA-Z0-9-]+$`), and a request
//! carrying none — is refused BEFORE any handler runs, by the framework's
//! deserialize-and-validate walk, which words every service's refusal alike (`1 validation
//! error detected: Value '…' at '…' failed to satisfy constraint: …`) in an envelope whose
//! only members are `__type` and a lowercase `message`. That is not what this service
//! answers: the refusals recorded for both are this service's own `ValidationException`,
//! whose `Message` carries the sentences above.
//!
//! Two things are needed to say that, and both are reached through the workspace's own
//! plumbing rather than inlined here:
//!
//! * the WORDS, chosen at the framework's refusal seam
//!   ([`smithy_server_runtime::Service::override_refusal`], which is handed the violations
//!   alone) from the violation and the operation being served
//!   (`service_common::restated_refusal::served_operation`), and recorded for this request
//!   with `note_refusal`; and
//! * the ENVELOPE, which only the rendered response can state: the text moves from the
//!   framework's synthetic `message` member into the `Message` the model declares, through
//!   `service_common::error_detail_member::with_restated_detail_member`, called by
//!   `service_common::restated_refusal::RestatedRefusalOperation` — the wrapper this service
//!   serves its routable requests through.
//!
//! Only a failure body whose `__type` names the one shape this rule owns is rewritten, and
//! only when words were noted for that request, so every other answer of every other
//! operation is returned byte for byte as the renderer wrote it.

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::aws_smithy_schema_server::{constraints, ViolationKind};
use ::smithy_server_runtime::{Refusal, Refused};

/// The wire error code of the shape this refusal travels as, as its model declares it
/// (`smithy_query(query="shape",shape="ValidationException")`:
/// `com.amazonaws.mailmanager#ValidationException`, `@error client`, `@httpError 400`).
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The error shapes whose rendered body this rule rewrites: the one class it words.
const RESTATED_SHAPES: [&str; 1] = [VALIDATION_EXCEPTION];

/// The member the framework's own pre-handler renderer writes a failure's text in.
const FRAMEWORK_DETAIL_MEMBER: &str = "message";

/// The member this service's model declares that text in
/// (`ValidationException$Message`), and so the one its wire carries.
const MODELLED_DETAIL_MEMBER: &str = "Message";

/// How this service words `refusal`, when it is one of a job identifier: the code the shape
/// renders under and the sentence the condition carries, noted for the response that follows.
///
/// Which member each operation addresses its job by is [`super::job_identifier`]'s to state.
///
/// `None` for every other refusal — one of another member, of an operation that takes no job
/// identifier, or raised before any operation was served (the authentication refusal, where
/// `served_operation` names none) — which keeps the framework's own wording.
pub(super) fn restated(refusal: &Refusal) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    let operation = ::service_common::restated_refusal::served_operation()?;
    let member = super::job_identifier::member_of(&operation)?;
    // A violation names the member in the lowerCamel path spelling both the deserializer and
    // the constraint walk build (`constraints::path`), so the model's own spelling of the
    // member is converted to it rather than compared as written.
    let path = constraints::path::member(member);
    let violation = violations
        .iter()
        .find(|violation| violation.path == path)?;
    let message = match violation.kind {
        // The request carried no value for the member at all: a different statement from a
        // value this service will not take.
        ViolationKind::MissingRequiredMember => crate::state::NO_RESOURCE_IDENTIFIER.to_string(),
        _ => crate::state::invalid_identifier_message(member),
    };
    // Recorded for the response the framework is about to render, which is where the envelope
    // this service answers in can be stated.
    ::service_common::restated_refusal::note_refusal(&message);
    Some(Refused {
        code: VALIDATION_EXCEPTION.to_string(),
        message,
    })
}

/// How this service answers one served request: the response as the framework rendered it,
/// with a refusal this service worded ([`restated`]) moved into the body member its model
/// declares the text in.
///
/// Nothing else is touched: a response for which no words were noted — every success, and
/// every failure this rule does not word — is returned exactly as it was rendered.
pub(super) fn restate(
    _req: &RtRequest,
    resp: RtResponse,
    noted: Option<String>,
) -> RtResponse {
    match noted {
        Some(words) => ::service_common::error_detail_member::with_restated_detail_member(
            resp,
            &RESTATED_SHAPES,
            FRAMEWORK_DETAIL_MEMBER,
            MODELLED_DETAIL_MEMBER,
            &words,
        ),
        None => resp,
    }
}
