// SPDX-License-Identifier: CC0-1.0

//! One 404 builder, one word: every `ResourceNotFoundException` this service answers opens its
//! sentence with the word it carries as `ResourceType`.
//!
//! The rule: such a refusal is ABOUT one word — what the call could not resolve, from the
//! CALLER's standpoint — and that word is both the subject of the `Message` and the value of
//! `ResourceType`, so a client that parses the sentence and one that branches on the field are
//! told the same thing. Which word it is follows from the standpoint alone:
//!
//! * a call ADDRESSED AT one of this service's resources — a read, which names its subject in
//!   its own path or query — is about the resource KIND it was asked about, whose vocabulary is
//!   that member's own doc ("can be either `Connector` or `Challenge`", smithy_query: doc shape
//!   ResourceNotFoundException member ResourceType);
//! * a CREATE that cannot resolve a reference one of its OTHER members carried is about THAT
//!   member (smithy_query: operations CreateConnector, CreateChallenge), the resource the call
//!   is about being the one it would have created — so the caller is told which parameter of
//!   its own request named nothing.
//!
//! Either way the word comes from a vocabulary of this service's own, never from the request's
//! bytes. The rows below span both standpoints: the two creates that resolve a reference, and
//! the reads of both resource kinds, differing along the operation, the resource kind, the HTTP
//! binding the ARN arrives in (request body, path label, query string), the Region and the
//! resource ids.

use std::sync::Arc;

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{self, label, Answer};
use service_com_amazonaws_pcaconnectorscep_pcaconnectorscep as scep;

/// A Region that is NOT the emulator default, so nothing here passes by a hardcoded one.
const REGION: &str = "eu-central-1";

/// A second Region, so no row's expectation can be met by echoing one Region's values.
const OTHER_REGION: &str = "ap-southeast-2";

/// The canonical emulator account id every ARN of this service carries.
const ACCOUNT: &str = "000000000000";

/// The resource KINDS a call addressed AT a resource is about, spelled from that member's own
/// documentation (smithy_query: doc shape ResourceNotFoundException member ResourceType — "The
/// resource type, which can be either `Connector` or `Challenge`") rather than read back out of
/// the service, so a change to either side is a failure rather than a tautology.
const KIND_CONNECTOR: &str = "Connector";
const KIND_CHALLENGE: &str = "Challenge";

/// The request MEMBERS that carry a reference a create resolves, as the model spells them
/// (smithy_query: operations CreateConnector, CreateChallenge).
const MEMBER_CERTIFICATE_AUTHORITY_ARN: &str = "CertificateAuthorityArn";
const MEMBER_CONNECTOR_ARN: &str = "ConnectorArn";

/// The member every operation addressed at a challenge carries its identifier in (smithy_query:
/// operations GetChallengeMetadata, GetChallengePassword).
const MEMBER_CHALLENGE_ARN: &str = "ChallengeArn";

/// Every word a 404 of this service can be about: the two resource kinds and the two reference
/// members. A refusal naming anything else is naming a word this service does not speak.
const VOCABULARY: &[&str] = &[
    KIND_CONNECTOR,
    KIND_CHALLENGE,
    MEMBER_CERTIFICATE_AUTHORITY_ARN,
    MEMBER_CONNECTOR_ARN,
];

/// The sentence the rule requires, spelled here independently of the service's own helper.
fn expected_message(word: &str, resource_id: &str) -> String {
    format!("{word} was not found: {resource_id}.")
}

/// A private-CA ARN of exactly the form `CertificateAuthorityArn`'s own pattern requires.
fn ca_arn(region: &str, id: &str) -> String {
    format!("arn:aws:acm-pca:{region}:{ACCOUNT}:certificate-authority/{id}")
}

/// A connector ARN of exactly the form `ConnectorArn`'s own pattern requires.
fn connector_arn(region: &str, id: &str) -> String {
    format!("arn:aws:pca-connector-scep:{region}:{ACCOUNT}:connector/{id}")
}

/// A challenge ARN: its connector's ARN plus the challenge segment `ChallengeArn`'s own pattern
/// requires.
fn challenge_arn(region: &str, connector_id: &str, challenge_id: &str) -> String {
    format!(
        "{}/challenge/{challenge_id}",
        connector_arn(region, connector_id)
    )
}

/// An emulator holding this service AND Amazon Web Services Private CA over one shared engine,
/// which is what the assembled emulator mounts: `CreateConnector` resolves the CA its
/// `CertificateAuthorityArn` references against that service's own read, so the create's
/// unresolvable-reference case needs that service answering.
fn emulator_with_private_ca() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signature verification is the emulator's own concern and is exercised elsewhere; these
    // cases are about this service's behaviour.
    router.set_request_authentication(false);
    router.register_service(scep::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_acmpca_acmprivateca::EmulatedService::new(Arc::clone(&engine)),
    );
    (router, engine)
}

/// Which standpoint a row calls from, and so which vocabulary the word it expects comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standpoint {
    /// The call names the missing resource as its own subject.
    AddressedAt,
    /// The call references the missing resource from one of its other members.
    References,
}

/// Which operation a row drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    /// The create whose `CertificateAuthorityArn` references a private CA.
    CreateConnector,
    /// The create whose `ConnectorArn` references the connector a password hangs off.
    CreateChallenge,
    GetConnector,
    ListChallengeMetadata,
    GetChallengeMetadata,
    GetChallengePassword,
}

impl Call {
    /// One call of this operation, naming `arn` as the ARN it cannot resolve. The ARN reaches
    /// the service the way the model binds it: in the request body, as a path label, or as a
    /// query-string value.
    async fn send(self, router: &MultiServiceRouter, region: &str, arn: &str) -> Answer {
        let encoded = label(arn);
        match self {
            Self::CreateConnector => {
                harness::call(
                    router,
                    region,
                    "POST",
                    "/connectors",
                    Some(json!({ MEMBER_CERTIFICATE_AUTHORITY_ARN: arn })),
                )
                .await
            }
            Self::CreateChallenge => {
                harness::call(
                    router,
                    region,
                    "POST",
                    "/challenges",
                    Some(json!({ MEMBER_CONNECTOR_ARN: arn })),
                )
                .await
            }
            Self::GetConnector => {
                harness::call(router, region, "GET", &format!("/connectors/{encoded}"), None).await
            }
            Self::ListChallengeMetadata => {
                harness::call(
                    router,
                    region,
                    "GET",
                    &format!("/challengeMetadata?ConnectorArn={encoded}"),
                    None,
                )
                .await
            }
            Self::GetChallengeMetadata => {
                harness::call(
                    router,
                    region,
                    "GET",
                    &format!("/challengeMetadata/{encoded}"),
                    None,
                )
                .await
            }
            Self::GetChallengePassword => {
                harness::call(
                    router,
                    region,
                    "GET",
                    &format!("/challengePasswords/{encoded}"),
                    None,
                )
                .await
            }
        }
    }
}

/// One row: a call, the ARN it cannot resolve, the standpoint it calls from and the one word the
/// refusal is therefore about.
#[derive(Debug)]
struct Row {
    case: &'static str,
    region: &'static str,
    call: Call,
    arn: String,
    standpoint: Standpoint,
    word: &'static str,
}

/// The table: both creates that resolve a reference, and a read of each resource kind over each
/// binding the ARN can arrive in. Every row names different ids, so no assertion can pass by
/// echoing one value.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a create whose private CA reference names no certificate authority",
            region: REGION,
            call: Call::CreateConnector,
            arn: ca_arn(REGION, "11111111-2222-3333-4444-555555555555"),
            standpoint: Standpoint::References,
            word: MEMBER_CERTIFICATE_AUTHORITY_ARN,
        },
        Row {
            case: "the same create in another Region, naming another CA id",
            region: OTHER_REGION,
            call: Call::CreateConnector,
            arn: ca_arn(OTHER_REGION, "0123456f-89ab-cdef-0123-456789abcdef"),
            standpoint: Standpoint::References,
            word: MEMBER_CERTIFICATE_AUTHORITY_ARN,
        },
        Row {
            case: "a create whose connector reference names no connector",
            region: REGION,
            call: Call::CreateChallenge,
            arn: connector_arn(REGION, "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"),
            standpoint: Standpoint::References,
            word: MEMBER_CONNECTOR_ARN,
        },
        Row {
            case: "the same create in another Region, naming another connector id",
            region: OTHER_REGION,
            call: Call::CreateChallenge,
            arn: connector_arn(OTHER_REGION, "deadbeef-0000-1111-2222-333344445555"),
            standpoint: Standpoint::References,
            word: MEMBER_CONNECTOR_ARN,
        },
        Row {
            case: "a read addressed at a connector that was never created",
            region: REGION,
            call: Call::GetConnector,
            arn: connector_arn(REGION, "99999999-8888-7777-6666-555544443333"),
            standpoint: Standpoint::AddressedAt,
            word: KIND_CONNECTOR,
        },
        Row {
            case: "a listing addressed at a connector, the ARN arriving in the query string",
            region: OTHER_REGION,
            call: Call::ListChallengeMetadata,
            arn: connector_arn(OTHER_REGION, "abcdef01-2345-6789-abcd-ef0123456789"),
            standpoint: Standpoint::AddressedAt,
            word: KIND_CONNECTOR,
        },
        Row {
            case: "a read addressed at a challenge under a connector that does not exist",
            region: REGION,
            call: Call::GetChallengeMetadata,
            arn: challenge_arn(
                REGION,
                "12345678-9abc-def0-1234-56789abcdef0",
                "87654321-cba9-0fed-4321-fedcba098765",
            ),
            standpoint: Standpoint::AddressedAt,
            word: KIND_CHALLENGE,
        },
        Row {
            case: "the password of another challenge, in another Region",
            region: OTHER_REGION,
            call: Call::GetChallengePassword,
            arn: challenge_arn(
                OTHER_REGION,
                "00000000-1111-2222-3333-444455556666",
                "66665555-4444-3333-2222-111100000000",
            ),
            standpoint: Standpoint::AddressedAt,
            word: KIND_CHALLENGE,
        },
    ]
}

/// Every operation that answers this error reports the SAME word in its sentence and in
/// `ResourceType`, and that word is the one its standpoint calls for.
#[tokio::test]
async fn a_not_found_names_one_word_in_its_sentence_and_in_its_resource_type() {
    for row in rows() {
        let Row {
            case,
            region,
            call,
            arn,
            standpoint,
            word,
        } = row;
        // A fresh emulator per row, so the ARN under test names nothing because nothing was
        // created rather than because a previous row tore something down.
        let (router, _engine) = emulator_with_private_ca();
        let answer = call.send(&router, region, &arn).await;

        assert_eq!(
            (answer.status, answer.error_type.as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected the modelled 404 from {call:?} for {arn:?}, got {} / {:?}",
            answer.status,
            answer.body
        );
        assert_eq!(
            answer.message(),
            expected_message(word, &arn),
            "case {case:?}: expected the not-found sentence naming {word:?}, got {:?}",
            answer.message()
        );
        assert_eq!(
            (
                answer.body["ResourceId"].as_str(),
                answer.body["ResourceType"].as_str()
            ),
            (Some(arn.as_str()), Some(word)),
            "case {case:?}: the refusal must carry the supplied ARN and the word {word:?} it is \
             about, got {:?}",
            answer.body
        );

        // The sentence and the field are one word, whichever standpoint the call was made
        // from — the property that makes the two readings of a 404 agree.
        let resource_type = answer.text("ResourceType");
        let sentence_word = answer
            .message()
            .split(' ')
            .next()
            .expect("a sentence has a first word")
            .to_string();
        assert_eq!(
            sentence_word, resource_type,
            "case {case:?} ({standpoint:?}): the sentence's word and ResourceType must be the \
             same word, got {sentence_word:?} and {resource_type:?}"
        );
        assert!(
            VOCABULARY.contains(&resource_type.as_str()),
            "case {case:?}: ResourceType must be a word this service speaks ({VOCABULARY:?}), \
             got {resource_type:?}"
        );
        // A word of the vocabulary, not a copy of the request's own bytes.
        assert!(
            !resource_type.contains("arn:"),
            "case {case:?}: ResourceType must not be built from the ARN, got {resource_type:?}"
        );

        // Which of the two vocabularies the word comes from is what the standpoint decides.
        let is_kind = resource_type == KIND_CONNECTOR || resource_type == KIND_CHALLENGE;
        match standpoint {
            Standpoint::AddressedAt => assert!(
                is_kind,
                "case {case:?}: a call addressed at a resource reports its KIND, got \
                 {resource_type:?}"
            ),
            Standpoint::References => assert!(
                !is_kind,
                "case {case:?}: a create that could not resolve a reference reports the request \
                 MEMBER that carried it, got {resource_type:?}"
            ),
        }
    }
}

/// The words the service EXPORTS for those two vocabularies are spelled as the model spells
/// them, so the builders and the responses cannot drift from the API's own wording.
#[test]
fn the_service_speaks_the_words_the_model_spells() {
    for (what, exported, expected) in [
        ("the connector kind", scep::state::RESOURCE_TYPE_CONNECTOR, KIND_CONNECTOR),
        ("the challenge kind", scep::state::RESOURCE_TYPE_CHALLENGE, KIND_CHALLENGE),
        (
            "the private CA reference member",
            scep::state::MEMBER_CERTIFICATE_AUTHORITY_ARN,
            MEMBER_CERTIFICATE_AUTHORITY_ARN,
        ),
        (
            "the connector reference member",
            scep::state::MEMBER_CONNECTOR_ARN,
            MEMBER_CONNECTOR_ARN,
        ),
        (
            "the challenge identifier member",
            scep::state::MEMBER_CHALLENGE_ARN,
            MEMBER_CHALLENGE_ARN,
        ),
    ] {
        assert_eq!(
            exported, expected,
            "case {what:?}: the service must spell this word as the model does, got \
             {exported:?}"
        );
    }
}
