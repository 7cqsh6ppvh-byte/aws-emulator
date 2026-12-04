// SPDX-License-Identifier: CC0-1.0

//! The `ProtocolType` member a recorded FUOTA-task read carries, which this model snapshot
//! declares nowhere.
//!
//! # The gap this closes
//!
//! A FUOTA task is created FOR one protocol family, named by the technology member the create
//! carried, and a read of the task reports that family beside the task's own settings: every
//! recorded 200 from the FUOTA-task read carries a top-level `ProtocolType` alongside the
//! members `GetFuotaTaskResponse` declares. The model snapshot this crate is generated from
//! declares no such member on any shape — `smithy_query(query="shape",
//! shape="GetFuotaTaskResponse")` lists Arn/Id/Status/Name/Description/LoRaWAN/
//! FirmwareUpdateImage/FirmwareUpdateRole/CreatedAt/RedundancyPercent/FragmentSizeBytes/
//! FragmentIntervalMS/Descriptor and nothing else, and the service model holds no
//! `ProtocolType` shape at all.
//!
//! A member the model declares on no shape cannot be a field of a generated shape
//! (`smithy_macros::smithy` refuses a field corresponding to no Smithy member), so neither a
//! handler nor the schema serializer in this crate can write it. It is written HERE instead,
//! over the body the framework's own serializer just rendered, at the seam this service
//! already runs every answered request through ([`super::refusal_envelope`]).
//!
//! # What it reports
//!
//! The family is read off the body being answered: the task's own technology member
//! ([`PROTOCOL_FAMILIES`]), which the reader projects out of the stored task record, names the
//! family the task was created for. Nothing is invented for a body carrying no such member —
//! there is then no protocol family in the record to report.
//!
//! The model binds exactly ONE technology member over a FUOTA task
//! (`smithy_query(query="shape", shape="CreateFuotaTaskRequest,LoRaWANFuotaTaskGetInfo")`:
//! `LoRaWAN`), so the table has one row today; a snapshot that gained a second family needs a
//! row, not a second rule.
//!
//! Only the FUOTA-task READ is rewritten ([`FUOTA_TASK_READS`]). The create answers an
//! Arn/Id pair rather than a task body, the listing answers the `FuotaTask` summary shape
//! (Id/Arn/Name, no technology member), and the multicast-group read — whose own recordings
//! this crate's suites replay without the member — carries its own `LoRaWAN` member and no
//! protocol family, so the member belongs to this read rather than to every body that
//! happens to carry a technology member.
//!
//! The rewrite ITSELF is not this module's: the body is read and written back value by value
//! through the shared plumbing every service whose wire carries an unmodelled member uses
//! ([`service_common::success_body_members`]), so every value the renderer wrote — a
//! creation timestamp's own digits above all — is written back byte for byte, and a response
//! this rule owns nothing about (a failure, a streamed body, another operation's answer) is
//! left exactly as the renderer wrote it.
//!
//! REMOVE this rewrite when the model is refreshed to a snapshot that declares the member:
//! it is then a field of the output shape like any other, and `tests/all/fuota_task_*.rs`
//! pins the wire form either way.

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::service_common::restated_refusal::{served_operation, RestatedRefusalOperation};
use ::service_common::success_body_members::{raw_value, with_rewritten_success_body, RawObject};

/// The operations whose success body IS a FUOTA task's own record — see the module header for
/// why the create, the listing and the multicast-group read are not among them.
const FUOTA_TASK_READS: [&str; 1] = ["GetFuotaTask"];

/// The member the recorded wire carries the family under.
const PROTOCOL_TYPE: &str = "ProtocolType";

/// The protocol family each technology member of a FUOTA task names, one row per member the
/// model binds over a task (see the module header for the `smithy_query` call).
const PROTOCOL_FAMILIES: [(&str, &str); 1] = [("LoRaWAN", "LoRaWAN")];

/// `body` as this service sends it for `operation` — the protocol family the task it carries
/// was created for — or `None` when this rule owns nothing about it: another operation's
/// answer, a body that is not a JSON object, one already carrying the member, and one
/// carrying no technology member to read the family off.
#[must_use]
pub fn served_success_body(operation: &str, body: &[u8]) -> Option<Vec<u8>> {
    if !FUOTA_TASK_READS.contains(&operation) {
        return None;
    }
    // The family's own bytes, rendered before the object that borrows them is built.
    let family = {
        let object: RawObject = ::serde_json::from_slice(body).ok()?;
        if object.contains_key(PROTOCOL_TYPE) {
            return None;
        }
        let (_, family) = PROTOCOL_FAMILIES
            .iter()
            .find(|(member, _)| object.contains_key(*member))?;
        ::serde_json::to_string(family).ok()?
    };
    let mut object: RawObject = ::serde_json::from_slice(body).ok()?;
    object.insert(PROTOCOL_TYPE.to_string(), raw_value(family.as_bytes())?);
    ::serde_json::to_vec(&object).ok()
}

/// The wrapper this service hands back from `Service::override_operation`: it serves the
/// routed operation, reports the member the recorded wire carries on a success
/// ([`served_success_body`]), and answers a refusal the framework rendered in the envelope of
/// the stack fronting the request ([`super::refusal_envelope::with_refusal_envelope`]).
///
/// A `static` so the reference that seam returns outlives the call, and one value for the
/// whole process because the wrapper holds nothing per service but that one function.
pub static SERVED_RESPONSE: RestatedRefusalOperation =
    RestatedRefusalOperation::new(with_served_response);

/// `resp` as this service answers it, for a response to `req`, with `withheld` the words
/// `Service::override_refusal` stated for the stack that withholds the rejected value.
///
/// The two halves cannot collide: the member is written onto a SUCCESS body alone, and the
/// envelope is restated on a FAILURE the framework's own refusal renderer wrote.
#[must_use]
pub fn with_served_response(
    req: &RtRequest,
    resp: RtResponse,
    withheld: Option<String>,
) -> RtResponse {
    let operation = served_operation().unwrap_or_default();
    let served = with_rewritten_success_body(resp, |body| served_success_body(&operation, body));
    super::refusal_envelope::with_refusal_envelope(req, served, withheld)
}

#[cfg(test)]
mod tests {
    //! The rewriting rule, driven on bodies built by hand. The wire behaviour it adds up to
    //! is `tests/all/fuota_task_reported_members.rs`.

    use super::*;
    use ::serde_json::Value;

    /// RULE: the member is on the wire naming the family the task's own technology member
    /// names, and every other value the body carried is written back unchanged. The rows
    /// differ along what the task's record projected beside it.
    #[test]
    fn the_member_names_the_family_the_task_carries() {
        // (case, the body the renderer wrote, the family the read reports)
        let rows: &[(&str, &str, &str)] = &[
            (
                "a task whose settings name a band",
                r#"{"Id":"t-1","LoRaWAN":{"RfRegion":"US915"},"CreatedAt":1795849740}"#,
                "LoRaWAN",
            ),
            (
                "a task whose settings are empty",
                r#"{"Id":"t-2","LoRaWAN":{},"CreatedAt":1795849740}"#,
                "LoRaWAN",
            ),
            (
                "a task in a FUOTA session",
                r#"{"Id":"t-3","Status":"In_FuotaSession","LoRaWAN":{"RfRegion":"EU868","StartTime":1795849800},"CreatedAt":1795849740}"#,
                "LoRaWAN",
            ),
        ];

        for (case, body, family) in rows {
            let rewritten = served_success_body("GetFuotaTask", body.as_bytes())
                .unwrap_or_else(|| panic!("case {case:?}: expected a rewritten body"));
            let document: Value =
                ::serde_json::from_slice(&rewritten).expect("the rewritten body is JSON");
            assert_eq!(
                document[PROTOCOL_TYPE].as_str(),
                Some(*family),
                "case {case:?}: expected the family {family:?}, got {document}"
            );
            let carried: Value = ::serde_json::from_str(body).expect("the row's body is JSON");
            for (member, value) in carried.as_object().expect("an object") {
                assert_eq!(
                    &document[member], value,
                    "case {case:?}: expected {member} written back unchanged, got {document}"
                );
            }
        }
    }

    /// RULE: a timestamp's own digits are written back byte for byte — no number the renderer
    /// wrote is re-rendered. The rows differ along the digits a renderer can write.
    #[test]
    fn a_rendered_number_is_written_back_byte_for_byte() {
        for (case, rendered) in [
            ("a whole second", "1795849740"),
            ("a trailing zero a shorter rendering would drop", "1.2500"),
            ("a large count", "18446744073709551615"),
        ] {
            let body = format!(r#"{{"LoRaWAN":{{}},"CreatedAt":{rendered}}}"#);
            let rewritten = served_success_body("GetFuotaTask", body.as_bytes())
                .unwrap_or_else(|| panic!("case {case:?}: expected a rewritten body"));
            let answered = String::from_utf8(rewritten).expect("the rewritten body is text");
            assert!(
                answered.contains(&format!("\"CreatedAt\":{rendered}")),
                "case {case:?}: expected {rendered} written back unchanged, got {answered}"
            );
        }
    }

    /// Nothing to rewrite: an operation this rule does not cover, a body carrying no
    /// technology member, one that already carries the member, one that is not an object and
    /// one that is not JSON.
    #[test]
    fn a_body_this_rule_does_not_own_is_left_alone() {
        // (case, the operation, the body)
        let rows: &[(&str, &str, &str)] = &[
            (
                "the task listing, whose entries are a summary shape",
                "ListFuotaTasks",
                r#"{"FuotaTaskList":[{"Id":"t-1","LoRaWAN":{}}]}"#,
            ),
            (
                "the multicast group read, which carries its own settings",
                "GetMulticastGroup",
                r#"{"Id":"g-1","LoRaWAN":{"RfRegion":"US915"}}"#,
            ),
            (
                "a task body with no technology member",
                "GetFuotaTask",
                r#"{"Id":"t-1","CreatedAt":1795849740}"#,
            ),
            (
                "a body already carrying the member",
                "GetFuotaTask",
                r#"{"Id":"t-1","LoRaWAN":{},"ProtocolType":"LoRaWAN"}"#,
            ),
            ("not an object", "GetFuotaTask", "[]"),
            ("not JSON", "GetFuotaTask", "<Error/>"),
        ];

        for (case, operation, body) in rows {
            assert!(
                served_success_body(operation, body.as_bytes()).is_none(),
                "case {case:?}: the body must be left alone"
            );
        }
    }

    /// A failure is never rewritten: its body is this service's own refusal, whose wording
    /// belongs to the refusal envelope's path.
    #[test]
    fn a_failure_body_is_left_alone() {
        let refusal = r#"{"Message":"no such task","LoRaWAN":{}}"#;
        let resp = RtResponse::new(
            ::aws_smithy_runtime_api::http::StatusCode::try_from(404u16).expect("a status"),
            ::aws_smithy_types::body::SdkBody::from(refusal),
        );
        let answered = with_rewritten_success_body(resp, |body| {
            served_success_body("GetFuotaTask", body)
        });
        assert_eq!(
            answered.body().bytes().expect("bytes"),
            refusal.as_bytes(),
            "a failure body must be byte-identical"
        );
    }
}
