// SPDX-License-Identifier: CC0-1.0

//! An HTTP api route whose integration is the first-class Amazon SQS SEND, addressing a queue
//! ENCRYPTED WITH A CUSTOMER MANAGED KEY — the one refusal of such a send that is not the
//! queue api's own decision at all, but the one it RELAYS from the owner of the key.
//!
//! The RULE the table below is one slice of: **a refusal the service serving a first-class
//! action stated reaches the caller in the form the interface the action was performed over
//! states a FAULT in — for the queue api's query interface the `ErrorResponse` document
//! declared in that interface's namespace, carrying the `Error/Type` naming the side the fault
//! is on, the `Error/Code` naming the class under the code a client of that interface knows it
//! by and the `Error/Message` stating it, beside the `RequestId` of the call — at that
//! service's own status and under that interface's own media type, whatever the refusal is
//! about.** A client fronting a queue with an HTTP api therefore parses ONE wire whether its
//! call was served or refused, and branches on the class it reads out of that document.
//!
//! A queue on a customer managed key is server-side encrypted with envelope encryption: the
//! queue api asks the owner of keys for a data key before it can seal a message ("you must
//! have the `kms:GenerateDataKey` permission"), so a send to such a queue is refused whenever
//! the key cannot produce one — and the queue api answers that refusal under a class of its
//! own, each the `awsQueryError` code the Amazon SQS model binds to its `Kms*` shape
//! (`smithy_query(query="operation", operation="SendMessage",
//! model_path="services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json")`),
//! carrying the sentence the owner of the key stated followed by the metadata block an AWS
//! error carries. None of that is a class the gateway could word for itself, which is exactly
//! why it has to travel in the serving interface's own document rather than in a second wire:
//! an error-handling branch on the key's refusal cannot fire off a body its client's XML reader
//! will not parse.
//!
//! What the sibling suite [`crate::http_api_sqs_subtype_refusal_wire_form`] reads the same rule
//! over are the refusals the QUEUE api itself decides — a permission the integration's role
//! does not hold, a parameter value it will not take, a queue that does not exist. This one
//! reads it over the refusals it RELAYS, which is where a second wire would otherwise appear:
//! the rows span the class of key refusal (the data key withheld from the role, a key no
//! cryptographic operation can use, a key that cannot encrypt at all, a key identifier nothing
//! holds) and close with the send the same route serves once the role may generate the data key
//! — the control that shows the relay is the key's answer and not a blanket refusal of every
//! encrypted send.
//!
//! Nothing asserted here is a value this gateway fills in: the status, the class and the
//! sentence are the queue api's own, the sentence's own values come from the key the owner of
//! keys holds and the session the gateway opened, and the message of the served row is read back
//! off the queue THAT service holds.

use serde_json::{json, Value};

use crate::http_api_service_action_integration::{
    at_path, names_a_session_of, resolved_elements, subtype_integration, Emulator,
    QUEUE_QUERY_NAMESPACE, ROLE_NAME, SHAPE_MEMBER,
};

/// The media type a query interface states every document it answers under — the fault as much
/// as the answer.
const XML_MEDIA_TYPE: &str = "text/xml";

/// The document element of that interface's fault, and the paths a client reads the refusal at.
const FAULT_ROOT: &str = "ErrorResponse";
const FAULT_TYPE: &str = "ErrorResponse/Error/Type";
const FAULT_CODE: &str = "ErrorResponse/Error/Code";
const FAULT_MESSAGE: &str = "ErrorResponse/Error/Message";
const FAULT_REQUEST_ID: &str = "ErrorResponse/RequestId";

/// The side a query interface's `Type` puts the fault on for a refusal the CALLER caused, which
/// is every client error below.
const SENDER_FAULT: &str = "Sender";

/// The paths a client of the SERVED row reads the send's own answer at.
const SENT_MESSAGE_ID: &str = "SendMessageResponse/SendMessageResult/MessageId";
const SENT_REQUEST_ID: &str = "SendMessageResponse/ResponseMetadata/RequestId";

/// The subtype every row's integration names, and the IAM actions the rows grant and withhold:
/// the queue action the send performs, and the key action sealing one message needs ("you must
/// have the `kms:GenerateDataKey` permission").
const SEND_MESSAGE_SUBTYPE: &str = "SQS-SendMessage";
const SEND_MESSAGE_ACTION: &str = "sqs:SendMessage";
const GENERATE_DATA_KEY_ACTION: &str = "kms:GenerateDataKey";

/// The status the queue api answers every one of these relayed key refusals at: each `Kms*`
/// shape of its model carries `httpError` 400 for the four classes below.
const KEY_REFUSAL_STATUS: u16 = 400;

/// The classes the queue api relays a key refusal under — the `awsQueryError` codes its model
/// binds to `KmsAccessDenied`, `KmsDisabled`, `KmsInvalidKeyUsage` and `KmsNotFound`, which is
/// what a client of its query interface branches on rather than the shape its JSON wire names.
const KEY_ACCESS_DENIED_CODE: &str = "KMS.AccessDeniedException";
const KEY_DISABLED_CODE: &str = "KMS.DisabledException";
const KEY_INVALID_USAGE_CODE: &str = "KMS.InvalidKeyUsageException";
const KEY_NOT_FOUND_CODE: &str = "KMS.NotFoundException";

/// The service name, and the error codes, of the OWNER of the key, as the metadata block of the
/// relayed sentence names them: the block names the shape KMS returned, where the envelope's own
/// `Code` names the shape the queue api relays it as.
const KEY_SERVICE_NAME: &str = "AWSKMS";
const KEY_ACCESS_DENIED_SHAPE: &str = "AccessDeniedException";
const KEY_DISABLED_SHAPE: &str = "DisabledException";
const KEY_INVALID_USAGE_SHAPE: &str = "InvalidKeyUsageException";
const KEY_NOT_FOUND_SHAPE: &str = "NotFoundException";

/// What opens the metadata block an AWS error carries, and what closes it.
const BLOCK_HEAD: &str = " (Service: ";
const BLOCK_TAIL: &str = "; Proxy: null)";

/// The key usage a key that SIGNS carries, and a key spec of that kind — the pair that makes a
/// key no data key can be generated under ("for encrypting, decrypting, re-encrypting, and
/// generating data keys, the KeyUsage must be ENCRYPT_DECRYPT"). Both are values of the owner's
/// own enumerations (`smithy_query(query="shape", shape="KeyUsageType,KeySpec")` on the KMS
/// model).
const SIGNING_KEY_USAGE: &str = "SIGN_VERIFY";
const SIGNING_KEY_SPEC: &str = "RSA_2048";

/// A key identifier in the 8-4-4-4-12 form KMS issues key ids in, which this account holds no
/// key under: what a queue left pointing at a key nobody holds carries.
const NO_SUCH_KEY_ID: &str = "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f";

/// The one route every row carries, the path its client posts to, and the request it sends.
const ROUTE_KEY: &str = "POST /act";
const ROUTE_PATH: &str = "/act";
const REQUEST_BODY: &str = r#"{"msg":"a sealed marker"}"#;

/// The attributes every queue below is created with: the key its messages are sealed under, and
/// a visibility window of zero ("VisibilityTimeout — the visibility timeout for the queue, in
/// seconds", `CreateQueue$Attributes`, whose documented floor it is) so what a row reads about
/// the backlog is about the send under test.
fn encrypted_with(key: &str) -> Value {
    json!({ "KmsMasterKeyId": key, "VisibilityTimeout": "0" })
}

/// A statement granting every action of `actions` on every resource, which is what the
/// integration's role needs to perform the action the subtype names and to have the data key
/// sealing the message generated.
fn grants(actions: &[&str]) -> Value {
    json!([{ "Effect": "Allow", "Action": actions, "Resource": "*" }])
}

/// A customer managed key created with `request`, through the owner of keys' own `CreateKey`, so
/// the key a queue is put on is the record that service holds — and the policy in force on it is
/// the one `CreateKey` writes, which delegates the use of the key to the account's own
/// identity-based policies. Answers its ARN.
async fn given_key(emulator: &Emulator, case: &str, request: Value) -> String {
    let created = emulator.kms(case, "CreateKey", &request).await;
    created["KeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a KeyMetadata.Arn in {created}"))
        .to_string()
}

/// Which key the queue a row's route addresses is encrypted with.
#[derive(Debug, Clone, Copy)]
enum Key {
    /// An enabled symmetric encryption key, the kind a data key is generated under.
    Usable,
    /// The same key, disabled — no cryptographic operation can use it.
    Disabled,
    /// A key that signs, which no data key can be generated under.
    Signing,
    /// A key identifier this account holds no key under.
    Absent,
}

/// The refusal the queue api states for a row, as a client of its query interface reads it.
struct Refusal {
    /// The class that interface names it under, and the status it answers it at.
    code: &'static str,
    status: u16,
    /// The error shape the OWNER of the key named, which its metadata block carries.
    shape: &'static str,
    /// The whole sentence that service stated, where AWS fixes its wording — as a function of
    /// the principal the call was made as and the key it was refused on, the only values in it
    /// that are not fixed text. `None` where only the values the sentence names are held to.
    sentence: Option<fn(&str, &str) -> String>,
    /// Whether the sentence must name a session of the integration's role.
    names_the_principal: bool,
}

/// How AWS words the refusal of a principal whose identity-based policies do not allow the
/// action a key's own policy delegated to them: who was refused, which action, on which key, and
/// that no identity-based policy allows it.
///
/// Written out here ON PURPOSE rather than imported from any implementation: a test that formats
/// the sentence with the code under test asserts only that the code agrees with itself. The two
/// values it takes are the ones AWS fills in — the session the call was made as and the key it
/// was refused on — and every other character of it is fixed text.
fn no_identity_policy_sentence(principal: &str, key: &str) -> String {
    format!(
        "User: {principal} is not authorized to perform: {GENERATE_DATA_KEY_ACTION} on \
         resource: {key} because no identity-based policy allows the \
         {GENERATE_DATA_KEY_ACTION} action"
    )
}

/// The principal the sentence names, read out of its `User: … is not authorized` opening — the
/// session the gateway opened for the integration's role, whose NAME is minted per call, so the
/// value is read off the answer and its form is what the row holds it to.
fn principal_named_by(case: &str, message: &str) -> String {
    message
        .strip_prefix("User: ")
        .and_then(|rest| rest.split_once(" is not authorized"))
        .map(|(principal, _rest)| principal.to_string())
        .unwrap_or_else(|| panic!("case {case:?}: expected a refused principal in {message:?}"))
}

/// RULE: a refusal the queue api RELAYS from the owner of the key an encrypted queue's messages
/// are sealed under reaches the caller as that interface's own fault document — the namespaced
/// `ErrorResponse` carrying the fault side, the class under the code a client branches on and
/// the sentence that service stated — at that service's own status and under that interface's
/// media type, with the queue left exactly as it was; and the same route serves the send once
/// the role may have the data key generated.
#[tokio::test]
async fn a_relayed_key_refusal_reaches_the_caller_as_the_serving_interfaces_own_fault() {
    /// One case: the key the queue is on, what the integration's role may do, and the refusal
    /// the queue api then states — `None` for the row the send is served for.
    struct Row {
        case: &'static str,
        key: Key,
        granted: &'static [&'static str],
        refusal: Option<Refusal>,
    }
    // Rows differ along the CLASS of key refusal the queue api relays, and so along the code,
    // the error shape its metadata block names and what its sentence states: the data key
    // withheld from the integration's role, a key no cryptographic operation can use, a key no
    // data key can be generated under, a key identifier nothing holds — and the send the same
    // route serves once the role holds the key permission too.
    let rows: &[Row] = &[
        Row {
            case: "a send whose role may send but holds no data-key permission on the queue's key",
            key: Key::Usable,
            granted: &[SEND_MESSAGE_ACTION],
            refusal: Some(Refusal {
                code: KEY_ACCESS_DENIED_CODE,
                status: KEY_REFUSAL_STATUS,
                shape: KEY_ACCESS_DENIED_SHAPE,
                sentence: Some(no_identity_policy_sentence),
                names_the_principal: true,
            }),
        },
        Row {
            case: "a send to a queue whose key is disabled",
            key: Key::Disabled,
            granted: &[SEND_MESSAGE_ACTION, GENERATE_DATA_KEY_ACTION],
            refusal: Some(Refusal {
                code: KEY_DISABLED_CODE,
                status: KEY_REFUSAL_STATUS,
                shape: KEY_DISABLED_SHAPE,
                sentence: None,
                names_the_principal: false,
            }),
        },
        Row {
            case: "a send to a queue whose key cannot encrypt at all",
            key: Key::Signing,
            granted: &[SEND_MESSAGE_ACTION, GENERATE_DATA_KEY_ACTION],
            refusal: Some(Refusal {
                code: KEY_INVALID_USAGE_CODE,
                status: KEY_REFUSAL_STATUS,
                shape: KEY_INVALID_USAGE_SHAPE,
                sentence: None,
                names_the_principal: false,
            }),
        },
        Row {
            case: "a send to a queue naming a key this account holds none under",
            key: Key::Absent,
            granted: &[SEND_MESSAGE_ACTION, GENERATE_DATA_KEY_ACTION],
            refusal: Some(Refusal {
                code: KEY_NOT_FOUND_CODE,
                status: KEY_REFUSAL_STATUS,
                shape: KEY_NOT_FOUND_SHAPE,
                sentence: None,
                names_the_principal: false,
            }),
        },
        Row {
            case: "a send whose role may both send and have the data key generated",
            key: Key::Usable,
            granted: &[SEND_MESSAGE_ACTION, GENERATE_DATA_KEY_ACTION],
            refusal: None,
        },
    ];
    for row in rows {
        let case = row.case;
        let emulator = Emulator::new();
        let role = emulator.role(case, Some(grants(row.granted))).await;
        // The key the queue is encrypted with, as the owner of keys holds it.
        let key = match row.key {
            Key::Usable => given_key(&emulator, case, json!({})).await,
            Key::Disabled => {
                let key = given_key(&emulator, case, json!({})).await;
                emulator
                    .kms(case, "DisableKey", &json!({ "KeyId": key }))
                    .await;
                key
            }
            Key::Signing => {
                given_key(
                    &emulator,
                    case,
                    json!({ "KeyUsage": SIGNING_KEY_USAGE, "KeySpec": SIGNING_KEY_SPEC }),
                )
                .await
            }
            Key::Absent => NO_SUCH_KEY_ID.to_string(),
        };
        let url = emulator
            .queue_with(case, "sealed", encrypted_with(&key))
            .await;
        let endpoint = emulator
            .api(
                case,
                subtype_integration(
                    SEND_MESSAGE_SUBTYPE,
                    Some(&role),
                    json!({ "QueueUrl": url, "MessageBody": "$request.body.msg" }),
                ),
                ROUTE_KEY,
            )
            .await
            .1;
        let (status, media_type, answered) = emulator
            .answered(&endpoint, ROUTE_PATH, &[], REQUEST_BODY)
            .await;

        // Whatever the answer is about, it is stated in the serving interface's own wire: its
        // media type, and a document a namespace-aware XML reader parses — which is how a client
        // of a query api reads one, and what a body it cannot parse at all denies it.
        assert_eq!(
            media_type, XML_MEDIA_TYPE,
            "case {case:?}: expected {XML_MEDIA_TYPE:?}, got {media_type:?} for {answered}"
        );
        let elements = resolved_elements(case, &answered);
        for (path, namespace, _text) in &elements {
            assert_eq!(
                namespace, QUEUE_QUERY_NAMESPACE,
                "case {case:?}: expected {path:?} to resolve into the interface's namespace, \
                 got {namespace:?} in {answered}"
            );
        }

        let Some(refusal) = &row.refusal else {
            // The control row: the same route, the same key, and a role that may have the data
            // key generated — served, and the message the send enqueued is on the queue under
            // the id the answer named.
            assert_eq!(
                status, 200,
                "case {case:?}: expected the action's own answer, got {status} {answered}"
            );
            let named = at_path(&elements, SENT_MESSAGE_ID);
            assert!(
                named.len() == 1 && !named[0].is_empty(),
                "case {case:?}: expected one value at {SENT_MESSAGE_ID:?}, got {named:?} in \
                 {answered}"
            );
            assert_eq!(
                at_path(&elements, SENT_REQUEST_ID).len(),
                1,
                "case {case:?}: expected the answer to name its request, got {answered}"
            );
            let received = emulator.received(case, &url).await;
            assert_eq!(
                received.len(),
                1,
                "case {case:?}: expected the sealed message on the queue, got {received:?}"
            );
            assert_eq!(
                (
                    received[0]["MessageId"].as_str().unwrap_or_default(),
                    received[0]["Body"].as_str().unwrap_or_default()
                ),
                (named[0], "a sealed marker"),
                "case {case:?}: expected the id and body the answer named on the queue, got \
                 {received:?}"
            );
            continue;
        };

        assert_eq!(
            status, refusal.status,
            "case {case:?}: expected the status that service answered, got {status} {answered}"
        );
        // The document is that interface's fault envelope, rooted in its own namespace.
        let (root, namespace, _text) = elements.first().cloned().unwrap_or_default();
        assert_eq!(
            (root.as_str(), namespace.as_str()),
            (FAULT_ROOT, QUEUE_QUERY_NAMESPACE),
            "case {case:?}: expected the interface's own fault element in its namespace, got \
             {answered}"
        );
        assert_eq!(
            at_path(&elements, FAULT_TYPE),
            vec![SENDER_FAULT],
            "case {case:?}: expected the fault side that service put it on, got {answered}"
        );
        assert_eq!(
            at_path(&elements, FAULT_CODE),
            vec![refusal.code],
            "case {case:?}: expected the class that service named, got {answered}"
        );
        let stated = at_path(&elements, FAULT_MESSAGE);
        let message = stated.first().copied().unwrap_or_default().to_string();
        assert!(
            stated.len() == 1 && !message.is_empty(),
            "case {case:?}: expected the one sentence that service stated, got {stated:?} in \
             {answered}"
        );

        // The envelope names the request the fault answers, the way that interface's successful
        // documents name one.
        let envelope_request = at_path(&elements, FAULT_REQUEST_ID);
        assert!(
            envelope_request.len() == 1
                && ::service_common::query_error_envelope::is_request_id(envelope_request[0]),
            "case {case:?}: expected the fault to name its request, got {envelope_request:?} in \
             {answered}"
        );

        // The sentence is the owner of the key's own, followed by the metadata block an AWS
        // error carries: that service's name, the status and the error SHAPE it named, and the
        // id of the request it refused.
        let (sentence, block) = message.split_once(BLOCK_HEAD).unwrap_or_else(|| {
            panic!("case {case:?}: expected a relayed metadata block in {message:?}")
        });
        let head = format!(
            "{KEY_SERVICE_NAME}; Status Code: {}; Error Code: {}; Request ID: ",
            refusal.status, refusal.shape
        );
        let named = block
            .strip_prefix(&head)
            .and_then(|rest| rest.strip_suffix(BLOCK_TAIL));
        assert!(
            named.is_some_and(::service_common::query_error_envelope::is_request_id),
            "case {case:?}: expected the block to name {:?} and the request it refused, got \
             {block:?}",
            refusal.shape
        );
        // Whichever key the queue was on, the sentence names it: the resource a client has to
        // repair is the one the refusal names.
        assert!(
            sentence.contains(&key),
            "case {case:?}: expected the sentence to name {key:?}, got {sentence:?}"
        );
        if let Some(expected) = refusal.sentence {
            // The whole wording, with only the session the gateway opened and the key read off
            // the answer: the principal is minted per call, so its FORM is what it is held to.
            let principal = principal_named_by(case, sentence);
            assert!(
                names_a_session_of(&principal, ROLE_NAME),
                "case {case:?}: expected a session of {ROLE_NAME:?}, got {principal:?}"
            );
            assert_eq!(
                sentence,
                expected(&principal, &key),
                "case {case:?}: expected the sentence that service states for the class, got \
                 {sentence:?}"
            );
        } else if refusal.names_the_principal {
            assert!(
                names_a_session_of(sentence, ROLE_NAME),
                "case {case:?}: expected the sentence to name a session of {ROLE_NAME:?}, got \
                 {sentence:?}"
            );
        }

        // Nothing of the JSON form the in-process call is itself answered in reaches the caller:
        // that wire names the error SHAPE, which this one has nowhere for.
        let body = answered.as_str().unwrap_or_default();
        assert!(
            !body.contains(SHAPE_MEMBER),
            "case {case:?}: expected no JSON error document, got {body:?}"
        );
        // And a send nothing sealed enqueued nothing.
        assert_eq!(
            emulator.waiting(case, &url).await,
            0,
            "case {case:?}: expected the queue to hold no message"
        );
    }
}
