// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal wins when a SCRAM batch names both a cluster this endpoint holds
//! none of and a `SecretArnList` entry it will not act on, driven end to end over
//! the same `MultiServiceRouter` the emulator serves from (the shared
//! `kafka_harness`).
//!
//! RULE under test, for `BatchAssociateScramSecret` (POST
//! `/v1/clusters/{ClusterArn}/scram-secrets`, `ClusterArn` an `@httpLabel`,
//! `SecretArnList` a body member, both `@required`, binding BadRequestException
//! 400 and NotFoundException 404): a decision that is a function of the REQUEST
//! alone is taken before anything the request names is resolved, and a decision
//! about a resource the request REFERENCES is taken after the resource it
//! addresses. So
//!
//! * an entry that is no ARN at all references no resource of any service, so the
//!   batch is refused 400 `BadRequestException` with the service's fixed secret-ARN
//!   sentence, naming `secretArnList`, whether or not this endpoint holds the
//!   cluster the batch addresses; while
//! * a batch whose entries are all ARNs — readable as secret references or naming
//!   some other resource — against a cluster this endpoint holds no record of is
//!   answered as that absence: 404 `NotFoundException` naming `clusterArn`, with
//!   the service's one fixed not-found sentence; and
//! * once that cluster resolves, an entry that is an ARN of no Secrets Manager
//!   secret is refused with the same fixed secret-ARN sentence, so the two kinds of
//!   unreadable entry are told the same thing — only the point at which it is
//!   decided differs.
//!
//! The rows differ along what the rule generalises over: what makes the entry
//! unreadable (free text, an empty entry, a secret NAME rather than an ARN, a
//! truncated ARN, a non-ASCII value, another service's ARN, one of this service's
//! own, a Secrets Manager ARN naming no secret), where it sits in the list, and
//! how the path cluster resolves to nothing (never created, deleted, another
//! region's).
//!
//! The controls pin the other sides: the same lists against a cluster this
//! endpoint DOES hold are refused about the list, and a batch that is wrong in
//! nothing is served.

use serde_json::{json, Value};

use service_com_amazonaws_kafka_kafka::state::{
    RESOURCE_NOT_FOUND_MESSAGE, SECRET_ARN_INVALID_MESSAGE,
};

use crate::kafka_harness::{
    pct, poll_until_active, ClusterRequest, Emulator, Reply, ACCOUNT, REGION,
};

/// The wire name of the member the batch carries its secret references in.
const SECRET_ARN_LIST: &str = "secretArnList";

/// The wire name of the member it carries its cluster in.
const CLUSTER_ARN: &str = "clusterArn";

/// A Secrets Manager secret ARN of the form `SecretArnList` carries, so a row can
/// place an unreadable entry beside a usable one.
fn secret_arn(name: &str) -> String {
    format!("arn:aws:secretsmanager:{REGION}:{ACCOUNT}:secret:AmazonMSK_{name}")
}

/// A well-formed cluster ARN of this account and region, with an identifier
/// segment of the form this service mints, that names no cluster.
fn never_created(name: &str) -> String {
    format!("arn:aws:kafka:{REGION}:{ACCOUNT}:cluster/{name}/00000000-0000-4000-8000-000000000000-1")
}

/// Every way a `SecretArnList` entry can be no ARN at all: there is no resource
/// for it to reference, whatever its text.
fn entries_that_are_no_arn() -> Vec<(&'static str, String)> {
    vec![
        ("free text", "not-a-secrets-manager-arn".to_string()),
        ("an empty entry", String::new()),
        // The secret's NAME rather than its ARN, which is the mistake a caller
        // actually makes.
        ("a secret name", "AmazonMSK_orders-1a2b3c".to_string()),
        ("a truncated ARN", "arn:aws:secretsmanager".to_string()),
        ("a non-ASCII value", "ニセのシークレット".to_string()),
    ]
}

/// Every way an entry can BE an ARN and still reference no Secrets Manager
/// secret: another service's resource, this service's own, and a Secrets Manager
/// ARN naming no secret.
fn entries_that_are_arns_of_no_secret() -> Vec<(&'static str, String)> {
    vec![
        ("another service's ARN", "arn:aws:s3:::a-bucket/a-key".to_string()),
        (
            "this service's own ARN",
            never_created("scram-order-not-a-secret"),
        ),
        (
            "a secret ARN naming no secret",
            format!("arn:aws:secretsmanager:{REGION}:{ACCOUNT}:secret:"),
        ),
    ]
}

/// The batch the rows submit: `entry` alone, first of two and last of two, so the
/// position of the unreadable entry is part of the table.
fn positions(entry: &str) -> Vec<(&'static str, Vec<String>)> {
    let usable = secret_arn("orders-1a2b3c");
    vec![
        ("alone", vec![entry.to_string()]),
        ("first of two", vec![entry.to_string(), usable.clone()]),
        ("last of two", vec![usable, entry.to_string()]),
    ]
}

/// `BatchAssociateScramSecret` against `cluster` with `secrets`.
async fn associate(emulator: &Emulator, cluster: &str, secrets: &[String]) -> Reply {
    emulator
        .call(
            "POST",
            &format!("/v1/clusters/{}/scram-secrets", pct(cluster)),
            Some(json!({ "secretArnList": secrets })),
        )
        .await
}

/// Assert `reply` is the 400 refusal of the secret list: the service's fixed
/// sentence as the WHOLE message, naming `secretArnList`, with nothing of the
/// request echoed back.
fn assert_secret_arn_invalid(reply: &Reply, case: &str) {
    assert_eq!(
        (reply.status, reply.error_code()),
        (400, "BadRequestException"),
        "case {case}: expected 400 BadRequestException, got {} {}",
        reply.status,
        reply.body
    );
    assert_eq!(
        reply.error_message(),
        SECRET_ARN_INVALID_MESSAGE,
        "case {case}: expected the service's fixed secret-ARN sentence, got {:?}",
        reply.error_message()
    );
    assert_eq!(
        reply.at("/invalidParameter").as_str(),
        Some(SECRET_ARN_LIST),
        "case {case}: expected the refusal to name {SECRET_ARN_LIST}, got {}",
        reply.body
    );
}

/// Assert `reply` is the cluster's own 404: the service's one fixed not-found
/// sentence, naming `clusterArn`.
fn assert_cluster_not_found(reply: &Reply, case: &str) {
    assert_eq!(
        (reply.status, reply.error_code()),
        (404, "NotFoundException"),
        "case {case}: expected 404 NotFoundException, got {} {}",
        reply.status,
        reply.body
    );
    assert_eq!(
        reply.error_message(),
        RESOURCE_NOT_FOUND_MESSAGE,
        "case {case}: expected the service's fixed not-found sentence, got {:?}",
        reply.error_message()
    );
    assert_eq!(
        reply.at("/invalidParameter").as_str(),
        Some(CLUSTER_ARN),
        "case {case}: expected the refusal to name {CLUSTER_ARN}, got {}",
        reply.body
    );
}

/// RULE: an entry that is no ARN at all is a fault of the REQUEST, so it is
/// refused before the cluster the batch addresses is resolved — the same 400,
/// whether or not this endpoint holds that cluster — while an entry that IS an ARN
/// of no secret is decided after it, so the absent cluster answers that batch and
/// the live one refuses it about the entry. Both kinds of entry are told the same
/// fixed sentence.
#[tokio::test]
async fn an_entry_that_is_no_arn_is_refused_before_the_addressed_cluster_is_resolved() {
    let emulator = Emulator::new();

    // The cluster every "resolves" half runs against: live and SASL/SCRAM
    // enabled, so those requests reach their secret list.
    let live = emulator
        .create_ok(&ClusterRequest {
            sasl_scram: Some(true),
            ..ClusterRequest::named("scram-order-live")
        })
        .await;
    // A second cluster this suite DELETES, and one of another region's endpoint:
    // two more ways a well-formed path reference resolves to nothing here.
    let doomed = emulator
        .create_ok(&ClusterRequest::named("scram-order-deleted"))
        .await;
    let elsewhere = emulator
        .create_ok_in("eu-central-1", &ClusterRequest::named("scram-order-elsewhere"))
        .await;
    let live_version = poll_until_active(&emulator, &live, "scram-order-live").await;
    assert!(
        !live_version.is_empty(),
        "expected the live cluster to report a version once ACTIVE"
    );
    poll_until_active(&emulator, &doomed, "scram-order-deleted").await;
    let deleted = emulator
        .call("DELETE", &format!("/v1/clusters/{}", pct(&doomed)), None)
        .await;
    assert_eq!(
        deleted.status, 200,
        "expected DeleteCluster to be accepted, got {} {}",
        deleted.status, deleted.body
    );

    let never = never_created("scram-order-ghost");
    let unresolvable: [(&str, &str); 3] = [
        ("never-created", never.as_str()),
        ("deleted", doomed.as_str()),
        ("another-region", elsewhere.as_str()),
    ];

    // The two kinds of unreadable entry, each judged by the decision it needs: an
    // entry that is no ARN at all needs nothing but the request, an entry that is
    // an ARN of no secret references a resource.
    for (entry_case, entry) in entries_that_are_no_arn() {
        for (position_case, batch) in positions(&entry) {
            // Against every cluster this endpoint resolves nothing for: the entry
            // is still what the batch is refused about, since nothing about the
            // cluster was needed to decide it.
            for (cluster_case, cluster) in unresolvable {
                let case = format!("{entry_case} {position_case} against a {cluster_case} cluster");
                let reply = associate(&emulator, cluster, &batch).await;
                assert_secret_arn_invalid(&reply, &case);
                assert!(
                    !reply.error_message().contains(cluster),
                    "case {case}: the sentence is fixed, so {cluster:?} must not reach it, got \
                     {:?}",
                    reply.error_message()
                );
            }
            // And against the cluster that IS there: the same answer, which is
            // what makes the refusal the entry's own rather than the cluster's.
            let case = format!("{entry_case} {position_case} against a live cluster");
            let reply = associate(&emulator, &live, &batch).await;
            assert_secret_arn_invalid(&reply, &case);
        }
    }

    for (entry_case, entry) in entries_that_are_arns_of_no_secret() {
        for (position_case, batch) in positions(&entry) {
            // The entry references a resource, so the cluster the batch addresses
            // is what answers while that cluster resolves to nothing.
            for (cluster_case, cluster) in unresolvable {
                let case = format!("{entry_case} {position_case} against a {cluster_case} cluster");
                let reply = associate(&emulator, cluster, &batch).await;
                assert_cluster_not_found(&reply, &case);
                for leaked in [cluster, REGION, ACCOUNT] {
                    assert!(
                        !reply.error_message().contains(leaked),
                        "case {case}: the sentence is fixed, so {leaked:?} must not reach it, got \
                         {:?}",
                        reply.error_message()
                    );
                }
            }
            // Once the cluster resolves, the entry is what the batch is refused
            // about — in the same fixed sentence the other kind earns.
            let case = format!("{entry_case} {position_case} against a live cluster");
            let reply = associate(&emulator, &live, &batch).await;
            assert_secret_arn_invalid(&reply, &case);
        }
    }

    // The other side of the rule: once every entry is readable, the cluster the
    // batch addresses is what answers — the absence, in the service's own fixed
    // sentence, with nothing of the request in it.
    let readable = [secret_arn("orders-1a2b3c")];
    for (cluster_case, cluster) in unresolvable {
        let case = format!("a readable batch against a {cluster_case} cluster");
        let reply = associate(&emulator, cluster, &readable).await;
        assert_cluster_not_found(&reply, &case);
        for leaked in [cluster, REGION, ACCOUNT] {
            assert!(
                !reply.error_message().contains(leaked),
                "case {case}: the sentence is fixed, so {leaked:?} must not reach it, got {:?}",
                reply.error_message()
            );
        }
    }

    // None of it associated anything, and a batch that is wrong in nothing is
    // served on the same cluster: the refusals above are about what each row
    // carried.
    let listed = emulator
        .call(
            "GET",
            &format!("/v1/clusters/{}/scram-secrets", pct(&live)),
            None,
        )
        .await;
    assert_eq!(
        listed.at("/secretArnList").as_array().map(Vec::len),
        Some(0),
        "a refused batch must associate nothing, got {}",
        listed.body
    );
    let accepted = associate(&emulator, &live, &[secret_arn("orders-1a2b3c")]).await;
    assert_eq!(
        accepted.status, 200,
        "expected a well-formed batch to be accepted, got {} {}",
        accepted.status, accepted.body
    );
    assert_eq!(
        accepted.at("/clusterArn").as_str(),
        Some(live.as_str()),
        "expected the accepted batch to answer for the stored cluster, got {}",
        accepted.body
    );
    let after = emulator
        .call(
            "GET",
            &format!("/v1/clusters/{}/scram-secrets", pct(&live)),
            None,
        )
        .await;
    assert_eq!(
        after.at("/secretArnList"),
        &json!([secret_arn("orders-1a2b3c")]),
        "expected the accepted batch to be readable back, got {}",
        after.body
    );
}

/// RULE, for the DISASSOCIATION: it runs no syntax pass of its own — an entry
/// that is no ARN names no association of the cluster for the same reason a
/// never-associated one does — so its single contract answers both, and the
/// cluster it acts on is still resolved first.
#[tokio::test]
async fn the_disassociation_answers_its_cluster_before_either_kind_of_entry() {
    let emulator = Emulator::new();
    let live = emulator
        .create_ok(&ClusterRequest {
            sasl_scram: Some(true),
            ..ClusterRequest::named("scram-order-disassociate")
        })
        .await;
    poll_until_active(&emulator, &live, "scram-order-disassociate").await;
    let never = never_created("scram-order-disassociate-ghost");

    let mut entries = entries_that_are_no_arn();
    entries.extend(entries_that_are_arns_of_no_secret());

    for (entry_case, entry) in entries {
        let batch = vec![entry.clone()];
        let reply = emulator
            .call(
                "PATCH",
                &format!("/v1/clusters/{}/scram-secrets", pct(&never)),
                Some(json!({ "secretArnList": batch })),
            )
            .await;
        assert_cluster_not_found(&reply, &format!("{entry_case} against an absent cluster"));

        let reply = emulator
            .call(
                "PATCH",
                &format!("/v1/clusters/{}/scram-secrets", pct(&live)),
                Some(json!({ "secretArnList": batch })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {entry_case} against a live cluster: expected the per-item outcomes to be \
             served, got {} {}",
            reply.status, reply.body
        );
        let unprocessed: Vec<Value> = reply
            .at("/unprocessedScramSecrets")
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            unprocessed.len(),
            1,
            "case {entry_case} against a live cluster: expected the entry to be reported per \
             item, got {}",
            reply.body
        );
    }
}
