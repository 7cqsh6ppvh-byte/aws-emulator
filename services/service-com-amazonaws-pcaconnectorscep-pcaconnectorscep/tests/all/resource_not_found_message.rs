// SPDX-License-Identifier: CC0-1.0

//! Every `ResourceNotFoundException` this service answers is worded the same way.
//!
//! The rule under test: the error's required `Message` is not free text — it is the word the
//! refusal NAMES, the fixed words `" was not found: "`, the `ResourceId`, and a terminating
//! `.` (smithy_query: shape ResourceNotFoundException, whose three members are all required).
//!
//! The word the SENTENCE names is what the call could not resolve, from the CALLER's
//! standpoint. A call ADDRESSED AT a resource — every read of this service, which names it in
//! its own path or query — names the KIND of resource it was asked about (`Connector`,
//! `Challenge`), the subject of the call being the only resource in question, and names it
//! however the ARN came to name nothing. A CREATE handed a reference that resolves to nothing
//! is not addressed at that resource — the resource it is about is the one it would have
//! created — so its sentence names the REQUEST MEMBER that carried the reference
//! (`CreateChallenge`'s `ConnectorArn`, `CreateConnector`'s `CertificateAuthorityArn`),
//! telling a caller which parameter of its own request named nothing.
//!
//! What the error DISCRIMINATES on is a different question, and `ResourceType`'s own doc
//! states its whole domain: it "can be either `Connector` or `Challenge`" (smithy_query: doc
//! shape ResourceNotFoundException member ResourceType). A request member's name is not a
//! value that domain holds, so EVERY answer — a read's and a create's alike — reports in that
//! member the resource KIND the `ResourceId` ARN names, whatever its sentence names.
//!
//! Every case drives the service the way a client does, one HTTP request per call through the
//! same `MultiServiceRouter` the emulator boots. The rows differ along what the rule
//! generalises over: which operation raises the error, which resource kind the ARN names, HOW
//! the ARN came to name nothing (never created, deleted, owner torn down, an id under a live
//! owner), the partition and Region segments of the ARN, the resource ids, and how many other
//! records are stored when the call arrives. The five recorded read paths are five of the
//! rows.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{self, label, new_router, Answer};
use service_com_amazonaws_pcaconnectorscep_pcaconnectorscep::state;

/// A region that is NOT the emulator default, so nothing here can pass by a hardcoded one.
const REGION: &str = "eu-west-2";

/// The canonical emulator account id every ARN of this service carries.
const ACCOUNT: &str = "000000000000";

/// The two resource KINDS this service owns, from the service's own vocabulary rather than
/// respelled here: what a call ADDRESSED AT a resource reports.
const RESOURCE_TYPE_CONNECTOR: &str = state::RESOURCE_TYPE_CONNECTOR;
const RESOURCE_TYPE_CHALLENGE: &str = state::RESOURCE_TYPE_CHALLENGE;

/// The request members that carry a REFERENCE to another resource, which is what the creates
/// name in their sentence (smithy_query: operations CreateChallenge, CreateConnector).
const CONNECTOR_REFERENCE_MEMBER: &str = state::MEMBER_CONNECTOR_ARN;

/// Every word a 404 of this service can open its SENTENCE with: the two resource kinds a call
/// addressed at a resource names, and the two reference members a create names.
const SENTENCE_WORDS: &[&str] = &[
    RESOURCE_TYPE_CONNECTOR,
    RESOURCE_TYPE_CHALLENGE,
    CONNECTOR_REFERENCE_MEMBER,
    state::MEMBER_CERTIFICATE_AUTHORITY_ARN,
];

/// The WHOLE domain of the `ResourceType` member, as its own doc states it: the two resource
/// kinds and nothing else. A reference member's name is not in it, so no answer may carry one
/// there.
const RESOURCE_TYPE_DOMAIN: &[&str] = &[RESOURCE_TYPE_CONNECTOR, RESOURCE_TYPE_CHALLENGE];

/// Private-CA ARNs matching `CertificateAuthorityArn`'s own pattern. Rows name different CAs,
/// so no assertion can pass by echoing one recorded value.
const CA_ARNS: &[&str] = &[
    "arn:aws:acm-pca:eu-west-2:000000000000:certificate-authority/11111111-2222-3333-4444-555555555555",
    "arn:aws:acm-pca:eu-west-2:000000000000:certificate-authority/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
    "arn:aws:acm-pca:eu-west-2:000000000000:certificate-authority/0123456f-89ab-cdef-0123-456789abcdef",
    "arn:aws:acm-pca:eu-west-2:000000000000:certificate-authority/deadbeef-0000-1111-2222-333344445555",
];

/// The sentence the rule requires, spelled here independently of the service's own helper so
/// a change to either side is a failure rather than a tautology.
fn expected_message(resource_type: &str, resource_id: &str) -> String {
    format!("{resource_type} was not found: {resource_id}.")
}

/// A connector ARN of exactly the form `ConnectorArn`'s own pattern requires.
fn connector_arn(partition: &str, region: &str, connector_id: &str) -> String {
    format!("arn:{partition}:pca-connector-scep:{region}:{ACCOUNT}:connector/{connector_id}")
}

/// A challenge ARN: its connector's ARN plus the challenge segment `ChallengeArn`'s own
/// pattern requires.
fn challenge_arn(connector_arn: &str, challenge_id: &str) -> String {
    format!("{connector_arn}/challenge/{challenge_id}")
}

/// Which operation a row drives. Every operation of this service that ANSWERS
/// `ResourceNotFoundException` and identifies its resource by ARN is here, plus the two
/// deletes the rows drive to make a record go away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    GetConnector,
    ListChallengeMetadata,
    CreateChallenge,
    DeleteConnector,
    GetChallengeMetadata,
    GetChallengePassword,
    DeleteChallenge,
}

impl Op {
    /// One call of this operation, naming `arn` as the resource it is about.
    async fn call(self, router: &MultiServiceRouter, arn: &str) -> Answer {
        let encoded = label(arn);
        match self {
            Self::GetConnector => {
                harness::call(router, REGION, "GET", &format!("/connectors/{encoded}"), None).await
            }
            Self::ListChallengeMetadata => {
                harness::call(
                    router,
                    REGION,
                    "GET",
                    &format!("/challengeMetadata?ConnectorArn={encoded}"),
                    None,
                )
                .await
            }
            Self::CreateChallenge => {
                harness::call(
                    router,
                    REGION,
                    "POST",
                    "/challenges",
                    Some(json!({ "ConnectorArn": arn })),
                )
                .await
            }
            Self::DeleteConnector => {
                harness::call(
                    router,
                    REGION,
                    "DELETE",
                    &format!("/connectors/{encoded}"),
                    None,
                )
                .await
            }
            Self::GetChallengeMetadata => {
                harness::call(
                    router,
                    REGION,
                    "GET",
                    &format!("/challengeMetadata/{encoded}"),
                    None,
                )
                .await
            }
            Self::GetChallengePassword => {
                harness::call(
                    router,
                    REGION,
                    "GET",
                    &format!("/challengePasswords/{encoded}"),
                    None,
                )
                .await
            }
            Self::DeleteChallenge => {
                harness::call(
                    router,
                    REGION,
                    "DELETE",
                    &format!("/challenges/{encoded}"),
                    None,
                )
                .await
            }
        }
    }
}

/// Every operation a connector ARN can be handed to that ANSWERS this error, with what its
/// 404 reports as `ResourceType`.
///
/// `DeleteConnector` is not among them: its whole output is the modelled 202 "accepted", so
/// an ARN that holds no connector is the end state it accepts rather than this error (see
/// `connector_delete_not_found`). Neither are the three tagging operations: they are served
/// by the resource-tagging layer, which reports an unresolvable ARN with its own error class
/// (see `resource_tags`, `tag_resource` and `untag_resource`).
const CONNECTOR_OPS: &[(Op, &str, &str)] = &[
    (
        Op::GetConnector,
        RESOURCE_TYPE_CONNECTOR,
        RESOURCE_TYPE_CONNECTOR,
    ),
    (
        Op::ListChallengeMetadata,
        RESOURCE_TYPE_CONNECTOR,
        RESOURCE_TYPE_CONNECTOR,
    ),
    // The create is handed that ARN as a REFERENCE rather than as the resource it is addressed
    // at, so its SENTENCE names the request member the reference arrived in; the kind it
    // discriminates on is the one that ARN names, the member being outside that member's
    // documented domain.
    (
        Op::CreateChallenge,
        CONNECTOR_REFERENCE_MEMBER,
        RESOURCE_TYPE_CONNECTOR,
    ),
];

/// Every operation a challenge ARN can be handed to that answers this error, likewise.
const CHALLENGE_OPS: &[(Op, &str, &str)] = &[
    (
        Op::GetChallengeMetadata,
        RESOURCE_TYPE_CHALLENGE,
        RESOURCE_TYPE_CHALLENGE,
    ),
    (
        Op::GetChallengePassword,
        RESOURCE_TYPE_CHALLENGE,
        RESOURCE_TYPE_CHALLENGE,
    ),
];

/// How the ARN under test came to name no record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Missing {
    /// Nothing was ever created under it.
    NeverCreated,
    /// The resource was created and then deleted, and its teardown has come due.
    Deleted,
    /// (Challenges only) the owning connector was deleted, taking the challenge with it.
    OwnerDeleted,
    /// (Challenges only) the owning connector is there and serving; the challenge id names
    /// nothing under it.
    UnknownUnderLiveOwner,
}

/// One row: an ARN that names nothing, and how it got that way.
#[derive(Debug)]
struct Row {
    name: &'static str,
    how: Missing,
    /// The partition in a hand-built ARN. `ConnectorArn`'s pattern allows `aws` and any
    /// `aws-<suffix>`, so a row can vary it.
    partition: &'static str,
    /// The Region segment of a hand-built ARN.
    region: &'static str,
    /// The connector uuid of a hand-built ARN.
    connector_id: &'static str,
    /// The challenge uuid of a hand-built challenge ARN.
    challenge_id: &'static str,
    /// How many OTHER connectors (each with a challenge) are stored when the call arrives, so
    /// no refusal can come from an empty store.
    siblings: usize,
}

const CONNECTOR_ROWS: &[Row] = &[
    Row {
        name: "connector never created, empty store",
        how: Missing::NeverCreated,
        partition: "aws",
        region: REGION,
        connector_id: "fa9ce23c-aedb-47ef-94d6-505cf953adba",
        challenge_id: "",
        siblings: 0,
    },
    Row {
        name: "connector never created, other records stored",
        how: Missing::NeverCreated,
        partition: "aws",
        region: REGION,
        connector_id: "ffffffff-eeee-dddd-cccc-bbbbbbbbbbbb",
        challenge_id: "",
        siblings: 2,
    },
    Row {
        name: "connector of another partition and region",
        how: Missing::NeverCreated,
        partition: "aws-us-gov",
        region: "us-gov-west-1",
        connector_id: "0123456f-89ab-cdef-0123-456789abcdef",
        challenge_id: "",
        siblings: 1,
    },
    Row {
        name: "connector deleted and torn down",
        how: Missing::Deleted,
        partition: "aws",
        region: REGION,
        connector_id: "",
        challenge_id: "",
        siblings: 1,
    },
];

const CHALLENGE_ROWS: &[Row] = &[
    Row {
        name: "challenge never created, empty store",
        how: Missing::NeverCreated,
        partition: "aws",
        region: REGION,
        connector_id: "fa9ce23c-aedb-47ef-94d6-505cf953adba",
        challenge_id: "1b7f2991-f611-452a-9050-38557f08ec1d",
        siblings: 0,
    },
    Row {
        name: "challenge never created, another partition and region",
        how: Missing::NeverCreated,
        partition: "aws-us-gov",
        region: "us-gov-west-1",
        connector_id: "0123456f-89ab-cdef-0123-456789abcdef",
        challenge_id: "99999999-8888-7777-6666-555555555555",
        siblings: 2,
    },
    Row {
        name: "challenge id nothing was created under a serving connector",
        how: Missing::UnknownUnderLiveOwner,
        partition: "aws",
        region: REGION,
        connector_id: "",
        challenge_id: "22222222-3333-4444-5555-666666666666",
        siblings: 1,
    },
    Row {
        name: "challenge deleted",
        how: Missing::Deleted,
        partition: "aws",
        region: REGION,
        connector_id: "",
        challenge_id: "",
        siblings: 0,
    },
    Row {
        name: "challenge whose connector was torn down",
        how: Missing::OwnerDeleted,
        partition: "aws",
        region: REGION,
        connector_id: "",
        challenge_id: "",
        siblings: 2,
    },
];

/// Create a connector from `ca_arn`, settle it into `ACTIVE`, and answer its ARN.
async fn active_connector(
    router: &MultiServiceRouter,
    engine: &engine::InMemoryEngine,
    case: &str,
    ca_arn: &str,
) -> String {
    let created = harness::call(
        router,
        REGION,
        "POST",
        "/connectors",
        Some(json!({ "CertificateAuthorityArn": ca_arn })),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "case {case:?}: expected 202 from CreateConnector, got {} / {:?}",
        created.status, created.body
    );
    let arn = created.body["ConnectorArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a ConnectorArn in {:?}", created.body))
        .to_string();
    harness::release_pending(engine, &arn);
    arn
}

/// Mint one challenge under `connector_arn` and answer its ARN.
async fn new_challenge(router: &MultiServiceRouter, case: &str, connector_arn: &str) -> String {
    let created = Op::CreateChallenge.call(router, connector_arn).await;
    assert_eq!(
        created.status, 202,
        "case {case:?}: expected 202 from CreateChallenge on {connector_arn:?}, got {} / {:?}",
        created.status, created.body
    );
    created.body["Challenge"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a Challenge Arn in {:?}", created.body))
        .to_string()
}

/// Fill the store with `count` settled connectors, each holding one challenge, so no refusal
/// below is answered out of an empty store.
async fn seed_siblings(
    router: &MultiServiceRouter,
    engine: &engine::InMemoryEngine,
    case: &str,
    count: usize,
) {
    for index in 0..count {
        let arn = active_connector(router, engine, case, CA_ARNS[index % CA_ARNS.len()]).await;
        new_challenge(router, case, &arn).await;
    }
}

/// Delete `arn` and let the clock make its teardown due, so the record is gone.
async fn tear_down_connector(
    router: &MultiServiceRouter,
    engine: &engine::InMemoryEngine,
    case: &str,
    arn: &str,
) {
    let accepted = Op::DeleteConnector.call(router, arn).await;
    assert_eq!(
        accepted.status, 202,
        "case {case:?}: expected 202 from DeleteConnector on {arn:?}, got {} / {:?}",
        accepted.status, accepted.body
    );
    harness::release_pending(engine, arn);
}

/// Assert one answer is the 404 the rule requires: the sentence naming what the call could not
/// resolve, the `ResourceId` it was handed, and a resource KIND in `ResourceType`.
fn assert_not_found(
    answer: &Answer,
    case: &str,
    operation: &str,
    arn: &str,
    names: &str,
    kind: &str,
) {
    assert_eq!(
        (answer.status, answer.error_type.as_str()),
        (404, "ResourceNotFoundException"),
        "case {case:?} on {operation}: expected 404 ResourceNotFoundException for {arn:?}, got \
         {} / {:?}",
        answer.status,
        answer.body
    );
    assert_eq!(
        answer.body["ResourceId"],
        json!(arn),
        "case {case:?} on {operation}: expected the requested ARN as ResourceId, got {:?}",
        answer.body
    );
    assert_eq!(
        answer.body["ResourceType"],
        json!(kind),
        "case {case:?} on {operation}: expected ResourceType {kind:?}, got {:?}",
        answer.body
    );
    assert!(
        RESOURCE_TYPE_DOMAIN.contains(&answer.body["ResourceType"].as_str().unwrap_or_default()),
        "case {case:?} on {operation}: ResourceType must be one of {RESOURCE_TYPE_DOMAIN:?}, got \
         {:?}",
        answer.body
    );
    assert_eq!(
        answer.message(),
        expected_message(names, arn),
        "case {case:?} on {operation}: expected AWS's not-found sentence, got {:?}",
        answer.message()
    );
    // The sentence's second half is the `ResourceId` field, whatever the first half names: no
    // operation may word one ARN and field another.
    assert!(
        answer
            .message()
            .ends_with(&format!(" was not found: {}.", answer.body["ResourceId"].as_str().unwrap_or_default())),
        "case {case:?} on {operation}: the Message must close on the ResourceId it carries, got \
         {:?}",
        answer.body
    );
}

/// The whole rule on a connector ARN that names nothing, row by operation.
#[tokio::test]
async fn every_operation_words_a_missing_connector_the_aws_way() {
    for row in CONNECTOR_ROWS {
        let case = row.name;
        for (op, names, kind) in CONNECTOR_OPS {
            let (router, engine) = new_router();
            seed_siblings(&router, &engine, case, row.siblings).await;

            let arn = match row.how {
                Missing::NeverCreated => {
                    connector_arn(row.partition, row.region, row.connector_id)
                }
                Missing::Deleted => {
                    let arn =
                        active_connector(&router, &engine, case, CA_ARNS[row.siblings % CA_ARNS.len()])
                            .await;
                    new_challenge(&router, case, &arn).await;
                    tear_down_connector(&router, &engine, case, &arn).await;
                    arn
                }
                other => panic!("case {case:?}: {other:?} is not a connector row"),
            };

            let answer = op.call(&router, &arn).await;
            assert_not_found(&answer, case, &format!("{op:?}"), &arn, names, kind);
        }
    }
}

/// The same rule on a challenge ARN that names nothing.
#[tokio::test]
async fn every_operation_words_a_missing_challenge_the_aws_way() {
    for row in CHALLENGE_ROWS {
        let case = row.name;
        for (op, names, kind) in CHALLENGE_OPS {
            let (router, engine) = new_router();
            seed_siblings(&router, &engine, case, row.siblings).await;

            let arn = match row.how {
                Missing::NeverCreated => challenge_arn(
                    &connector_arn(row.partition, row.region, row.connector_id),
                    row.challenge_id,
                ),
                Missing::UnknownUnderLiveOwner => {
                    let owner =
                        active_connector(&router, &engine, case, CA_ARNS[row.siblings % CA_ARNS.len()])
                            .await;
                    challenge_arn(&owner, row.challenge_id)
                }
                Missing::Deleted => {
                    let owner =
                        active_connector(&router, &engine, case, CA_ARNS[row.siblings % CA_ARNS.len()])
                            .await;
                    let arn = new_challenge(&router, case, &owner).await;
                    let deleted = Op::DeleteChallenge.call(&router, &arn).await;
                    assert_eq!(
                        deleted.status, 202,
                        "case {case:?}: expected 202 from DeleteChallenge, got {} / {:?}",
                        deleted.status, deleted.body
                    );
                    arn
                }
                Missing::OwnerDeleted => {
                    let owner =
                        active_connector(&router, &engine, case, CA_ARNS[row.siblings % CA_ARNS.len()])
                            .await;
                    let arn = new_challenge(&router, case, &owner).await;
                    tear_down_connector(&router, &engine, case, &owner).await;
                    arn
                }
            };

            let answer = op.call(&router, &arn).await;
            assert_not_found(&answer, case, &format!("{op:?}"), &arn, names, kind);
        }
    }
}

/// The rule holds wherever this error is raised, not only for a record that is gone:
/// `GetChallengePassword` answers the same 404 — same sentence, same fields — for a STORED
/// challenge whose connector has been accepted for teardown and so has no password to hand
/// out, while the readers that still report that record answer 200.
#[tokio::test]
async fn a_challenge_whose_connector_is_not_serving_gets_the_same_sentence() {
    // Rows differ in how many challenges the connector holds and which of them is asked for,
    // so the sentence cannot come from there being exactly one.
    for (count, asked) in [(1usize, 0usize), (2, 1), (3, 0), (3, 2)] {
        let case = format!("{count} challenges, asking for #{asked}");
        let (router, engine) = new_router();
        let owner = active_connector(&router, &engine, &case, CA_ARNS[count % CA_ARNS.len()]).await;

        let mut challenges = Vec::new();
        for _ in 0..count {
            challenges.push(new_challenge(&router, &case, &owner).await);
        }
        let arn = challenges[asked].clone();

        let accepted = Op::DeleteConnector.call(&router, &owner).await;
        assert_eq!(
            accepted.status, 202,
            "case {case:?}: expected 202 from DeleteConnector, got {} / {:?}",
            accepted.status, accepted.body
        );
        // Pin the teardown window, so the record is still stored while it is read.
        harness::hold_pending(&engine, &owner);

        let password = Op::GetChallengePassword.call(&router, &arn).await;
        assert_not_found(
            &password,
            &case,
            "GetChallengePassword",
            &arn,
            RESOURCE_TYPE_CHALLENGE,
            RESOURCE_TYPE_CHALLENGE,
        );

        let metadata = Op::GetChallengeMetadata.call(&router, &arn).await;
        assert_eq!(
            metadata.status, 200,
            "case {case:?}: the metadata of a stored challenge must still be reported, got {} / \
             {:?}",
            metadata.status, metadata.body
        );
    }
}

// ---------------------------------------------------------------------------
// The `ResourceType` member's domain, over both kinds and every operation.
// ---------------------------------------------------------------------------

/// One hand-built ARN that names nothing, with the kind the ARN's own FORM makes it.
///
/// The segments vary along everything the ARN patterns let a caller vary (smithy_query:
/// shapes ConnectorArn and ChallengeArn): the partition, the Region, the twelve-digit
/// account, the connector uuid and — for a challenge ARN — the challenge uuid. None of them
/// may change the word the 404 carries.
#[derive(Debug, Clone, Copy)]
struct ArnRow {
    name: &'static str,
    partition: &'static str,
    region: &'static str,
    account: &'static str,
    connector_id: &'static str,
    /// Empty makes the row a connector ARN; a uuid appends the challenge segment.
    challenge_id: &'static str,
}

impl ArnRow {
    fn arn(&self) -> String {
        let connector = format!(
            "arn:{}:pca-connector-scep:{}:{}:connector/{}",
            self.partition, self.region, self.account, self.connector_id
        );
        if self.challenge_id.is_empty() {
            connector
        } else {
            format!("{connector}/challenge/{}", self.challenge_id)
        }
    }

    /// What a call ADDRESSED AT this ARN reports, decided from the ARN's own form: the
    /// challenge segment makes it a challenge, anything else a connector.
    fn expected_resource_type(&self) -> &'static str {
        if self.challenge_id.is_empty() {
            RESOURCE_TYPE_CONNECTOR
        } else {
            RESOURCE_TYPE_CHALLENGE
        }
    }

    /// The operations such an ARN can be handed to, with the word each one's sentence names
    /// and the kind each one discriminates on.
    fn operations(&self) -> &'static [(Op, &'static str, &'static str)] {
        if self.challenge_id.is_empty() {
            CONNECTOR_OPS
        } else {
            CHALLENGE_OPS
        }
    }
}

/// ARNs no record was ever created under, spanning both resource kinds and every segment the
/// patterns allow to vary.
const DOMAIN_ROWS: &[ArnRow] = &[
    ArnRow {
        name: "connector ARN of this partition and the request's own Region",
        partition: "aws",
        region: REGION,
        account: ACCOUNT,
        connector_id: "7d1f3b52-9a0c-4e6d-8f21-0b4c5d6e7f80",
        challenge_id: "",
    },
    ArnRow {
        name: "connector ARN of the GovCloud partition",
        partition: "aws-us-gov",
        region: "us-gov-east-1",
        account: ACCOUNT,
        connector_id: "0123456f-89ab-cdef-0123-456789abcdef",
        challenge_id: "",
    },
    ArnRow {
        name: "connector ARN of the China partition and another account",
        partition: "aws-cn",
        region: "cn-north-1",
        account: "123456789012",
        connector_id: "deadbeef-0000-1111-2222-333344445555",
        challenge_id: "",
    },
    ArnRow {
        name: "challenge ARN of this partition and the request's own Region",
        partition: "aws",
        region: REGION,
        account: ACCOUNT,
        connector_id: "7d1f3b52-9a0c-4e6d-8f21-0b4c5d6e7f80",
        challenge_id: "1b7f2991-f611-452a-9050-38557f08ec1d",
    },
    ArnRow {
        name: "challenge ARN of the GovCloud partition and another account",
        partition: "aws-us-gov",
        region: "us-gov-west-1",
        account: "210987654321",
        connector_id: "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
        challenge_id: "99999999-8888-7777-6666-555555555555",
    },
    ArnRow {
        name: "challenge ARN of the China partition",
        partition: "aws-cn",
        region: "cn-northwest-1",
        account: ACCOUNT,
        connector_id: "11111111-2222-3333-4444-555555555555",
        challenge_id: "22222222-3333-4444-5555-666666666666",
    },
];

/// Whichever operation answers this error, the `ResourceType` it carries is the resource KIND
/// the ARN it was handed names — that member's own doc admitting the two kinds and nothing
/// else — while the SENTENCE names what the call itself could not resolve: that same kind for a
/// READ, which is addressed at the resource, and the REFERENCE MEMBER for a create, which is
/// not.
#[tokio::test]
async fn resource_type_names_the_kind_the_arn_names_whichever_operation_answers() {
    for row in DOMAIN_ROWS {
        let case = row.name;
        let arn = row.arn();
        let addressed_kind = row.expected_resource_type();

        for (op, names, kind) in row.operations() {
            let (router, engine) = new_router();
            // A live connector with a live challenge is stored when the call arrives, so no
            // refusal below can come from an empty store.
            let live = active_connector(&router, &engine, case, CA_ARNS[0]).await;
            new_challenge(&router, case, &live).await;

            let answer = op.call(&router, &arn).await;
            let operation = format!("{op:?}");
            assert_not_found(&answer, case, &operation, &arn, names, kind);

            let answered = answer.body["ResourceType"].as_str().unwrap_or_default();
            // The kind follows the ARN's own form, never the operation that was called: the
            // create handed the same ARN as a reference discriminates on it exactly as the
            // reads addressed at it do.
            assert_eq!(
                answered, addressed_kind,
                "case {case:?} on {operation}: expected the kind {addressed_kind:?} the ARN \
                 names, got {answered:?}"
            );
            // And the create is still the one answer whose sentence names a parameter rather
            // than a kind.
            let sentence_word = answer
                .message()
                .split(" was not found: ")
                .next()
                .unwrap_or_default()
                .to_string();
            assert!(
                SENTENCE_WORDS.contains(&sentence_word.as_str()),
                "case {case:?} on {operation}: the sentence must open with one of \
                 {SENTENCE_WORDS:?}, got {:?}",
                answer.message()
            );
            let expected_word = if *op == Op::CreateChallenge {
                CONNECTOR_REFERENCE_MEMBER
            } else {
                addressed_kind
            };
            assert_eq!(
                sentence_word, expected_word,
                "case {case:?} on {operation}: expected the sentence to name \
                 {expected_word:?}, got {:?}",
                answer.message()
            );
        }
    }
}

/// The create's half of the rule, independent of everything else the request carries and of
/// what the store holds: `CreateChallenge` handed a `ConnectorArn` that resolves to no
/// connector WORDS ITS SENTENCE with that member, carries the supplied ARN as `ResourceId` and
/// the kind that ARN names as `ResourceType` — while the READS handed that same ARN in that
/// same store word their sentence with the kind they were asked about, each from its own
/// standpoint, and discriminate on the same kind the create does.
///
/// The rows differ along what the rule generalises over: the other input members the create
/// models (a `ClientToken`, which makes the call retryable, and `Tags`), the partition, Region
/// and id segments of the unresolvable ARN, and how many connectors and challenges are stored
/// when the call arrives. None of them may change the words the refusal carries.
#[tokio::test]
async fn a_create_words_its_sentence_from_the_member_the_reference_arrived_in() {
    let rows: &[(&str, &str, &str, usize, serde_json::Value)] = &[
        (
            "the reference alone, empty store",
            "aws",
            "fa9ce23c-aedb-47ef-94d6-505cf953adba",
            0,
            json!({}),
        ),
        (
            "a client token, which makes the call retryable",
            "aws",
            "0123456f-89ab-cdef-0123-456789abcdef",
            1,
            json!({ "ClientToken": "create-challenge-retry-1" }),
        ),
        (
            "tags, with other records stored",
            "aws",
            "ffffffff-eeee-dddd-cccc-bbbbbbbbbbbb",
            2,
            json!({ "Tags": { "owner": "platform", "env": "test" } }),
        ),
        (
            "every other input at once, on an ARN of another partition and Region",
            "aws-us-gov",
            "deadbeef-0000-1111-2222-333344445555",
            3,
            json!({
                "ClientToken": "create-challenge-everything-1",
                "Tags": { "owner": "platform" },
            }),
        ),
    ];

    for (case, partition, connector_id, siblings, extra) in rows {
        let (router, engine) = new_router();
        seed_siblings(&router, &engine, case, *siblings).await;

        let region = if *partition == "aws" {
            REGION
        } else {
            "us-gov-west-1"
        };
        let arn = connector_arn(partition, region, connector_id);

        let mut request = json!({ "ConnectorArn": arn });
        for (member, value) in extra.as_object().expect("the row's other input members") {
            request[member.as_str()] = value.clone();
        }
        let refused = harness::call(&router, REGION, "POST", "/challenges", Some(request)).await;
        assert_not_found(
            &refused,
            case,
            "CreateChallenge",
            &arn,
            CONNECTOR_REFERENCE_MEMBER,
            RESOURCE_TYPE_CONNECTOR,
        );

        // The same ARN, in the same store, handed to the calls that ARE addressed at that
        // connector: those name the kind they were asked about, where the create named the
        // parameter of its own request — two sentences, one `ResourceType` to branch on.
        for op in [Op::GetConnector, Op::ListChallengeMetadata] {
            let answer = op.call(&router, &arn).await;
            assert_not_found(
                &answer,
                case,
                &format!("{op:?}"),
                &arn,
                RESOURCE_TYPE_CONNECTOR,
                RESOURCE_TYPE_CONNECTOR,
            );
            assert_ne!(
                answer.message(),
                refused.message(),
                "case {case:?}: {op:?} is addressed at the connector and the create merely \
                 references it, so the two sentences name different words, got {:?} for both",
                refused.message()
            );
            assert_eq!(
                answer.body["ResourceType"],
                refused.body["ResourceType"],
                "case {case:?}: both answers discriminate on the kind the ARN names, got {:?} \
                 and {:?}",
                answer.body["ResourceType"],
                refused.body["ResourceType"]
            );
        }

        // The refused create minted nothing: the store still holds exactly the connectors the
        // seeding gave it.
        let listed = harness::call(&router, REGION, "GET", "/connectors", None).await;
        assert_eq!(
            listed.count("Connectors"),
            *siblings,
            "case {case:?}: the refused create must register nothing, got {:?}",
            listed.body
        );
    }
}

// ---------------------------------------------------------------------------
// Every 404 of this service states its sentence from the word the call could not resolve.
// ---------------------------------------------------------------------------

/// Whichever operation answers this error, and whichever ARN it was handed, the sentence opens
/// with a word this service's vocabulary holds — a resource kind for a call addressed at a
/// resource, a reference member for a create — and closes on the `ResourceId` field, while
/// `ResourceType` stays inside its own documented domain, so a client that parses the
/// `Message` and a client that branches on `ResourceType` are each told something the model
/// admits.
#[tokio::test]
async fn every_404_states_its_sentence_from_the_word_the_call_could_not_resolve() {
    for row in DOMAIN_ROWS {
        let case = row.name;
        let arn = row.arn();

        let (router, engine) = new_router();
        // A live connector holding a live challenge, so nothing below is refused out of an
        // empty store.
        let live = active_connector(&router, &engine, case, CA_ARNS[1]).await;
        new_challenge(&router, case, &live).await;

        for (op, names, kind) in row.operations() {
            let operation = format!("{op:?}");
            let answer = op.call(&router, &arn).await;
            assert_eq!(
                (answer.status, answer.error_type.as_str()),
                (404, "ResourceNotFoundException"),
                "case {case:?} on {operation}: expected 404 ResourceNotFoundException for \
                 {arn:?}, got {} / {:?}",
                answer.status,
                answer.body
            );

            let answered = answer.body["ResourceType"].as_str().unwrap_or_default();
            assert!(
                RESOURCE_TYPE_DOMAIN.contains(&answered),
                "case {case:?} on {operation}: ResourceType must be one of \
                 {RESOURCE_TYPE_DOMAIN:?}, got {answered:?}"
            );
            assert_eq!(
                answered, *kind,
                "case {case:?} on {operation}: expected the kind {kind:?}, got {answered:?}"
            );
            assert!(
                SENTENCE_WORDS.contains(names),
                "case {case:?} on {operation}: the row's expected sentence word must be one of \
                 {SENTENCE_WORDS:?}, got {names:?}"
            );
            assert_eq!(
                answer.message(),
                expected_message(names, &arn),
                "case {case:?} on {operation}: the sentence must name what the call could not \
                 resolve, got {:?}",
                answer.message()
            );
        }
    }
}


