// SPDX-License-Identifier: CC0-1.0

//! Whether the customer managed KMS key a resource would be encrypted under is one KMS
//! resolves at all — the pre-flight the creates that take a `KmsKeyId` run BEFORE the
//! resource is stored.
//!
//! NO CONNECTION IS OPENED BY ANY OF THIS, and nothing of the host is read. The question
//! travels over the emulator's own IN-PROCESS dispatch: the shared reading below hands it to
//! the KMS client the core builds on `ctx.callback().http_client()`, the connector that calls
//! another emulated service inside this process, so no socket is opened, no name is resolved,
//! no credential of the developer's is used or forwarded, and the only KMS that can answer is
//! this emulator's own in-memory one. The `https://kms.<region>.amazonaws.com` URL such a
//! client carries is how that connector ADDRESSES the service it dispatches to, not a host
//! anything dials, and the Region in it is a Region label the shared client validates before
//! it is used — a caller-supplied value cannot name an authority, an account or an endpoint
//! outside this emulator.
//!
//! `KmsKeyId` is "a key identifier for an Amazon Web Services KMS customer managed key"
//! (`CreateGeofenceCollectionRequest$KmsKeyId`, `CreateTrackerRequest$KmsKeyId`), so creating
//! such a resource resolves the identifier against the service that owns keys: the member's
//! `@length` can say only that the value is some text, never that a key it resolves to is
//! held. A key that does not resolve could never encrypt anything the resource holds, so the
//! create is refused with the `ValidationException` (HTTP 400) both of them model rather than
//! accepted into a resource whose encryption nothing backs.
//!
//! NOTHING IS DECIDED HERE. The reading of the identifier, the in-process call and the
//! judgement of its answer are the tree's one reading of a caller-supplied key identifier
//! ([`::service_common::kms_key::key_lookup_refusal`]), which resolves an ARN in the Region
//! that ARN names, treats a key of another account as none of this emulator's to hold, and
//! reports only the answers that are about the KEY. This module says WHEN this service asks,
//! which member it asks about, and how the answer is WORDED — so the two creates cannot judge
//! the same value differently.
//!
//! What is relayed is the emulated KMS's own answer about the key the request named: AWS's own
//! Location backend resolves the identifier with an SDK client of its own, so the sentence a
//! refused create carries is that SDK's rendering of a failed call — the called service and
//! operation, the status and the id of the answer, then the error class and the sentence
//! ([`relayed_kms_failure`]) — and nothing of this service's own wording. Every value in it
//! comes from the answer this emulator's KMS gave: there is no upstream account, no host
//! principal and no foreign request id for it to carry.

/// The service name the SDK that made the call reports KMS under, and the operation it
/// called: a key identifier is resolved with `DescribeKey`.
///
/// The names are the WORDING of the relayed sentence. The call itself is this emulator's
/// in-process dispatch to its own KMS, which this module's header states.
const KMS_SERVICE: &str = "KMS";
const DESCRIBE_KEY: &str = "DescribeKey";

/// The sentence a create is refused with when the emulator's KMS does not resolve the key
/// `kms_key_id` names, and `None` when nothing it answered says the key is not there —
/// including a request that names no key at all, which is a resource encrypted under no
/// customer managed key and has nothing to ask about.
///
/// `request_region` is the Region the call was signed for, which is where a key named by an id
/// or an alias lives. The question is dispatched IN PROCESS, as this module's header states,
/// so no caller-supplied value reaches a socket, a resolver or a credential.
///
/// A READ: it asks the emulator's own KMS and judges the answer, and changes nothing anywhere.
pub async fn refusal(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    request_region: &str,
    kms_key_id: Option<&str>,
) -> Option<String> {
    let identifier = kms_key_id.map(str::trim).filter(|value| !value.is_empty())?;
    let refused =
        ::service_common::kms_key::key_lookup_refusal(ctx, request_region, identifier).await?;
    Some(relayed_kms_failure(&refused))
}

/// The emulated KMS's refusal as the SDK a Location backend calls it with renders a failed
/// call: the operation that failed, the status it failed with, that answer's own id, and the
/// error class followed by the sentence.
///
/// The fixed text is that SDK's; the variable parts are the status, the id, the code and the
/// sentence of the in-process call that was actually made ([`refusal`]), so nothing outside
/// this emulator can appear in it.
fn relayed_kms_failure(refused: &::service_common::kms_key::RefusedKeyLookup) -> String {
    let ::service_common::kms_key::RefusedKeyLookup {
        code,
        message,
        status,
        request_id,
    } = refused;
    format!(
        "operation error {KMS_SERVICE}: {DESCRIBE_KEY}, https response error StatusCode: \
         {status}, RequestID: {request_id}, {code}: {message}"
    )
}

#[cfg(test)]
mod tests {
    use super::relayed_kms_failure;
    use ::service_common::kms_key::RefusedKeyLookup;

    /// RULE: the relayed sentence states the called operation, the status and request id of
    /// the answer, and the error class and sentence KMS answered — in that order, with
    /// nothing of this service's own wording around it.
    ///
    /// The rows differ along what the rule generalises over: the error class, the status, the
    /// identifier form the sentence names and the request id.
    #[test]
    fn a_relayed_kms_failure_states_the_call_and_the_answer() {
        let rows: &[(&str, RefusedKeyLookup, &str)] = &[
            (
                "an alias nothing holds",
                RefusedKeyLookup {
                    code: "NotFoundException".to_string(),
                    message: "Alias arn:aws:kms:us-east-1:000000000000:alias/absent is not \
                              found."
                        .to_string(),
                    status: 400,
                    request_id: "11111111-2222-4333-8444-555555555555".to_string(),
                },
                "operation error KMS: DescribeKey, https response error StatusCode: 400, \
                 RequestID: 11111111-2222-4333-8444-555555555555, NotFoundException: Alias \
                 arn:aws:kms:us-east-1:000000000000:alias/absent is not found.",
            ),
            (
                "an identifier that is no key ARN",
                RefusedKeyLookup {
                    code: "InvalidArnException".to_string(),
                    message: "Invalid arn not-an-arn".to_string(),
                    status: 400,
                    request_id: "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee".to_string(),
                },
                "operation error KMS: DescribeKey, https response error StatusCode: 400, \
                 RequestID: aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee, InvalidArnException: Invalid \
                 arn not-an-arn",
            ),
        ];
        for (case, refused, expected) in rows {
            let relayed = relayed_kms_failure(refused);
            assert_eq!(
                relayed, *expected,
                "case {case:?}: expected {expected:?}, got {relayed:?}"
            );
        }
    }
}
