// SPDX-License-Identifier: CC0-1.0

//! The calls one emulated service makes to ANOTHER service's API ON THE CALLER'S BEHALF,
//! as the account's event history records them.
//!
//! Some of the API calls an account makes are not made by a client at all: a service makes
//! them for the client, while serving a call of its own. Amazon SQS asking KMS for a data
//! key so it can seal a message of an encrypted queue is the shape — the client called
//! `SendMessage`, and the `GenerateDataKey` that send needed was made by Amazon SQS.
//!
//! CloudTrail records such a call like any other management call of the account, with two
//! differences a reader can see:
//!
//! * the record belongs to the service that was CALLED — its `eventSource` and its
//!   operation's `eventName` — not to the service that made the call; and
//! * the `userIdentity` is the identity of the CLIENT whose call needed it, with
//!   `invokedBy` naming the service that made it on that client's behalf, which is how an
//!   auditor tells a call a service made for a client from one the client made itself.
//!
//! So the recording is the same store, the same identity resolution and the same bounds as
//! every other recorded call ([`crate::management_events`]): what this module adds is the
//! ONE place that builds such a record, so two services reaching a third on a caller's
//! behalf cannot report one differently.
//!
//! Recording is BEST EFFORT, like every other recorder in this tree: an engine that carries
//! no log (a unit test over a bare store) records nothing and the call it was made for is
//! served exactly as it would be otherwise.

use std::time::SystemTime;

use crate::management_events::{
    recorded_caller, recorded_user_agent, AuditedResource, ManagementEventLog,
    SessionAuditDirectory, PRINCIPAL_TYPE_AWS_SERVICE,
};

/// One call an emulated service made to another service's API for the caller it was
/// serving.
#[derive(Debug, Clone)]
pub struct OnBehalfOfCall {
    /// The operation that was called, as the CALLED service's model spells it
    /// (`GenerateDataKey`).
    pub event_name: String,
    /// The service that was called, in CloudTrail's `<endpoint-prefix>.amazonaws.com` form
    /// (`kms.amazonaws.com`).
    pub event_source: String,
    /// The service that made the call, in that same form (`sqs.amazonaws.com`) — the
    /// record's `userIdentity.invokedBy`.
    pub invoked_by: String,
    /// The Region the call was made in, which is the Region of the resource it was made
    /// for: a record is filed in the Region of the call it records.
    pub aws_region: String,
    /// Whether the called operation only READ state, which is the record's `readOnly`.
    pub read_only: bool,
    /// The parameters the call carried, as the record's `requestParameters`.
    pub request_parameters: serde_json::Value,
    /// The values it answered with, as the record's `responseElements`; `None` for a call
    /// whose answer the record does not carry — which is every answer holding key material.
    pub response_elements: Option<serde_json::Value>,
    /// The resources the called operation acted on, as the pairs CloudTrail reports in an
    /// event's `Resources` and a lookup by `ResourceType` or `ResourceName` selects on.
    ///
    /// Stated by the caller rather than derived here, and only for a resource the calling
    /// service RESOLVED before it made the call: a record naming a resource nothing resolved
    /// would be reported to such a lookup as fact. Empty is the answer for a call whose
    /// resource the caller cannot vouch for, which is what every record carried before this
    /// member existed.
    pub resources: Vec<AuditedResource>,
    /// The exception class the called service answered the call under, as the record's
    /// `errorCode`, with the sentence it stated as `errorMessage` — `None` for a call it
    /// served.
    ///
    /// A call the called service REFUSED is normally no record of this kind at all: the
    /// calling service relays the failure to its own caller, and the record of the refusal
    /// belongs to the service that refused it. What this member is for is the answer that
    /// refuses the call and SERVES the caller — a dry run, which "checks if your request will
    /// succeed" and is then always answered with the exception that says so — where the
    /// calling service got what it asked for and the record has to carry the class the call
    /// was answered under all the same.
    pub answered_as: Option<CalledServiceRefusal>,
}

/// The class an in-process call was answered under, when that answer is the one the calling
/// service asked for (see [`OnBehalfOfCall::answered_as`]).
#[derive(Debug, Clone)]
pub struct CalledServiceRefusal {
    /// The exception class, as the called service's model names it
    /// (`DryRunOperationException`) — the record's `errorCode`.
    pub code: String,
    /// The sentence that service stated with it — the record's `errorMessage`.
    pub message: String,
}

/// Record `call` in the account's event history as a call made on behalf of the caller of
/// `parts`, and answer the event's id.
///
/// `parts` is the request of the call the CLIENT made — the one this call was needed for —
/// because that is whose identity the record names: the access key id it was signed with,
/// the session that credential belongs to when the account's directory holds one, and the
/// user agent it sent.
///
/// `None` when the engine carries no event history, which records nothing.
///
/// The record is named by a request id of its own, because no id a client was answered
/// under belongs to this call. A service that KNOWS the id the called service answered its
/// in-process call under — because it goes on to report that id somewhere a caller can read
/// it — states it through [`record_on_behalf_of_answered`] instead, so the two cannot name
/// two different requests for one call.
pub fn record_on_behalf_of<Eng: Send + Sync + 'static>(
    engine: &Eng,
    parts: &::http::request::Parts,
    call: OnBehalfOfCall,
    now: SystemTime,
) -> Option<String> {
    record_on_behalf_of_answered(
        engine,
        parts,
        call,
        now,
        crate::query_error_envelope::new_request_id(),
    )
}

/// [`record_on_behalf_of`], with `request_id` as the id the CALLED service answered this
/// in-process call under — the record's `requestID`.
///
/// What a service reaches for when that id is reported somewhere else as well: the called
/// service's own state may name the call by it (KMS's usage tracking reports the request id
/// of the last cryptographic operation), and a reader joining the two surfaces has to find
/// one request rather than two. Everything else — the identity resolution, `invokedBy`, the
/// store and its bounds — is [`record_on_behalf_of`]'s.
pub fn record_on_behalf_of_answered<Eng: Send + Sync + 'static>(
    engine: &Eng,
    parts: &::http::request::Parts,
    call: OnBehalfOfCall,
    now: SystemTime,
    request_id: String,
) -> Option<String> {
    let log = management_event_log(engine)?;
    let caller = recorded_caller(parts);
    // The class the called service answered under, read off ONCE: a call it served states
    // neither member (see [`OnBehalfOfCall::answered_as`]).
    let (error_code, error_message) = call.answered_as.map_or((None, None), |answered| {
        (Some(answered.code), Some(answered.message))
    });
    // The session the caller's credential belongs to, when it is a temporary one the
    // account's directory holds: a call a role session needed is attributed to that session
    // and to the role that issued it, exactly as the session's own calls are.
    let session = caller
        .access_key_id
        .as_deref()
        .and_then(|access_key_id| {
            session_audit_directory(engine)
                .and_then(|directory| directory.lock().session(access_key_id).cloned())
        });
    let served = crate::management_events::ServedApiCall {
        event_name: call.event_name,
        event_source: call.event_source,
        aws_region: call.aws_region,
        read_only: call.read_only,
        access_key_id: caller.access_key_id,
        user_name: session
            .as_ref()
            .map_or(caller.user_name, |session| session.user_name.clone()),
        principal_type: session.as_ref().map_or_else(
            || caller.principal_type.to_string(),
            |session| session.principal_type.clone(),
        ),
        principal_id: session.as_ref().map(|session| session.principal_id.clone()),
        // A call signed with an AWS credential was authenticated by this account, not by an
        // external provider.
        identity_provider: None,
        // The one fact that tells this record from one the client made itself.
        invoked_by: Some(call.invoked_by),
        session,
        account_id: ::engine::emulator_account_id().to_string(),
        user_agent: recorded_user_agent(parts),
        // The call this record reports was made BY a service rather than over a client's own
        // connection — which is also why the record names that service where a client's
        // address would be — so there is no client transport to state and the record carries
        // no `tlsDetails`.
        transport: None,
        // The pairs CloudTrail reports in an event's `Resources` are not this recorder's to
        // invent: what it carries is what the CALLING service resolved before it made the
        // call, because a record naming a resource nothing resolved would be reported to a
        // lookup by `ResourceName` as fact.
        resources: call.resources,
        request_parameters: call.request_parameters,
        response_elements: call.response_elements,
        // A service making a call for a caller reports nothing beside the parameters it
        // made it with.
        additional_event_data: None,
        // A call that failed is not recorded here: the service that makes one of these calls
        // relays the failure to its own caller, and the record of the failed call belongs to
        // the service that refused it. The one exception is the answer that refuses the call
        // and serves the caller — a dry run (see [`OnBehalfOfCall::answered_as`]).
        error_code,
        error_message,
    };
    // The id the called service answered THIS call under — a client's own response names
    // the call the client made, not this one.
    // The guard is BOUND rather than used as a temporary: a local is released before the
    // handle it borrows, which a temporary at the end of this block would not be.
    let mut recording = log.lock();
    Some(recording.record_answered(served, now, request_id))
}

/// One call an emulated service made to another service's API AS ITS OWN SERVICE
/// PRINCIPAL — for a resource of the account rather than for a request a client made.
///
/// The other half of [`OnBehalfOfCall`]. Both record a call one service made to another,
/// and both name the service that made it; what differs is WHOSE call it is. A call a
/// service makes while serving a client's own request is that client's
/// ([`record_on_behalf_of`]). A call a service makes for a resource it is operating — the
/// decrypt an execution environment needs to open the code it is about to run, made long
/// after the create that stated the key returned — belongs to no principal of the account
/// at all: CloudTrail records it with the SERVICE as the identity
/// ([`PRINCIPAL_TYPE_AWS_SERVICE`]), named by `invokedBy` and carrying no credential, no
/// ARN and no account id, which is how a key owner tells a use of the key by the service
/// itself from one a principal of the account asked for.
#[derive(Debug, Clone)]
pub struct ServicePrincipalApiCall {
    /// The operation that was called, as the CALLED service's model spells it
    /// (`Decrypt`).
    pub event_name: String,
    /// The service that was called, in CloudTrail's `<endpoint-prefix>.amazonaws.com`
    /// form (`kms.amazonaws.com`).
    pub event_source: String,
    /// The service principal that made the call (`lambda.amazonaws.com`) — the record's
    /// `userIdentity.invokedBy`, and the whole of the identity it names.
    pub principal: String,
    /// The Region the call was made in, which is the Region of the resource it was made
    /// for.
    pub aws_region: String,
    /// Whether the called operation only READ state, which is the record's `readOnly`.
    pub read_only: bool,
    /// The parameters the call carried, as the record's `requestParameters`.
    pub request_parameters: serde_json::Value,
    /// The values it answered with, as the record's `responseElements`; `None` for a call
    /// whose answer the record does not carry — which is every answer holding key
    /// material.
    pub response_elements: Option<serde_json::Value>,
    /// The resources the called operation acted on, stated by the caller for the same
    /// reason [`OnBehalfOfCall::resources`] is: only a resource the calling service
    /// RESOLVED before it made the call.
    pub resources: Vec<AuditedResource>,
    /// The class the called service answered under, when that answer is the one the
    /// calling service asked for — see [`OnBehalfOfCall::answered_as`].
    pub answered_as: Option<CalledServiceRefusal>,
}

/// Record `call` in the account's event history as a call the service principal it names
/// made, and answer the event's id.
///
/// `None` when the engine carries no event history, which records nothing — best effort,
/// like every recorder in this tree.
///
/// Everything a record of a client's call reads off the request is absent here, because
/// there is no request: no access key id, no user name, no session, no user agent and no
/// client transport. What names the call is the service principal and the resources the
/// calling service resolved, and the record is named by a request id of its own.
pub fn record_by_service_principal<Eng: Send + Sync + 'static>(
    engine: &Eng,
    call: ServicePrincipalApiCall,
    now: SystemTime,
) -> Option<String> {
    Some(record_by_service_principal_in(
        &management_event_log(engine)?,
        call,
        now,
    ))
}

/// [`record_by_service_principal`], against the log HANDLE rather than the engine.
///
/// What a service's DATA PLANE reaches for: a listener answering requests long after the
/// call that published it returned is handed the stores it needs rather than the engine,
/// so the call it makes for one of the account's resources is recorded through the handle
/// it holds — the very log every other recorder of this tree writes to.
pub fn record_by_service_principal_in(
    log: &::engine::ServiceState<ManagementEventLog>,
    call: ServicePrincipalApiCall,
    now: SystemTime,
) -> String {
    let (error_code, error_message) = call.answered_as.map_or((None, None), |answered| {
        (Some(answered.code), Some(answered.message))
    });
    let served = crate::management_events::ServedApiCall {
        event_name: call.event_name,
        event_source: call.event_source,
        aws_region: call.aws_region,
        read_only: call.read_only,
        // No credential of the account signed this call, so the record names none — and
        // the identity it does name is the service, whose only field is `invokedBy`.
        access_key_id: None,
        user_name: None,
        principal_type: PRINCIPAL_TYPE_AWS_SERVICE.to_string(),
        principal_id: None,
        identity_provider: None,
        invoked_by: Some(call.principal),
        session: None,
        account_id: ::engine::emulator_account_id().to_string(),
        // No client made this call, so it sent no user agent and opened no connection of
        // its own: both members are left out of the record rather than filled in.
        user_agent: None,
        transport: None,
        resources: call.resources,
        request_parameters: call.request_parameters,
        response_elements: call.response_elements,
        additional_event_data: None,
        error_code,
        error_message,
    };
    // The guard is BOUND rather than used as a temporary, so it is released before the
    // handle it borrows.
    let mut recording = log.lock();
    recording.record(served, now)
}

/// The account's management-event log in the shared engine, or `None` for an engine that
/// carries none.
///
/// The SAME handle every recording service reaches, so a call recorded here and a call
/// recorded by the serving wrapper land in one log.
pub fn management_event_log<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ManagementEventLog>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ManagementEventLog>)
}

/// The account's directory of live sessions in that same engine: what lets a record of a
/// call made with a temporary credential name the session it was made with.
pub fn session_audit_directory<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<SessionAuditDirectory>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<SessionAuditDirectory>)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The request a client made, signed with `access_key_id` in its credential scope.
    fn client_request(access_key_id: &str) -> ::http::request::Parts {
        let request = ::http::Request::builder()
            .method("POST")
            .uri("/")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/us-east-1/sqs/\
                     aws4_request, SignedHeaders=host, Signature=0"
                ),
            )
            .header("user-agent", "aws-sdk-rust/probe")
            .body(())
            .expect("a well-formed request");
        request.into_parts().0
    }

    /// One call of `event_name`, made by `invoked_by` against `event_source`.
    fn call(event_name: &str, event_source: &str, invoked_by: &str) -> OnBehalfOfCall {
        OnBehalfOfCall {
            event_name: event_name.to_string(),
            event_source: event_source.to_string(),
            invoked_by: invoked_by.to_string(),
            aws_region: "us-east-1".to_string(),
            read_only: true,
            request_parameters: serde_json::json!({"keyId": "a-key"}),
            response_elements: None,
            resources: vec![AuditedResource::new(
                "AWS::KMS::Key",
                "arn:aws:kms:us-east-1:000000000000:key/a-key",
            )],
            answered_as: None,
        }
    }

    /// The record names the CALLED service and the operation called, and carries the
    /// caller's own identity with `invokedBy` naming the service that made the call. The
    /// rows differ along which service made which call for which caller.
    #[test]
    fn a_record_names_the_called_service_and_the_calling_service_principal() {
        let engine = ::engine::InMemoryEngine::new();
        let rows = [
            (
                "a data key an SQS send needed",
                "AKIDTEST",
                "GenerateDataKey",
                "kms.amazonaws.com",
                "sqs.amazonaws.com",
            ),
            (
                "a data key an S3 put needed",
                "AKIDOTHER",
                "GenerateDataKey",
                "kms.amazonaws.com",
                "s3.amazonaws.com",
            ),
            (
                "a role an assumed-role session's service call needed",
                "ASIASESSION",
                "Decrypt",
                "kms.amazonaws.com",
                "sqs.amazonaws.com",
            ),
        ];
        for (case, access_key_id, event_name, event_source, invoked_by) in rows {
            let parts = client_request(access_key_id);
            let recorded = record_on_behalf_of(
                &engine,
                &parts,
                call(event_name, event_source, invoked_by),
                SystemTime::now(),
            );
            assert!(
                recorded.is_some(),
                "case {case:?}: the shared engine carries event history, so the call must be \
                 recorded, got {recorded:?}"
            );
            let log = management_event_log(&engine).expect("the engine carries event history");
            let held = log.lock();
            let event = held
                .iter()
                .next_back()
                .expect("the record just written is the newest one")
                .to_cloudtrail_event_json();
            for (member, expected) in [
                ("eventName", event_name),
                ("eventSource", event_source),
            ] {
                assert_eq!(
                    event[member],
                    serde_json::json!(expected),
                    "case {case:?}: expected {member} {expected:?}, got {event}"
                );
            }
            assert_eq!(
                event["userIdentity"]["invokedBy"],
                serde_json::json!(invoked_by),
                "case {case:?}: expected invokedBy {invoked_by:?}, got {event}"
            );
            assert_eq!(
                event["userIdentity"]["accessKeyId"],
                serde_json::json!(access_key_id),
                "case {case:?}: the record names the CALLER's credential, got {event}"
            );
            assert!(
                event["responseElements"].is_null(),
                "case {case:?}: a call whose answer the record does not carry records none, \
                 got {event}"
            );
            assert_eq!(
                event["resources"][0]["ARN"],
                serde_json::json!("arn:aws:kms:us-east-1:000000000000:key/a-key"),
                "case {case:?}: the record names the resource the calling service resolved, \
                 got {event}"
            );
        }
    }

    /// RULE: a call a service made AS ITS OWN SERVICE PRINCIPAL names the service as the
    /// whole of the identity — `userIdentity.type` `AWSService` with `invokedBy` naming it,
    /// and none of the fields that describe a principal of the account — while a call made
    /// for a CALLER names that caller with `invokedBy` beside it. The rows differ along which
    /// service made which call for which resource.
    #[test]
    fn a_service_principals_own_call_names_the_service_as_the_identity() {
        let engine = ::engine::InMemoryEngine::new();
        let rows = [
            ("a decrypt an execution environment needed", "Decrypt", "lambda.amazonaws.com"),
            ("a decrypt a delivery needed", "Decrypt", "firehose.amazonaws.com"),
            (
                "a data key a distribution's fetch needed",
                "GenerateDataKey",
                "cloudfront.amazonaws.com",
            ),
        ];
        for (case, event_name, principal) in rows {
            let recorded = record_by_service_principal(
                &engine,
                ServicePrincipalApiCall {
                    event_name: event_name.to_string(),
                    event_source: "kms.amazonaws.com".to_string(),
                    principal: principal.to_string(),
                    aws_region: "us-east-1".to_string(),
                    read_only: true,
                    request_parameters: serde_json::json!({"keyId": "a-key"}),
                    response_elements: None,
                    resources: vec![AuditedResource::new(
                        "AWS::KMS::Key",
                        "arn:aws:kms:us-east-1:000000000000:key/a-key",
                    )],
                    answered_as: None,
                },
                SystemTime::now(),
            );
            assert!(
                recorded.is_some(),
                "case {case:?}: the shared engine carries event history, so the call must be \
                 recorded, got {recorded:?}"
            );
            let log = management_event_log(&engine).expect("the engine carries event history");
            let held = log.lock();
            let event = held
                .iter()
                .next_back()
                .expect("the record just written is the newest one")
                .to_cloudtrail_event_json();
            assert_eq!(
                event["userIdentity"]["type"],
                serde_json::json!(PRINCIPAL_TYPE_AWS_SERVICE),
                "case {case:?}: expected the service's own identity type, got {event}"
            );
            assert_eq!(
                event["userIdentity"]["invokedBy"],
                serde_json::json!(principal),
                "case {case:?}: expected invokedBy {principal:?}, got {event}"
            );
            assert_eq!(
                event["eventName"],
                serde_json::json!(event_name),
                "case {case:?}: expected eventName {event_name:?}, got {event}"
            );
            for absent in ["accessKeyId", "arn", "accountId", "userName", "principalId"] {
                assert!(
                    event["userIdentity"][absent].is_null(),
                    "case {case:?}: a service principal's own call names no {absent} of the \
                     account, got {event}"
                );
            }
            assert_eq!(
                event["resources"][0]["ARN"],
                serde_json::json!("arn:aws:kms:us-east-1:000000000000:key/a-key"),
                "case {case:?}: the record names the resource the calling service resolved, \
                 got {event}"
            );
        }
    }

    /// RULE: the class a call was answered under is the record's `errorCode`, with the
    /// sentence the called service stated as `errorMessage` — and a call it SERVED carries
    /// neither. The rows differ along whether the answer was the one the calling service
    /// asked for (a dry run) or the ordinary served answer.
    #[test]
    fn the_class_a_call_was_answered_under_is_what_the_record_states() {
        let engine = ::engine::InMemoryEngine::new();
        let rows = [
            ("a served call", None, serde_json::Value::Null, serde_json::Value::Null),
            (
                "a dry run, answered by the exception that says so",
                Some(CalledServiceRefusal {
                    code: "DryRunOperationException".to_string(),
                    message: "The request would have succeeded, but the DryRun option is set."
                        .to_string(),
                }),
                serde_json::json!("DryRunOperationException"),
                serde_json::json!(
                    "The request would have succeeded, but the DryRun option is set."
                ),
            ),
        ];
        for (case, answered_as, expected_code, expected_message) in rows {
            let parts = client_request("AKIDTEST");
            let mut probe = call("GenerateDataKey", "kms.amazonaws.com", "lambda.amazonaws.com");
            probe.answered_as = answered_as;
            record_on_behalf_of(&engine, &parts, probe, SystemTime::now());
            let log = management_event_log(&engine).expect("the engine carries event history");
            let held = log.lock();
            let event = held
                .iter()
                .next_back()
                .expect("the record just written is the newest one")
                .to_cloudtrail_event_json();
            assert_eq!(
                event["errorCode"], expected_code,
                "case {case:?}: expected errorCode {expected_code}, got {event}"
            );
            assert_eq!(
                event["errorMessage"], expected_message,
                "case {case:?}: expected errorMessage {expected_message}, got {event}"
            );
        }
    }
}
