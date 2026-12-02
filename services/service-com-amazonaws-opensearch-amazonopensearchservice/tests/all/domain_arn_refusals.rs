// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for how this service refuses a value that is not a DOMAIN ARN.
//!
//! Every case drives the real wire path — a signed `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees. The harness and the baseline `CreateDomain` body come from
//! [`super::domain_lifecycle`]; this suite adds no second copy of either.
//!
//! The rule under test: a member this model types as a domain ARN is read AS a domain ARN
//! before the input's constraints are reported on, so a value that is not one is refused
//! `400 ValidationException` with the service's own domain-ARN sentence — the form a domain
//! ARN has and the value the request sent — and with no constraint report at all. A member
//! the request OMITS is a different failure and keeps the absent-member clause, and a
//! well-formed ARN is past this check whatever it resolves to, so each operation's own
//! refusal class answers it.
//!
//! So the assertions span a SET of inputs rather than one call, differing along what the
//! rule generalises over: every member this model types as a domain ARN
//! (`smithy_query(query="operation", …)` reports `DomainArn` as the target of
//! `CompareDomainConfiguration`'s `SourceDomainArn` and `TargetDomainArn`,
//! `CreateVpcEndpoint`'s `DomainArn` and the `PeerDomainArn` of `AddReplicationPeer`,
//! `RemoveReplicationPeer`, `FailoverReplication` and `SwitchoverReplication`), times every
//! way a value can fail to be a domain ARN (no ARN at all, no resource, no resource name,
//! another partition's spelling, another resource type, an account that is not digits),
//! plus the two contrast rows above.

use serde_json::{json, Value};

use super::domain_lifecycle::{create_baseline, error_code, Answer, Emulator, PREFIX};

/// The error code every refused input of this service travels under.
const VALIDATION: &str = "ValidationException";

/// The domain whose replication plane the peer rows are sent to, and whose ARN the
/// well-formed contrast row is taken from.
const CALLER: &str = "domain-arn-caller";

/// The sentence this service refuses a value that is not a domain ARN with: the form a
/// domain ARN has, then the value as the request sent it, then a period and a trailing
/// space.
///
/// Reached by a sibling suite as `super::domain_arn_refusals::not_a_domain_arn`, so the
/// crate states that sentence once.
pub(crate) fn not_a_domain_arn(sent: &str) -> String {
    format!(
        "Invalid domain ARN format. Expected domain ARN (arn:aws*:*:*:*:domain/*) but \
         received: {sent}. "
    )
}

/// Values that are NOT domain ARNs, each failing in its own way: no ARN structure at all,
/// an ARN with no resource, one with no resource NAME, a partition that is not an AWS
/// partition, another resource type of the same service, and an account id that is not
/// digits.
const NOT_DOMAIN_ARNS: [&str; 6] = [
    "not-an-arn",
    "arn:aws:es:us-east-1:123456789012:domain",
    "arn:aws:es:us-east-1:123456789012:domain/",
    "arn:bws:es:us-east-1:123456789012:domain/some-domain",
    "arn:aws:es:us-east-1:123456789012:application/some-app",
    "arn:aws:es:us-east-1:12345678901a:domain/some-domain",
];

/// One operation that takes a domain ARN: the case name, the request it is sent as, and the
/// member the ARN is carried in, built around a value for that member.
struct Takes {
    case: &'static str,
    method: &'static str,
    uri: String,
    /// The whole request body with `sent` as the domain ARN.
    body: fn(&str) -> Value,
    /// That same body with the domain-ARN member left out, which is the contrast row.
    without: Value,
    /// The member path the absent-member clause names.
    omitted_member: &'static str,
}

/// Every operation of this model that takes a domain ARN, each with a well-formed
/// [`sibling`] ARN in the members that are not under test.
fn takes() -> Vec<Takes> {
    let replication =
        |action: &str| format!("{PREFIX}/opensearch/domain/{CALLER}/replication/{action}");
    vec![
        Takes {
            case: "CompareDomainConfiguration(SourceDomainArn)",
            method: "POST",
            uri: format!("{PREFIX}/opensearch/compareDomainConfiguration"),
            body: |sent| {
                json!({
                    "SourceDomainArn": sent,
                    "TargetDomainArn": sibling(),
                    "Categories": ["templates"],
                })
            },
            without: json!({
                "TargetDomainArn": sibling(),
                "Categories": ["templates"],
            }),
            omitted_member: "sourceDomainArn",
        },
        Takes {
            case: "CompareDomainConfiguration(TargetDomainArn)",
            method: "POST",
            uri: format!("{PREFIX}/opensearch/compareDomainConfiguration"),
            body: |sent| {
                json!({
                    "SourceDomainArn": sibling(),
                    "TargetDomainArn": sent,
                    "Categories": ["templates"],
                })
            },
            without: json!({
                "SourceDomainArn": sibling(),
                "Categories": ["templates"],
            }),
            omitted_member: "targetDomainArn",
        },
        Takes {
            case: "CreateVpcEndpoint(DomainArn)",
            method: "POST",
            uri: format!("{PREFIX}/opensearch/vpcEndpoints"),
            body: |sent| {
                json!({
                    "DomainArn": sent,
                    "VpcOptions": { "SubnetIds": ["subnet-0fff0000000000001"] },
                })
            },
            without: json!({
                "VpcOptions": { "SubnetIds": ["subnet-0fff0000000000001"] },
            }),
            omitted_member: "domainArn",
        },
        Takes {
            case: "AddReplicationPeer(PeerDomainArn)",
            method: "POST",
            uri: replication("addPeer"),
            body: |sent| json!({ "PeerDomainArn": sent }),
            without: json!({}),
            omitted_member: "peerDomainArn",
        },
        Takes {
            case: "RemoveReplicationPeer(PeerDomainArn)",
            method: "POST",
            uri: replication("removePeer"),
            body: |sent| json!({ "PeerDomainArn": sent }),
            without: json!({}),
            omitted_member: "peerDomainArn",
        },
        Takes {
            case: "FailoverReplication(PeerDomainArn)",
            method: "POST",
            uri: replication("failover"),
            body: |sent| json!({ "PeerDomainArn": sent, "AllowDataLoss": true }),
            without: json!({ "AllowDataLoss": true }),
            omitted_member: "peerDomainArn",
        },
        Takes {
            case: "SwitchoverReplication(PeerDomainArn)",
            method: "POST",
            uri: replication("switchover"),
            body: |sent| json!({ "PeerDomainArn": sent }),
            without: json!({}),
            omitted_member: "peerDomainArn",
        },
    ]
}

/// The well-formed domain ARN a body carries in the member that is NOT under test.
///
/// A literal of the form the control plane itself reports (`arn:aws:es:<region>:<account
/// id>:domain/<name>`), because the body builders above are plain functions: what each row
/// asserts is the member under test, and the sibling member only has to be past the same
/// check.
fn sibling() -> String {
    "arn:aws:es:us-east-1:123456789012:domain/a-sibling-domain".to_string()
}

/// Every request of [`takes`] carrying `sent`, answered.
async fn answered(emulator: &Emulator, sent: &str) -> Vec<(&'static str, Answer)> {
    let mut answers = Vec::new();
    for takes in takes() {
        let answer = emulator
            .call(takes.method, &takes.uri, Some((takes.body)(sent)))
            .await;
        answers.push((takes.case, answer));
    }
    answers
}

#[tokio::test]
async fn a_value_that_is_not_a_domain_arn_is_refused_with_the_services_own_sentence() {
    let emulator = Emulator::new();
    create_baseline(&emulator, CALLER).await;

    for sent in NOT_DOMAIN_ARNS {
        for (operation, answer) in answered(&emulator, sent).await {
            let case = format!("{operation} = {sent:?}");
            assert_eq!(
                (answer.status, error_code(&answer).as_str()),
                (400, VALIDATION),
                "case {case}: expected 400 {VALIDATION}, got {} with {:?}",
                answer.status,
                answer.body
            );
            assert_eq!(
                answer.body["message"].as_str(),
                Some(not_a_domain_arn(sent).as_str()),
                "case {case}: expected the service's domain-ARN sentence, got {:?}",
                answer.body
            );
        }
    }
}

#[tokio::test]
async fn an_omitted_domain_arn_keeps_the_absent_member_clause() {
    let emulator = Emulator::new();
    create_baseline(&emulator, CALLER).await;

    // The contrast that keeps the sentence to a VALUE: a member the request does not carry
    // is not a value that fails to be a domain ARN, so it earns the clause every absent
    // required member of this service earns.
    for takes in takes() {
        let case = format!("{} omitted", takes.case);
        let answer = emulator
            .call(takes.method, &takes.uri, Some(takes.without.clone()))
            .await;
        assert_eq!(
            (answer.status, error_code(&answer).as_str()),
            (400, VALIDATION),
            "case {case}: expected 400 {VALIDATION}, got {} with {:?}",
            answer.status,
            answer.body
        );
        assert_eq!(
            answer.body["message"].as_str(),
            Some(
                format!(
                    "1 validation error detected: Value null at '{}' failed to satisfy \
                     constraint: Member must not be null",
                    takes.omitted_member
                )
                .as_str()
            ),
            "case {case}: expected the absent-member clause, got {:?}",
            answer.body
        );
    }
}

#[tokio::test]
async fn a_well_formed_domain_arn_is_past_this_check_whatever_it_resolves_to() {
    let emulator = Emulator::new();
    let created = create_baseline(&emulator, CALLER).await;
    let caller_arn = created["ARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case CreateDomain({CALLER:?}): expected an ARN, got {created:?}"))
        .to_string();
    // A well-formed ARN of this account naming a domain nobody created, derived from one the
    // control plane itself reported, so the partition, Region and account are the service's.
    let (prefix, _) = caller_arn
        .rsplit_once('/')
        .unwrap_or_else(|| panic!("expected a domain ARN with a resource name, got {caller_arn:?}"));
    let unresolvable = format!("{prefix}/never-created-domain");

    // The other side of the rule: such a value is PAST the domain-ARN check, so whatever
    // each operation then answers, none of them answers this sentence.
    for (operation, answer) in answered(&emulator, &unresolvable).await {
        let case = format!("{operation} = {unresolvable:?}");
        let message = answer.body["message"].as_str().unwrap_or_default();
        assert_ne!(
            message,
            not_a_domain_arn(&unresolvable),
            "case {case}: a well-formed ARN must not earn the domain-ARN sentence, got {:?}",
            answer.body
        );
    }
}
