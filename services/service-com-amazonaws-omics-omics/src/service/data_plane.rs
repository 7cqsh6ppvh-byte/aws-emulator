// SPDX-License-Identifier: CC0-1.0

//! WHICH of this API's planes is serving the request, for the wording that is a fact about
//! the OPERATION rather than about the constraint it refused.
//!
//! This model serves three sets of operations on three endpoints of their own, as each
//! operation's `@endpoint` host prefix states: the READ/WRITE DATA PLANE on `storage-`
//! ([`DATA_PLANE`]), and the control planes on `control-storage-` and `workflows-`. The
//! data plane's refusals are worded differently from the control planes'
//! ([`super::validation`]), and the member path a refusal carries cannot tell the two apart:
//! `id` is a path label of the data plane's read set read AND of half the control plane's
//! reads, so a decision keyed on the member name alone states one plane's refusal the other
//! plane's way.
//!
//! None of the plumbing that closes that gap is this service's:
//! [`service_common::restated_refusal`] is the fleet's one home for it, and
//! [`DATA_PLANE_LAYER`] is its wrapper, handed back from `Service::override_operation` for a
//! request the data plane serves. It serves the modelled operation the generated routing
//! table names — so the framework keeps the whole deserialize → validate → handle →
//! serialize walk and every status, code and word it answers with — with the served
//! operation in scope for the run, read back by [`served_data_plane_input`] when the refusal
//! seam is asked for the words.
//!
//! The layer carries this service's other per-operation answer too, because the request it
//! announces for is served here: the media type a stored file's bytes are labelled with
//! ([`super::payload_media_type`]), which only the data plane's two payload reads produce.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema::Schema;
use service_common::restated_refusal::{served_operation, RestatedRefusalOperation};

/// The operations this model serves on its own `storage-` endpoint — the read/write data
/// plane, as opposed to the `control-storage-` and `workflows-` control planes — beside the
/// generated INPUT schema each one's request bindings are read from.
///
/// Source: the `@endpoint` trait of each operation
/// (`smithy_query(query="operation", operation="<op>")` reports it as
/// `endpoint.hostPrefix`). Sorted by operation name, which [`serves_the_data_plane`] relies
/// on for `binary_search` and `the_data_plane_is_sorted` pins.
pub(crate) const DATA_PLANE: &[(&str, &Schema)] = &[
    (
        "CompleteMultipartReadSetUpload",
        crate::ops::types::COMPLETE_MULTIPART_READ_SET_UPLOAD_INPUT_SCHEMA,
    ),
    ("GetReadSet", crate::ops::types::GET_READ_SET_INPUT_SCHEMA),
    ("GetReference", crate::ops::types::GET_REFERENCE_INPUT_SCHEMA),
    (
        "UploadReadSetPart",
        crate::ops::types::UPLOAD_READ_SET_PART_INPUT_SCHEMA,
    ),
];

/// Whether `routing_key` names an operation of this API's data plane ([`DATA_PLANE`]).
pub(crate) fn serves_the_data_plane(routing_key: &str) -> bool {
    DATA_PLANE
        .binary_search_by_key(&routing_key, |(operation, _)| operation)
        .is_ok()
}

/// The input schema of the DATA PLANE operation serving this request, or `None` when the
/// request being served is a control plane's — or when there is no served operation at all,
/// which is the refusal the router raises before an operation is reached.
pub(crate) fn served_data_plane_input() -> Option<&'static Schema> {
    let served = served_operation()?;
    DATA_PLANE
        .binary_search_by_key(&served.as_str(), |(operation, _)| operation)
        .ok()
        .map(|found| DATA_PLANE[found].1)
}

/// `resp` as this service answers it, for a request the layer below served: the media type
/// this API's storage endpoint labels a stored file's bytes with, on the two reads that
/// answer with one ([`super::payload_media_type`]).
///
/// The words a refusal travels with are already in the body the walk rendered, so nothing is
/// noted and nothing is restated here.
fn with_this_services_media_type(
    req: &RtRequest,
    resp: RtResponse,
    _noted: Option<String>,
) -> RtResponse {
    match served_operation() {
        Some(served) if super::payload_media_type::answers_with_a_file_payload(&served) => {
            super::payload_media_type::ANNOUNCED_FILE_PAYLOAD.announce_for(req, resp)
        }
        _ => resp,
    }
}

/// The layer every data-plane operation of this service is served through: the fleet's
/// wrapper, which puts the served operation in scope for the whole run (read back by
/// [`served_data_plane_input`]) and answers what the run rendered through
/// [`with_this_services_media_type`].
///
/// A `static` so the reference `Service::override_operation` hands back outlives the call,
/// and one value for the whole process because the wrapper holds nothing per service but
/// that one function.
pub(crate) static DATA_PLANE_LAYER: RestatedRefusalOperation =
    RestatedRefusalOperation::new(with_this_services_media_type);

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the data plane is the set of operations the model serves on its own `storage-`
    /// endpoint. The rows span all four of them, both control planes' reads and writes, and
    /// an operation of the workflows plane.
    #[test]
    fn only_a_storage_endpoint_operation_serves_the_data_plane() {
        // (the operation, whether the model serves it on the `storage-` endpoint)
        let rows: &[(&str, bool)] = &[
            ("GetReadSet", true),
            ("GetReference", true),
            ("UploadReadSetPart", true),
            ("CompleteMultipartReadSetUpload", true),
            ("GetReadSetMetadata", false),
            ("ListReadSetUploadParts", false),
            ("GetReferenceStore", false),
            ("DeleteReferenceStore", false),
            ("CreateMultipartReadSetUpload", false),
            ("StartRun", false),
        ];
        for (operation, serves) in rows {
            assert_eq!(
                serves_the_data_plane(operation),
                *serves,
                "case {operation:?}: expected serves_the_data_plane = {serves}"
            );
        }
    }

    /// [`DATA_PLANE`] is searched by `binary_search`, which a list out of order answers
    /// wrongly for.
    #[test]
    fn the_data_plane_is_sorted() {
        let names: Vec<&str> = DATA_PLANE.iter().map(|(operation, _)| *operation).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(
            names, sorted,
            "expected the data plane's operations sorted, got {names:?}"
        );
    }

    /// Outside a served operation there is no operation's wording to apply, so no input is
    /// in hand — the refusal the router raises before an operation is reached.
    #[tokio::test]
    async fn no_served_operation_names_no_data_plane_input() {
        assert!(
            served_data_plane_input().is_none(),
            "expected no data-plane input outside a served operation"
        );
    }
}
