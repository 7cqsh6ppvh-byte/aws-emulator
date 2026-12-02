// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the ORDER a promotion of a replication relationship
//! (`FailoverReplication`, `SwitchoverReplication`) settles its refusals in.
//!
//! The RULE, asserted over a SET of inputs rather than over one call: an operation addressed
//! to a domain by a path label resolves that domain in this service's state FIRST, and a name
//! this account holds no domain under is answered in the missing-resource class — the recorded
//! wire status, `x-amzn-errortype: ResourceNotFoundException`, and the one unknown-domain
//! sentence naming the ARN composed from the request's own Region, this account and the name
//! the path carried — before any precondition the request BODY carries is judged. A client
//! branches on the error class, so a call naming a domain that is not there must never be
//! answered as a bad request about a member the caller supplied deliberately.
//!
//! The rows differ along what the rule generalises over: the Region the request is signed for
//! (five, four of them not the harness's default), the shape and length of the domain name
//! (the 3-character lower bound `DomainName` publishes, a hyphenated 28-character upper bound,
//! a digit-carrying name), the promotion called, and WHICH body precondition the request would
//! otherwise fall at (the data-loss acknowledgement withheld, a peer that names no domain, a
//! peer in another account). The ARN of every expectation is built by the emulator's own ARN
//! composer from the Region the row signs for, so no partition, account id or Region is a
//! literal of one run.
//!
//! The second test is the other half of the same ordering: a domain that DOES resolve still
//! meets the promotion's own body preconditions, each in its own refusal class, and a refused
//! promotion leaves the domain's arrangement as it found it.
//!
//! Every case drives the real wire path — a signed `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client sees.
//! The harness is this crate's own ([`super::domain_lifecycle`]); this suite adds no second
//! copy of it.

use bytes::Bytes;
use serde_json::{json, Value};

use super::domain_lifecycle::{
    error_code, Answer, Emulator, DEFAULT_ACCESS_KEY_ID, PREFIX, RECORDED_NOT_FOUND_STATUS,
};

/// The error code this service's missing-resource refusals travel under.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The error code its refused request inputs travel under.
const VALIDATION: &str = "ValidationException";

/// The status a refused request input is answered on, which the model annotates
/// `ValidationException` with.
const VALIDATION_STATUS: u16 = 400;

/// The ARN namespace of this service, which an OpenSearch Service domain ARN names
/// (`smithy_query(query="service_info")`: `arnNamespace` `es`).
const ARN_NAMESPACE: &str = "es";

/// What a failover with `AllowDataLoss` unset says of the request itself
/// (`smithy_query(query="doc",shape="FailoverReplicationRequest",member="AllowDataLoss")`:
/// "You must set this to true; the request is rejected otherwise").
const DATA_LOSS_MESSAGE: &str =
    "AllowDataLoss must be true to fail over, because writes that had not yet replicated \
     are lost";

/// What this service says of a name that names no stored domain.
fn not_found_message(arn: &str) -> String {
    format!("Domain not found: {arn}")
}

/// What it says of a domain that replicates with nobody — the subject is the CALLING
/// domain's own ARN.
fn not_replicating_message(arn: &str) -> String {
    format!("Domain is not replicating: {arn}")
}

/// The ARN a domain of this account and `region` carries, composed by the emulator's own
/// composer — so the partition and the account id of an expectation are the emulator's
/// rather than values written into this suite, and the only parts a row chooses are the
/// Region it signs for and the name its path carries.
fn domain_arn(region: &str, name: &str) -> String {
    engine::emulator_arn(ARN_NAMESPACE, region, &format!("domain/{name}"))
}

/// The same ARN with its account-id field replaced, for a row naming a peer this account
/// does not hold — still inside `DomainArn`'s published pattern
/// (`smithy_query(query="shape",shape="DomainArn")`).
fn arn_in_account(arn: &str, account: &str) -> String {
    let mut fields: Vec<String> = arn.split(':').map(str::to_string).collect();
    if let Some(held) = fields.get_mut(4) {
        *held = account.to_string();
    }
    fields.join(":")
}

/// One `POST` of a domain's replication plane (`failover` or `switchover`), signed for
/// `region` — so the Region the refusal's ARN is composed from is the one the request names
/// rather than the harness's default.
///
/// The harness's own `call` fixes the credential scope's Region, so this builds the request
/// itself: the same bodiless-signature shape, with the scope's Region as the only difference.
async fn promotion(
    emulator: &Emulator,
    region: &str,
    domain: &str,
    action: &str,
    body: Value,
) -> Answer {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!(
            "{PREFIX}/opensearch/domain/{domain}/replication/{action}"
        ))
        .header("host", "es.amazonaws.com")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential={DEFAULT_ACCESS_KEY_ID}/20260101/{region}/es/aws4_request, \
                 SignedHeaders=host, Signature=0"
            ),
        )
        .header("content-type", "application/json")
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    emulator.dispatch(request).await
}

/// `DescribeDomainReplication` signed for `region`: `GET /2021-01-01/opensearch/domain/
/// {DomainName}/replication`.
async fn describe_replication(emulator: &Emulator, region: &str, domain: &str) -> Answer {
    let request = http::Request::builder()
        .method("GET")
        .uri(format!("{PREFIX}/opensearch/domain/{domain}/replication"))
        .header("host", "es.amazonaws.com")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential={DEFAULT_ACCESS_KEY_ID}/20260101/{region}/es/aws4_request, \
                 SignedHeaders=host, Signature=0"
            ),
        )
        .body(Bytes::new())
        .expect("the test request is well formed");
    emulator.dispatch(request).await
}

/// Create a domain and hand back the ARN its own `DomainStatus` reports, so no case composes
/// the ARN of a domain that exists by hand.
async fn given_domain(emulator: &Emulator, name: &str) -> String {
    let created = emulator.create(json!({ "DomainName": name })).await;
    assert_eq!(
        created.status, 200,
        "case CreateDomain({name:?}): expected 200, got {} with {:?}",
        created.status, created.body
    );
    created.body["DomainStatus"]["ARN"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case CreateDomain({name:?}): expected an ARN, got {:?}",
                created.body
            )
        })
        .to_string()
}

/// Assert one refusal's whole wire answer: the status, the error code a client branches on
/// and the message.
fn refused_with(answer: &Answer, case: &str, status: u16, code: &str, message: &str) {
    assert_eq!(
        (answer.status, error_code(answer).as_str()),
        (status, code),
        "case {case}: expected {status} {code}, got {} {:?} with {:?}",
        answer.status,
        error_code(answer),
        answer.body
    );
    assert_eq!(
        answer.error.as_deref(),
        Some(code),
        "case {case}: expected x-amzn-errortype {code}, got {:?}",
        answer.error
    );
    assert_eq!(
        answer.body["message"].as_str(),
        Some(message),
        "case {case}: expected message {message:?}, got {:?}",
        answer.body
    );
}

/// One row of [`a_promotion_resolves_its_domain_before_any_body_precondition`].
struct Row {
    /// What the row varies, named in every assertion of it.
    case: &'static str,
    /// The Region the request is signed for.
    region: &'static str,
    /// The domain the path names — one nobody created.
    domain: &'static str,
    /// The promotion called: the path's last segment.
    action: &'static str,
    /// Whether the body acknowledges data loss (`None` for the promotion that models no such
    /// member).
    allow_data_loss: Option<bool>,
    /// The account the peer the body names belongs to, when it is not this one.
    peer_account: Option<&'static str>,
}

/// The table, whose rows differ along the Region, the name's shape and length, the promotion
/// and the body precondition the request would otherwise fall at.
fn rows() -> Vec<Row> {
    vec![
        Row {
            // The 3-character lower bound `DomainName` publishes
            // (`smithy_query(query="shape",shape="DomainName")`: len 3..28).
            case: "the shortest name, a failover withholding the acknowledgement",
            region: "us-east-1",
            domain: "osr",
            action: "failover",
            allow_data_loss: Some(false),
            peer_account: None,
        },
        Row {
            // The 28-character upper bound of the same member.
            case: "the longest name in another Region, withholding the acknowledgement",
            region: "eu-west-2",
            domain: "abcdefghij-klmnopqrst-uvwxyz",
            action: "failover",
            allow_data_loss: Some(false),
            peer_account: None,
        },
        Row {
            case: "a digit-carrying name in a third Region, a failover that allows data loss",
            region: "ap-southeast-1",
            domain: "osr2failover3",
            action: "failover",
            allow_data_loss: Some(true),
            peer_account: None,
        },
        Row {
            case: "a failover naming a peer in another account",
            region: "us-west-2",
            domain: "osr-cross-account-peer",
            action: "failover",
            allow_data_loss: Some(false),
            peer_account: Some("999999999999"),
        },
        Row {
            case: "a switchover, which carries no acknowledgement at all",
            region: "ca-central-1",
            domain: "osr-switchover-target",
            action: "switchover",
            allow_data_loss: None,
            peer_account: None,
        },
    ]
}

/// RULE: the domain a promotion's path names is resolved before any precondition its body
/// carries, so a name this account holds no domain under is answered in the missing-resource
/// class — never as a refused request input — whatever else the request asks for.
#[tokio::test]
async fn a_promotion_resolves_its_domain_before_any_body_precondition() {
    let emulator = Emulator::new();
    for row in rows() {
        let expected_arn = domain_arn(row.region, row.domain);
        let peer = match row.peer_account {
            Some(account) => arn_in_account(&domain_arn(row.region, "osr-peer"), account),
            None => domain_arn(row.region, "osr-peer"),
        };
        let mut body = json!({ "PeerDomainArn": peer });
        if let Some(allowed) = row.allow_data_loss {
            body["AllowDataLoss"] = json!(allowed);
        }

        let refused = promotion(&emulator, row.region, row.domain, row.action, body).await;
        refused_with(
            &refused,
            row.case,
            RECORDED_NOT_FOUND_STATUS,
            NOT_FOUND,
            &not_found_message(&expected_arn),
        );

        // The refused promotion established nothing: the read of the same arrangement reports
        // the same miss, in the same class and with the same subject.
        let read = describe_replication(&emulator, row.region, row.domain).await;
        refused_with(
            &read,
            &format!("{} — DescribeDomainReplication after it", row.case),
            RECORDED_NOT_FOUND_STATUS,
            NOT_FOUND,
            &not_found_message(&expected_arn),
        );
    }
}

/// RULE: once the domain resolves, the promotion's own body preconditions are what decide the
/// call — the data-loss acknowledgement a failover requires first, then the arrangement the
/// domain holds — each in the refused-input class, and a refused promotion leaves the
/// arrangement as it found it.
#[tokio::test]
async fn a_resolved_domain_still_meets_the_promotions_own_preconditions() {
    let emulator = Emulator::new();
    let domain = "resolved-promotion-target";
    let arn = given_domain(&emulator, domain).await;
    let absent_peer = domain_arn(super::domain_lifecycle::REGION, "never-created-domain");

    // (case, the promotion, whether the body acknowledges data loss, the peer named, the
    // message the refusal carries)
    let rows: [(&str, &str, Option<bool>, &str, String); 4] = [
        (
            "a failover withholding the acknowledgement",
            "failover",
            Some(false),
            arn.as_str(),
            DATA_LOSS_MESSAGE.to_string(),
        ),
        (
            "a failover withholding it while naming a peer nobody created",
            "failover",
            Some(false),
            absent_peer.as_str(),
            DATA_LOSS_MESSAGE.to_string(),
        ),
        (
            "a failover that acknowledges it, on a domain replicating with nobody",
            "failover",
            Some(true),
            arn.as_str(),
            not_replicating_message(&arn),
        ),
        (
            "a switchover on a domain replicating with nobody",
            "switchover",
            None,
            arn.as_str(),
            not_replicating_message(&arn),
        ),
    ];
    for (case, action, allow_data_loss, peer, message) in rows {
        let mut body = json!({ "PeerDomainArn": peer });
        if let Some(allowed) = allow_data_loss {
            body["AllowDataLoss"] = json!(allowed);
        }
        let refused = promotion(
            &emulator,
            super::domain_lifecycle::REGION,
            domain,
            action,
            body,
        )
        .await;
        refused_with(&refused, case, VALIDATION_STATUS, VALIDATION, &message);
    }

    // Nothing moved: the domain is still there and still replicating with nobody.
    let read = describe_replication(&emulator, super::domain_lifecycle::REGION, domain).await;
    assert_eq!(
        read.status, 200,
        "case DescribeDomainReplication({domain}) after the refusals: expected 200, got {} \
         with {:?}",
        read.status, read.body
    );
    let peers = read.body["Peers"].as_array().cloned().unwrap_or_default();
    assert!(
        peers.is_empty(),
        "case DescribeDomainReplication({domain}) after the refusals: expected no peer, got \
         {peers:?}"
    );
}
