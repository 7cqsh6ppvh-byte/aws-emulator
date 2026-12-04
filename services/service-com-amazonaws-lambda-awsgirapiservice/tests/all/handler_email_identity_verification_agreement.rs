// SPDX-License-Identifier: CC0-1.0

//! WHAT TWO CALLERS READ OF ONE EMAIL IDENTITY: AWS Lambda, Amazon SES API v2, IAM and the
//! token service on ONE engine, a `python3.x` function whose code does `import boto3` and
//! reads an identity with a client for the email service, and the same read made by a client
//! of the service itself.
//!
//! RULE: a read of an email identity resolves the ONE verification record the account holds
//! for that identity, so at one moment every authorized caller is answered the same
//! verification state for it — the identity's class, its `VerificationStatus`, whether it is
//! verified for sending, whether feedback forwarding is on, its DKIM state and the reason the
//! search for its records last failed — whichever credential the request is signed with and
//! whichever call path it arrives on: a client of the service, or the bundled SDK inside a
//! running function signed as the session of its own execution role. A read never leaves the
//! record in a state the next caller does not see, so the two readings cannot disagree about
//! one identity.
//!
//! The rows differ along what the rule generalises over: WHICH identity is read — an address
//! identity of its own, a domain identity, and an address inside that domain identity, whose
//! DKIM state is resolved from the domain's record rather than its own — and WHICH state the
//! identity's verification is in when the two callers read it: the move the clock owes it
//! still owed, and that move materialised. Every row is asserted on both sides of the same
//! instant: what the guest's SDK read back, and what a client of SES v2 itself reads.
//!
//! The deploy path (the role IAM holds, the packaged upload, the wait for `Active`, the
//! invocation that answers terminally) is [`crate::cli_deployed_email_sender`]'s, so this
//! suite drives those steps rather than a second copy of them. What the sibling suites pin
//! and this one does not repeat: `handler_email_service_action_grants.rs` drives what a
//! handler's email-service call is REFUSED with when no document in force allows the action
//! (`AccessDeniedException`, HTTP 403, IAM's own sentence, and no output member at all), and
//! `handler_email_sdk.rs` the binding classes a handler's SES v2 calls take.
//!
//! The suite RUNS handlers, so it takes the target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]): this emulator serves at
//! most `state::execution::max_concurrent_runs` invocations at once for the whole process.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The whole deploy path — the role IAM holds, the packaged upload, the wait for `Active` and
// the invocation that answers terminally — belongs to the suite that first needed it.
use crate::cli_deployed_email_sender::{
    email, emulator, given_active_function, given_execution_role, invoke,
};
// The statement builders every role in this target is written with.
use crate::event_source_mapping_role_access::{allow, logs_only};
use crate::invoke_request_id::one_invocation_stream_at_a_time;

/// The action namespace the email service's operations are published under, which a policy
/// statement spells (`smithy_query(query="service_info")`: `arnNamespace` and `sigv4Name`
/// alike are `ses`).
const ACTION_NAMESPACE: &str = "ses";

/// The operation both callers make, which is the action the run's role is granted.
const READ_ACTION: &str = "GetEmailIdentity";

/// IAM's any-resource wildcard: the grant is about the ACTION here, since which identity the
/// run may read is not what this suite separates.
const EVERY_RESOURCE: &str = "*";

/// The execution role the run is made under, and the function that runs as it.
const ROLE: &str = "handler-identity-agreement";
const FUNCTION: &str = "handler-identity-agreement";

/// The identities the rows read: an address identity of its own, a domain identity, and an
/// address INSIDE that domain identity — whose DKIM state the service resolves from the
/// domain's own record, so it is the row where the two readings have the most to disagree
/// about.
const ADDRESS_IDENTITY: &str = "reader-probe@agreement.example.net";
const DOMAIN_IDENTITY: &str = "agreement.example.com";
const ADDRESS_IN_DOMAIN: &str = "notices@agreement.example.com";

/// The `VerificationStatus` an identity whose verification move is still owed reports, and the
/// one it reports once that move has been materialised
/// (`smithy_query(query="shape",shape="VerificationStatus")`: `PENDING`, `SUCCESS`, `FAILED`,
/// `TEMPORARY_FAILURE`, `NOT_STARTED`).
const PENDING: &str = "PENDING";
const VERIFIED: &str = "SUCCESS";

/// How long a clock-owed transition is given to fall due before this suite gives up.
///
/// Generous on purpose: the spans themselves are short, and this is the budget for the host
/// getting round to them, not a limit under test.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long this suite waits between two reads of the same clock-owed transition.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How far out the verification move is held while the rows read an identity that is still
/// waiting for it.
///
/// Far enough that no row can race it: the state under test is the one the create leaves the
/// identity in, and the two readings of it are made whenever the host gets round to them.
const HELD_OFF: Duration = Duration::from_secs(3600);

/// The handler every run executes: it builds a client for the email service at module scope
/// and reads each identity the event names, reporting the whole answer the SDK gave it — so
/// the invocation's payload IS what the guest read.
const HANDLER_SOURCE: &str = r#"
import datetime

import boto3
import botocore.exceptions

SES = boto3.client("sesv2")


def _reported(value):
    """`value` as JSON, which is what an invocation's payload has to be.

    An SDK hands a member the called service models as a timestamp over as a `datetime`, so a
    handler reporting a whole answer renders each instant in it as its ISO-8601 text.
    """
    if isinstance(value, datetime.datetime):
        return value.isoformat()
    if isinstance(value, dict):
        return {name: _reported(held) for name, held in value.items()}
    if isinstance(value, list):
        return [_reported(held) for held in value]
    return value


def handler(event, context):
    read = {}
    for identity in event["identities"]:
        try:
            answered = SES.get_email_identity(EmailIdentity=identity)
        except botocore.exceptions.ClientError as error:
            read[identity] = {
                "ok": False,
                "code": error.response["Error"]["Code"],
                "message": error.response["Error"]["Message"],
                "status": error.response["ResponseMetadata"]["HTTPStatusCode"],
            }
        except Exception as error:
            read[identity] = {
                "ok": False,
                "not_made": "%s: %s" % (type(error).__name__, error),
            }
        else:
            read[identity] = {
                "ok": True,
                "answered": _reported(
                    {
                        name: value
                        for name, value in answered.items()
                        if name != "ResponseMetadata"
                    }
                ),
            }
    return {"read": read}
"#;

/// The identities the rows read, in the order a run reads them.
fn identities() -> Vec<&'static str> {
    vec![ADDRESS_IDENTITY, DOMAIN_IDENTITY, ADDRESS_IN_DOMAIN]
}

/// The VERIFICATION RECORD a read of one identity resolved, as the members `GetEmailIdentity`
/// reports it through — the projection both callers' answers are compared as, so a difference
/// in any of them is a difference about the identity rather than about the reader.
///
/// The INSTANTS the answer also carries are deliberately not in it: the search for an
/// identity's records runs on the service's own cadence, so when it last ran is a value that
/// moves on by itself between any two reads, and the two callers render an instant
/// differently anyway (the SDK hands the guest a `datetime`, a client of the service reads the
/// wire form). What the record SAYS about the verification — the class, the status, the
/// sending flag, the feedback flag, the DKIM state and the reason the last search failed — is
/// what one identity can have only one of.
fn verification_record(answered: &Value) -> Value {
    let dkim = &answered["DkimAttributes"];
    let mail_from = &answered["MailFromAttributes"];
    // Compared as a SET: the token set is what an identity's owner publishes, and nothing in
    // either reading promises an order for it.
    let mut tokens: Vec<String> = dkim["Tokens"]
        .as_array()
        .map(|listed| {
            listed
                .iter()
                .map(|token| token.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    tokens.sort();
    json!({
        "IdentityType": answered["IdentityType"],
        "VerificationStatus": answered["VerificationStatus"],
        "VerifiedForSendingStatus": answered["VerifiedForSendingStatus"],
        "FeedbackForwardingStatus": answered["FeedbackForwardingStatus"],
        "ConfigurationSetName": answered["ConfigurationSetName"],
        "DkimStatus": dkim["Status"],
        "DkimSigningEnabled": dkim["SigningEnabled"],
        "DkimSigningAttributesOrigin": dkim["SigningAttributesOrigin"],
        "DkimNextSigningKeyLength": dkim["NextSigningKeyLength"],
        "DkimTokens": tokens,
        "MailFromBehaviorOnMxFailure": mail_from["BehaviorOnMxFailure"],
        "VerificationErrorType": answered["VerificationInfo"]["ErrorType"],
        "Policies": answered["Policies"],
        "Tags": answered["Tags"],
    })
}

/// Create `identity` through the service's own API, as a client creates one.
async fn given_identity(router: &MultiServiceRouter, identity: &str) {
    email(
        router,
        &format!("the identity {identity}"),
        "POST",
        "/v2/email/identities",
        &serde_json::to_vec(&json!({ "EmailIdentity": identity }))
            .expect("the create body serializes"),
        200,
    )
    .await;
}

/// One identity read by a CLIENT of the email service, which must be served.
async fn client_read(router: &MultiServiceRouter, what: &str, identity: &str) -> Value {
    email(
        router,
        what,
        "GET",
        &format!("/v2/email/identities/{identity}"),
        &[],
        200,
    )
    .await
}

/// Move the verification instant every identity of the store carries to `due_at`, on the one
/// record every operation of the service reads.
///
/// It stands in for the EVIDENCE the service completes a verification on and this suite serves
/// none of — the recipient of the message following its link, the Easy DKIM records appearing
/// in the domain's own DNS: held out, the identity is still waiting for its move; moved into
/// the past, the move the clock owes is due and the next read materialises it.
fn verification_due_at(engine: &engine::InMemoryEngine, due_at: SystemTime) {
    let state = engine
        .state::<service_com_amazonaws_sesv2_simpleemailservice_v2::state::ComAmazonawsSesv2SimpleemailserviceV2State>();
    for record in state.lock().identities.values_mut() {
        record.verification_due_at = due_at;
    }
}

/// Read every identity from INSIDE a run of the function, and answer what the guest's SDK gave
/// it, per identity.
async fn in_function_reads(router: &MultiServiceRouter, case: &str) -> Value {
    let (signal, payload) = invoke(
        router,
        case,
        FUNCTION,
        &json!({ "identities": identities() }),
    )
    .await;
    assert_eq!(
        signal, None,
        "case {case:?}: expected the run to answer without a function error, got {payload}"
    );
    payload["read"].clone()
}

/// What the guest's SDK read of `identity`, asserted to be a served read rather than a refusal
/// or a call the SDK could not make.
fn served(reads: &Value, case: &str, identity: &str) -> Value {
    let read = &reads[identity];
    assert_eq!(
        read["ok"],
        json!(true),
        "case {case:?}/{identity:?}: expected the in-function read to be served, got {read}"
    );
    read["answered"].clone()
}

/// Both callers' readings of every identity, at one verification state of the account.
async fn both_callers_agree(
    router: &MultiServiceRouter,
    case: &str,
    expected_status: &str,
    expected_verified: bool,
) {
    let reads = in_function_reads(router, case).await;
    for identity in identities() {
        let what = format!("case {case:?}/{identity:?}");
        let in_function = served(&reads, case, identity);
        let client = client_read(router, &what, identity).await;

        // What the record says, read where a client reads it: the state the identity is in at
        // this moment, which is what the rule's two readings are of.
        assert_eq!(
            client["VerificationStatus"],
            json!(expected_status),
            "{what}: expected the client's read to report {expected_status}, got {client}"
        );
        assert_eq!(
            client["VerifiedForSendingStatus"],
            json!(expected_verified),
            "{what}: expected the client's read to report VerifiedForSendingStatus \
             {expected_verified}, got {client}"
        );

        // And the one the run made of the same record, member for member.
        assert_eq!(
            verification_record(&in_function),
            verification_record(&client),
            "{what}: expected one verification record for both callers, the run read \
             {in_function} and the client read {client}"
        );
    }
}

/// Hold the verification move off, read the identities both ways, then let the move fall due
/// and read them both ways again: one record, two callers, at each state it is in.
#[tokio::test]
async fn one_email_identity_reads_the_same_to_a_handler_and_to_a_client() {
    let _stream = one_invocation_stream_at_a_time().await;
    let (router, engine) = emulator();

    let role = given_execution_role(
        &router,
        ROLE,
        json!([
            logs_only(),
            allow(ACTION_NAMESPACE, &[READ_ACTION], EVERY_RESOURCE)
        ]),
    )
    .await;
    given_active_function(&router, FUNCTION, HANDLER_SOURCE, &role).await;

    for identity in identities() {
        given_identity(&router, identity).await;
    }

    // While the evidence a verification completes on has not arrived, the identity is still
    // waiting for its move, however long the host takes over the two readings.
    verification_due_at(
        &engine,
        SystemTime::now()
            .checked_add(HELD_OFF)
            .expect("an instant after now"),
    );
    both_callers_agree(
        &router,
        "the verification move the clock owes is still owed",
        PENDING,
        false,
    )
    .await;

    // The move falls due, and the first read of each identity materialises it: the wait is for
    // the CONDITION, so it looks again until it holds instead of sleeping for a fixed span.
    verification_due_at(
        &engine,
        SystemTime::now()
            .checked_sub(Duration::from_secs(1))
            .expect("an instant before now"),
    );
    for identity in identities() {
        let what = format!("the verification of {identity} falls due");
        let deadline = std::time::Instant::now() + SETTLE_DEADLINE;
        loop {
            let read = client_read(&router, &what, identity).await;
            if read["VerifiedForSendingStatus"] == json!(true) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "setup {what}: expected the verification the clock owes to fall due, last read \
                 {read}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
    both_callers_agree(
        &router,
        "the verification move the clock owed has been materialised",
        VERIFIED,
        true,
    )
    .await;
}
