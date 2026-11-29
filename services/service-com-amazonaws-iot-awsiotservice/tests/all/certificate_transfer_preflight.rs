// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the PRE-FLIGHT stage of the certificate-transfer plane:
//! what `TransferCertificate` and `CancelCertificateTransfer` resolve and refuse before
//! either of them reports anything.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! request signed for the `iot` signing name — so what is asserted is what an AWS SDK
//! client would see, not an internal function's return value.
//!
//! The rules under test:
//!
//! * a transfer moves a certificate from the account that holds it to ANOTHER account, so
//!   a request whose destination is the account that already owns it asks for nothing the
//!   service can do: it is refused `InvalidRequestException` (HTTP 400), on the request
//!   alone and before any certificate is resolved or written, so every other precondition
//!   of the operation — the status the certificate is in, the policies attached to it,
//!   whether the id names a certificate at all — is reached only by a request that names a
//!   destination a transfer could reach;
//! * `CancelCertificateTransfer` "Cancels a pending transfer for the specified
//!   certificate", so the pending transfer the id names is resolved first and an id with
//!   none under it is refused `ResourceNotFoundException` (HTTP 404) naming that id,
//!   rather than answered with the modelled empty success body a real cancellation
//!   answers — which a caller could not tell apart from one.
//!
//! The tables span what those rules generalise over rather than one request: each status a
//! certificate can be in when the transfer is attempted (including the two a transfer is
//! otherwise refused for), every form `transferMessage` takes on the wire, a certificate
//! holding an attached policy, a certificate already on its way to another account, an id
//! the account holds no certificate under, the region the call is signed for, destination
//! accounts across the modelled 12-digit form — including ones that differ from the owning
//! account in a single digit, which a transfer must still serve — and, for the
//! cancellation, several forms of a well-formed id the account holds nothing under, a
//! certificate in no transfer in each status, and a transfer already taken back.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::state::{
    CERTIFICATE_STATUS_ACTIVE, CERTIFICATE_STATUS_INACTIVE, CERTIFICATE_STATUS_PENDING_TRANSFER,
    CERTIFICATE_STATUS_REVOKED,
};
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The account id every emulated ARN carries, which is the account that owns every
/// certificate this emulator holds (`emulator_server::EMULATOR_ACCOUNT_ID`).
const ACCOUNT_ID: &str = "000000000000";
/// The region the harness signs for unless a case names another.
const REGION: &str = "us-east-1";
/// The maximum length of a `transferMessage`: the member is modelled `length 0..128`
/// (`smithy_query(query="operation",operation="TransferCertificate")`).
const MAX_TRANSFER_MESSAGE: usize = 128;
/// The sentence AWS IoT refuses a transfer to the certificate's own account with. It
/// interpolates nothing, so it is the whole message for every such request.
const SELF_TRANSFER_MESSAGE: &str = "Cannot perform a self-transfer";
/// The `x-amzn-errortype` AWS IoT names the shape it refuses a request its validation layer
/// will not accept with: the shape name qualified with the service's API doc namespace.
const INVALID_REQUEST: &str = "InvalidRequestException:http://iot.amazonaws.com/doc/2015-10-02/";
/// The `x-amzn-errortype` the certificate-transfer plane names the not-found shape with,
/// qualified the same way.
const RESOURCE_NOT_FOUND: &str =
    "ResourceNotFoundException:http://iot.amazonaws.com/doc/2015-10-02/";
/// An IoT policy document the one policy this suite attaches is created with: the document
/// is not what this suite is about, so one valid document serves it.
const POLICY_DOCUMENT: &str =
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"iot:*","Resource":"*"}]}"#;

/// The message a call that resolves no certificate under the id it carried is refused
/// with: AWS IoT words it after the MEMBER the request carried, and the id is its only
/// variable part.
fn missing_certificate_message(certificate_id: &str) -> String {
    format!("CertificateId {certificate_id} does not exist")
}

/// A SigV4 `Authorization` header whose credential scope names the `iot` signing name and
/// `region`: the scope is how the router picks the claiming service, and how the service
/// picks the region its ARNs are scoped to. The signature itself is never checked here —
/// the harness turns request authentication off, exactly as an unauthenticated emulator
/// runs.
fn signed_for_iot(region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTIOT/20260101/{region}/iot/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=0000"
    )
}

/// One response, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_code: Option<String>,
    body: Value,
}

impl Reply {
    /// A string member of the body, or `None` when it is absent or not a string.
    fn text(&self, name: &str) -> Option<String> {
        self.body
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// The `message` of an error body.
    fn message(&self) -> String {
        self.text("message").unwrap_or_default()
    }

    /// A member of the reported `certificateDescription`.
    fn member(&self, name: &str) -> Option<&Value> {
        self.body
            .get("certificateDescription")
            .and_then(|description| description.get(name))
    }

    /// The described certificate's status.
    fn status_member(&self) -> Option<&str> {
        self.member("status").and_then(Value::as_str)
    }

    /// The `outgoingCertificates` row a `ListOutgoingCertificates` answer reports for
    /// `certificate_id`, and `None` when the listing holds none.
    fn outgoing_row(&self, certificate_id: &str) -> Option<&Value> {
        self.body
            .get("outgoingCertificates")
            .and_then(Value::as_array)
            .and_then(|rows| {
                rows.iter().find(|row| {
                    row.get("certificateId").and_then(Value::as_str) == Some(certificate_id)
                })
            })
    }
}

/// The emulator under test: ONE shared engine with the IoT service mounted on it, reached
/// the way the production router reaches it.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    async fn call(&self, method: &str, path: &str, region: &str, body: Option<&Value>) -> Reply {
        let payload = body.map_or_else(Vec::new, |value| {
            serde_json::to_vec(value).expect("a request body serializes")
        });
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://iot.{region}.amazonaws.com{path}"))
            .header("authorization", signed_for_iot(region))
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_code = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply {
            status,
            error_code,
            body,
        }
    }

    /// `CreateKeysAndCertificate`: `POST /keys-and-certificate`, with `setAsActive` bound
    /// as an `@httpQuery` parameter.
    async fn create(&self, set_as_active: bool, region: &str) -> Reply {
        self.call(
            "POST",
            &format!("/keys-and-certificate?setAsActive={set_as_active}"),
            region,
            None,
        )
        .await
    }

    /// `DescribeCertificate`: `GET /certificates/{certificateId}`.
    async fn describe(&self, certificate_id: &str, region: &str) -> Reply {
        self.call(
            "GET",
            &format!("/certificates/{certificate_id}"),
            region,
            None,
        )
        .await
    }

    /// `UpdateCertificate`: `PUT /certificates/{certificateId}` with the required
    /// `newStatus` bound to the query string.
    async fn update(&self, certificate_id: &str, new_status: &str, region: &str) -> Reply {
        self.call(
            "PUT",
            &format!("/certificates/{certificate_id}?newStatus={new_status}"),
            region,
            None,
        )
        .await
    }

    /// `TransferCertificate`: `PATCH /transfer-certificate/{certificateId}` with
    /// `targetAwsAccount` bound to the query string and `transferMessage` — when the case
    /// carries one — in the body.
    async fn transfer(
        &self,
        certificate_id: &str,
        target_aws_account: &str,
        transfer_message: Option<&str>,
        region: &str,
    ) -> Reply {
        let body = transfer_message.map(|message| json!({ "transferMessage": message }));
        self.call(
            "PATCH",
            &format!("/transfer-certificate/{certificate_id}?targetAwsAccount={target_aws_account}"),
            region,
            body.as_ref(),
        )
        .await
    }

    /// `CancelCertificateTransfer`: `PATCH /cancel-certificate-transfer/{certificateId}`.
    async fn cancel_transfer(&self, certificate_id: &str, region: &str) -> Reply {
        self.call(
            "PATCH",
            &format!("/cancel-certificate-transfer/{certificate_id}"),
            region,
            None,
        )
        .await
    }

    /// `ListOutgoingCertificates`: `GET /certificates-out-going`, the listing that reports
    /// the account each pending transfer was made to.
    async fn list_outgoing(&self, region: &str) -> Reply {
        self.call("GET", "/certificates-out-going", region, None)
            .await
    }

    /// `CreatePolicy`: `POST /policies/{policyName}`.
    async fn create_policy(&self, policy_name: &str, region: &str) -> Reply {
        self.call(
            "POST",
            &format!("/policies/{policy_name}"),
            region,
            Some(&json!({ "policyDocument": POLICY_DOCUMENT })),
        )
        .await
    }

    /// `AttachPolicy`: `PUT /target-policies/{policyName}` carrying the target ARN.
    async fn attach_policy(&self, policy_name: &str, target: &str, region: &str) -> Reply {
        self.call(
            "PUT",
            &format!("/target-policies/{policy_name}"),
            region,
            Some(&json!({ "target": target })),
        )
        .await
    }

    /// The id of a certificate issued for a case, moved to `status` when that is not the
    /// status the create resolves to.
    async fn issue(&self, case: &str, status: &str, region: &str) -> String {
        let issued = self
            .create(status == CERTIFICATE_STATUS_ACTIVE, region)
            .await;
        assert_eq!(
            issued.status, 200,
            "case {case:?}: CreateKeysAndCertificate must succeed, got {issued:?}"
        );
        let certificate_id = issued.text("certificateId").unwrap_or_else(|| {
            panic!("case {case:?}: the issue must report a certificateId, got {issued:?}")
        });
        if status == CERTIFICATE_STATUS_REVOKED {
            let updated = self.update(&certificate_id, status, region).await;
            assert_eq!(
                updated.status, 200,
                "case {case:?}: UpdateCertificate to {status:?} must succeed, got {updated:?}"
            );
        }
        certificate_id
    }
}

/// The ARN a certificate of this account carries in `region`
/// (`arn:aws:iot:<region>:<account>:cert/<certificateId>`).
fn certificate_arn(region: &str, certificate_id: &str) -> String {
    format!("arn:aws:iot:{region}:{ACCOUNT_ID}:cert/{certificate_id}")
}

/// What the certificate a self-transfer names is, before the call: the state the refusal
/// has to leave untouched, and what the request would otherwise have been refused for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Subject {
    /// A certificate in this status, holding no policies and in no transfer.
    Certificate(&'static str),
    /// A certificate in this status with one policy attached to it — which a transfer is
    /// otherwise refused `TransferConflictException` (409) for.
    CertificateWithPolicy(&'static str),
    /// A certificate already on its way to another account — which a second transfer is
    /// otherwise refused `CertificateStateException` (406) for.
    CertificateInTransfer,
    /// A well-formed id the account holds no certificate under — which a transfer is
    /// otherwise refused `ResourceNotFoundException` (404) for.
    NoSuchCertificate,
}

/// One self-transfer a case attempts.
#[derive(Debug)]
struct SelfTransfer {
    case: &'static str,
    /// What the id the request carries names.
    subject: Subject,
    /// The `transferMessage` the request carries, and `None` for one that carries none.
    transfer_message: Option<String>,
    /// The region the call is signed for.
    region: &'static str,
}

/// The self-transfer table. Its rows differ along what the rule generalises over: the
/// status the certificate is in, whether the certificate would have held the transfer back
/// for one of the operation's other preconditions, whether the id resolves at all, the
/// form `transferMessage` takes on the wire, and the region the call is signed for.
fn self_transfers() -> Vec<SelfTransfer> {
    vec![
        SelfTransfer {
            case: "an inactive certificate, no transfer message",
            subject: Subject::Certificate(CERTIFICATE_STATUS_INACTIVE),
            transfer_message: None,
            region: REGION,
        },
        SelfTransfer {
            case: "an inactive certificate, empty transfer message",
            subject: Subject::Certificate(CERTIFICATE_STATUS_INACTIVE),
            transfer_message: Some(String::new()),
            region: REGION,
        },
        SelfTransfer {
            case: "an inactive certificate, transfer message at its 128-character maximum",
            subject: Subject::Certificate(CERTIFICATE_STATUS_INACTIVE),
            transfer_message: Some("m".repeat(MAX_TRANSFER_MESSAGE)),
            region: REGION,
        },
        SelfTransfer {
            case: "a revoked certificate",
            subject: Subject::Certificate(CERTIFICATE_STATUS_REVOKED),
            transfer_message: Some("back to the owner".to_string()),
            region: REGION,
        },
        SelfTransfer {
            case: "an active certificate, which a transfer is otherwise refused 406 for",
            subject: Subject::Certificate(CERTIFICATE_STATUS_ACTIVE),
            transfer_message: None,
            region: REGION,
        },
        SelfTransfer {
            case: "a certificate holding a policy, which a transfer is otherwise refused 409 for",
            subject: Subject::CertificateWithPolicy(CERTIFICATE_STATUS_INACTIVE),
            transfer_message: Some("still attached".to_string()),
            region: REGION,
        },
        SelfTransfer {
            case: "a certificate already on its way to another account",
            subject: Subject::CertificateInTransfer,
            transfer_message: None,
            region: REGION,
        },
        SelfTransfer {
            case: "an id the account holds no certificate under",
            subject: Subject::NoSuchCertificate,
            transfer_message: Some("nothing to transfer".to_string()),
            region: REGION,
        },
        SelfTransfer {
            case: "an inactive certificate, signed for another region",
            subject: Subject::Certificate(CERTIFICATE_STATUS_INACTIVE),
            transfer_message: Some("another region".to_string()),
            region: "eu-west-2",
        },
    ]
}

/// The account a destination OTHER than the owning one is named by, across the modelled
/// `length 12..12, pattern ^[0-9]+$` form — including two that differ from the owning
/// account in a single digit, which the rule must still serve.
const OTHER_ACCOUNTS: [&str; 5] = [
    "123456789012",
    "210987654321",
    "999999999999",
    "000000000001",
    "100000000000",
];

#[tokio::test]
async fn transferring_a_certificate_to_the_owning_account_is_refused_invalid_request() {
    let emulator = Emulator::new();

    for (index, row) in self_transfers().into_iter().enumerate() {
        let case = row.case;

        // What the request's id names, and the certificate state the refusal must leave
        // exactly as it stands.
        let certificate_id = match row.subject {
            Subject::NoSuchCertificate => format!("{:0>64}", format!("{index}")),
            Subject::Certificate(status) => emulator.issue(case, status, row.region).await,
            Subject::CertificateWithPolicy(status) => {
                let certificate_id = emulator.issue(case, status, row.region).await;
                let policy_name = format!("self-transfer-policy-{index}");
                let created = emulator.create_policy(&policy_name, row.region).await;
                assert_eq!(
                    created.status, 200,
                    "case {case:?}: CreatePolicy must succeed, got {created:?}"
                );
                let attached = emulator
                    .attach_policy(
                        &policy_name,
                        &certificate_arn(row.region, &certificate_id),
                        row.region,
                    )
                    .await;
                assert_eq!(
                    attached.status, 200,
                    "case {case:?}: AttachPolicy must succeed, got {attached:?}"
                );
                certificate_id
            }
            Subject::CertificateInTransfer => {
                let certificate_id = emulator
                    .issue(case, CERTIFICATE_STATUS_INACTIVE, row.region)
                    .await;
                let started = emulator
                    .transfer(&certificate_id, OTHER_ACCOUNTS[0], None, row.region)
                    .await;
                assert_eq!(
                    started.status, 200,
                    "case {case:?}: a transfer to another account must succeed, got {started:?}"
                );
                certificate_id
            }
        };

        let before = emulator.describe(&certificate_id, row.region).await;

        let refused = emulator
            .transfer(
                &certificate_id,
                ACCOUNT_ID,
                row.transfer_message.as_deref(),
                row.region,
            )
            .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: a transfer to the owning account must be refused 400, got {refused:?}"
        );
        assert_eq!(
            refused.error_code.as_deref(),
            Some(INVALID_REQUEST),
            "case {case:?}: expected the InvalidRequestException shape, got {:?}",
            refused.error_code
        );
        assert_eq!(
            refused.message(),
            SELF_TRANSFER_MESSAGE,
            "case {case:?}: expected {SELF_TRANSFER_MESSAGE:?}, got {:?}",
            refused.message()
        );
        assert!(
            refused.text("transferredCertificateArn").is_none(),
            "case {case:?}: a refusal reports no transferred ARN, got {refused:?}"
        );

        // Nothing was written: the certificate reads back exactly as it did before the
        // refused call, transfer state included.
        let after = emulator.describe(&certificate_id, row.region).await;
        assert_eq!(
            after.status, before.status,
            "case {case:?}: the refusal must not change what DescribeCertificate answers, \
             got {after:?}"
        );
        assert_eq!(
            after.body, before.body,
            "case {case:?}: the refusal must leave the certificate untouched, was {before:?}, \
             now {after:?}"
        );
        if row.subject == Subject::CertificateInTransfer {
            let listed = emulator.list_outgoing(row.region).await;
            assert_eq!(
                listed
                    .outgoing_row(&certificate_id)
                    .and_then(|found| found.get("transferredTo"))
                    .and_then(Value::as_str),
                Some(OTHER_ACCOUNTS[0]),
                "case {case:?}: the pending transfer to another account must survive, got \
                 {listed:?}"
            );
        }
    }
}

#[tokio::test]
async fn transferring_a_certificate_to_another_account_still_succeeds() {
    let emulator = Emulator::new();

    // Only the owning account is refused: every other 12-digit destination is served,
    // including the two that differ from it in a single digit.
    for target in OTHER_ACCOUNTS {
        let case = format!("a transfer to {target}");
        let certificate_id = emulator
            .issue(&case, CERTIFICATE_STATUS_INACTIVE, REGION)
            .await;
        let started = emulator
            .transfer(&certificate_id, target, Some("handing it over"), REGION)
            .await;
        assert_eq!(
            started.status, 200,
            "case {case:?}: TransferCertificate must succeed, got {started:?}"
        );
        assert_eq!(
            started.text("transferredCertificateArn").as_deref(),
            Some(certificate_arn(REGION, &certificate_id).as_str()),
            "case {case:?}: the transfer must report the certificate's ARN, got {started:?}"
        );

        let read = emulator.describe(&certificate_id, REGION).await;
        assert_eq!(
            read.status_member(),
            Some(CERTIFICATE_STATUS_PENDING_TRANSFER),
            "case {case:?}: expected the certificate to be PENDING_TRANSFER, got {read:?}"
        );
        let listed = emulator.list_outgoing(REGION).await;
        assert_eq!(
            listed
                .outgoing_row(&certificate_id)
                .and_then(|row| row.get("transferredTo"))
                .and_then(Value::as_str),
            Some(target),
            "case {case:?}: expected the transfer to be recorded to {target}, got {listed:?}"
        );
    }
}

/// What the id a cancellation carries names, for a call that must be refused.
#[derive(Clone, Copy, Debug)]
enum CancelSubject {
    /// A well-formed id the account holds no certificate under.
    NoSuchCertificate(&'static str),
    /// A certificate in this status that is in no pending transfer.
    NotInTransfer(&'static str),
    /// A certificate whose pending transfer was already taken back by a cancellation.
    TransferAlreadyCancelled,
}

#[tokio::test]
async fn cancelling_a_transfer_no_id_resolves_is_refused_not_found() {
    let emulator = Emulator::new();

    // One certificate is in a pending transfer throughout, so each refusal below is about
    // the id the request carried and not about an empty store.
    let untouched = emulator
        .issue("a pending transfer", CERTIFICATE_STATUS_INACTIVE, REGION)
        .await;
    let started = emulator
        .transfer(&untouched, OTHER_ACCOUNTS[0], None, REGION)
        .await;
    assert_eq!(
        started.status, 200,
        "the transfer that stays pending must succeed, got {started:?}"
    );

    // `CertificateId` is modelled `length 64..64, pattern ^(0x)?[a-fA-F0-9]+$`
    // (`smithy_query(query="operation",operation="CancelCertificateTransfer")`), so each
    // id below is a legal one: a 64-character hex string in either case, and the `0x`
    // prefix the expression allows.
    for subject in [
        CancelSubject::NoSuchCertificate("0"),
        CancelSubject::NoSuchCertificate("f"),
        CancelSubject::NoSuchCertificate("A"),
        CancelSubject::NoSuchCertificate("0x"),
        CancelSubject::NotInTransfer(CERTIFICATE_STATUS_INACTIVE),
        CancelSubject::NotInTransfer(CERTIFICATE_STATUS_ACTIVE),
        CancelSubject::NotInTransfer(CERTIFICATE_STATUS_REVOKED),
        CancelSubject::TransferAlreadyCancelled,
    ] {
        let case = format!("{subject:?}");
        let certificate_id = match subject {
            CancelSubject::NoSuchCertificate("0x") => format!("0x{}", "b".repeat(62)),
            CancelSubject::NoSuchCertificate(character) => character.repeat(64),
            CancelSubject::NotInTransfer(status) => emulator.issue(&case, status, REGION).await,
            CancelSubject::TransferAlreadyCancelled => {
                let certificate_id = emulator
                    .issue(&case, CERTIFICATE_STATUS_INACTIVE, REGION)
                    .await;
                let started = emulator
                    .transfer(&certificate_id, OTHER_ACCOUNTS[1], None, REGION)
                    .await;
                assert_eq!(
                    started.status, 200,
                    "case {case:?}: TransferCertificate must succeed, got {started:?}"
                );
                let cancelled = emulator.cancel_transfer(&certificate_id, REGION).await;
                assert_eq!(
                    cancelled.status, 200,
                    "case {case:?}: the first cancellation must succeed, got {cancelled:?}"
                );
                certificate_id
            }
        };

        let before = emulator.describe(&certificate_id, REGION).await;

        let refused = emulator.cancel_transfer(&certificate_id, REGION).await;
        assert_eq!(
            refused.status, 404,
            "case {case:?}: a cancellation that resolves no pending transfer must be refused \
             404, got {refused:?}"
        );
        assert_eq!(
            refused.error_code.as_deref(),
            Some(RESOURCE_NOT_FOUND),
            "case {case:?}: expected the ResourceNotFoundException shape, got {:?}",
            refused.error_code
        );
        assert_eq!(
            refused.message(),
            missing_certificate_message(&certificate_id),
            "case {case:?}: expected {:?}, got {:?}",
            missing_certificate_message(&certificate_id),
            refused.message()
        );

        // The refusal is not a cancellation: whatever the id named reads back unchanged.
        let after = emulator.describe(&certificate_id, REGION).await;
        assert_eq!(
            after.status, before.status,
            "case {case:?}: the refusal must not change what DescribeCertificate answers, \
             got {after:?}"
        );
        assert_eq!(
            after.body, before.body,
            "case {case:?}: the refusal must leave the certificate untouched, was {before:?}, \
             now {after:?}"
        );
    }

    // The pending transfer nothing above named is still pending, and still cancellable:
    // the refusals touched no other certificate's transfer.
    let read = emulator.describe(&untouched, REGION).await;
    assert_eq!(
        read.status_member(),
        Some(CERTIFICATE_STATUS_PENDING_TRANSFER),
        "the untouched certificate must still be PENDING_TRANSFER, got {read:?}"
    );
    let cancelled = emulator.cancel_transfer(&untouched, REGION).await;
    assert_eq!(
        cancelled.status, 200,
        "cancelling the pending transfer must succeed, got {cancelled:?}"
    );
    // The modelled output is `Unit`, so a real cancellation carries no member at all —
    // which is exactly why an id that resolves to nothing cannot be answered this way.
    assert!(
        cancelled.body.is_null()
            || cancelled
                .body
                .as_object()
                .is_some_and(serde_json::Map::is_empty),
        "a cancellation's body carries no members, got {cancelled:?}"
    );
    let read = emulator.describe(&untouched, REGION).await;
    assert_eq!(
        read.status_member(),
        Some(CERTIFICATE_STATUS_INACTIVE),
        "a cancelled transfer leaves the certificate INACTIVE, got {read:?}"
    );
}
