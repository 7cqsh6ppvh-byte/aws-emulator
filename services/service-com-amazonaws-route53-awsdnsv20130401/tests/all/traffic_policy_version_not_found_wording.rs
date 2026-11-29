// SPDX-License-Identifier: CC0-1.0

//! The TEXT of the Route 53 traffic-policy refusal for a `Version` a policy the account
//! DOES hold does not hold, end to end over the router.
//!
//! The rule under test: `NoSuchTrafficPolicy` is ONE error class whose body is decided by
//! WHICH half of the `(Id, Version)` pair named nothing — a request naming an `Id` the
//! account holds a traffic policy RECORD under, at a `Version` that record does not hold,
//! is HTTP 404 with `Error/Type` `Sender`, `Error/Code` `NoSuchTrafficPolicy` and the
//! FIXED sentence [`NO_SUCH_POLICY_VERSION_MESSAGE`], identical on every operation that
//! addresses both halves of the pair, while an `Id` no record is held under is reported by
//! that error's identity alone.
//!
//! The error shape's documentation states the RULE the refusal reports ("No traffic policy
//! exists with the specified ID", smithy_query(query="shape",shape="NoSuchTrafficPolicy"))
//! rather than a sentence, and its `message` member is optional, so which body each
//! condition answers with is recorded behaviour. The sibling suite
//! `traffic_policy_not_found_envelope` pins the SHAPE of both bodies; this one pins the
//! WORDING of the version half: that the sentence is wholly fixed text, with no variable
//! part, however the version came to be absent.
//!
//! The rule is about the CONDITION rather than about any one request, so it is asserted
//! over a table spanning every way a held policy's version can be one the account does not
//! hold — a version the policy never reached, one far past the versions it holds, the
//! published maximum version, a version a delete removed from a policy that still holds
//! another, and the only version of a policy whose record outlived it — crossed with every
//! implemented operation that addresses `(Id, Version)`, and with the policy's height (one
//! version and three). Each row also asserts the sentence carries NO part of the request:
//! neither the policy id, nor the version, nor the policy's name.
//!
//! The harness (`router`, `call`, `Reply`), the request builders and the two body checks
//! come from the suites that own them, so these tests drive the service through the same
//! router a socket-served request goes through.

use std::collections::BTreeSet;

use smithy_server_runtime::MultiServiceRouter;

use crate::hosted_zone_records::{create_zone_ok, router};
use crate::refusal_message_rules::message_of;
use crate::traffic_policies::{document_with_start_endpoint, get_policy};
use crate::traffic_policy_deletion::delete_policy;
use crate::traffic_policy_not_found_envelope::{
    assert_no_such_traffic_policy, assert_no_such_traffic_policy_version, policy_id,
    PolicyOperation, NO_SUCH_POLICY_VERSION_MESSAGE, POLICY_OPERATIONS, UNMINTED_IDS,
};
use crate::traffic_policy_versions::create_version;

/// The published maximum of `TrafficPolicyVersion`, which is `range 1..1000`
/// (smithy_query(query="shape",shape="TrafficPolicyVersion")).
const VERSION_MAX: &str = "1000";

/// One `(Id, Version)` whose policy RECORD the account holds and whose VERSION it does
/// not, with the policy's `Name` so the refusal can be checked for echoing it.
struct MissingVersion {
    case: String,
    name: String,
    id: String,
    version: String,
    /// Whether `GetTrafficPolicy` still ANSWERS for this version: the documentation keeps
    /// that one read answering for a version a delete flagged ("Route 53 never fully
    /// deletes the traffic policy … you can get information about the policy … by running
    /// GetTrafficPolicy"), so for a deleted version it is a served read rather than a
    /// refusal, and the rule is asserted over the other operations.
    get_still_serves: bool,
}

/// Create a policy of `versions` versions and return the `Id` it was minted under.
async fn policy_of_height(router: &MultiServiceRouter, name: &str, versions: u32) -> String {
    let id = policy_id(router, name).await;
    for further in 2..=versions {
        let added = create_version(
            router,
            &id,
            &document_with_start_endpoint("A", "192.0.2.4"),
            None,
        )
        .await;
        assert_eq!(
            added.status, 201,
            "version {further} of {name:?} must be created, got {} with body {}",
            added.status, added.body
        );
    }
    id
}

/// Every way a policy the account holds can be addressed at a version it does not hold.
async fn missing_versions(router: &MultiServiceRouter) -> Vec<MissingVersion> {
    let mut rows = Vec::new();

    // A policy holding its first version only: the versions asked about differ along how
    // far past the one it holds they are, up to the published maximum.
    let one_name = "version-wording-one";
    let one = policy_of_height(router, one_name, 1).await;
    for (case, version) in [
        ("the version after the only one it holds", "2"),
        ("a version far past the only one it holds", "101"),
        ("the published maximum version", VERSION_MAX),
    ] {
        rows.push(MissingVersion {
            case: format!("a one-version policy at {case}"),
            name: one_name.to_string(),
            id: one.clone(),
            version: version.to_string(),
            get_still_serves: false,
        });
    }

    // The same, of a TALLER policy, so the wording cannot depend on how many versions the
    // record holds.
    let three_name = "version-wording-three";
    let three = policy_of_height(router, three_name, 3).await;
    for (case, version) in [
        ("the version after the highest of its three", "4"),
        ("the published maximum version", VERSION_MAX),
    ] {
        rows.push(MissingVersion {
            case: format!("a three-version policy at {case}"),
            name: three_name.to_string(),
            id: three.clone(),
            version: version.to_string(),
            get_still_serves: false,
        });
    }

    // A version that DID exist until a delete removed it, with another version of the same
    // policy left behind: the record still resolves, so the VERSION is the missing half.
    let partly_name = "version-wording-partly-deleted";
    let partly = policy_of_height(router, partly_name, 2).await;
    let gone = delete_policy(router, &partly, "2").await;
    assert_eq!(
        gone.status, 200,
        "the second version must delete, got {} with body {}",
        gone.status, gone.body
    );
    rows.push(MissingVersion {
        case: "a version a delete removed from a policy still holding another".to_string(),
        name: partly_name.to_string(),
        id: partly.clone(),
        version: "2".to_string(),
        get_still_serves: true,
    });

    // A policy whose every version a delete removed: the RECORD outlives them, so an
    // operation addressed at the version it no longer holds is still the version half.
    let emptied_name = "version-wording-emptied";
    let emptied = policy_of_height(router, emptied_name, 1).await;
    let gone = delete_policy(router, &emptied, "1").await;
    assert_eq!(
        gone.status, 200,
        "the only version must delete, got {} with body {}",
        gone.status, gone.body
    );
    rows.push(MissingVersion {
        case: "the only version a delete removed, the record surviving it".to_string(),
        name: emptied_name.to_string(),
        id: emptied,
        version: "1".to_string(),
        get_still_serves: true,
    });

    rows
}

/// The operations that address both halves of `(Id, Version)`, which are the ones this rule
/// is about.
fn versioned_operations() -> Vec<PolicyOperation> {
    POLICY_OPERATIONS
        .iter()
        .copied()
        .filter(|operation| operation.addresses_version())
        .collect()
}

/// The `<Error>…</Error>` element of a refusal body, which is what the refusal SAYS — as
/// against the envelope's `RequestId`, which identifies the request rather than the answer.
fn error_element<'body>(body: &'body str, case: &str) -> &'body str {
    let start = body
        .find("<Error>")
        .unwrap_or_else(|| panic!("case {case:?}: the refusal must carry an Error; body {body}"));
    let end = body
        .find("</Error>")
        .unwrap_or_else(|| panic!("case {case:?}: the Error element must close; body {body}"));
    &body[start..end]
}

#[tokio::test]
async fn a_version_a_held_policy_does_not_hold_is_refused_with_one_fixed_sentence() {
    let router = router();
    let zone = create_zone_ok(&router, "example.com", "policy-version-wording").await;
    let rows = missing_versions(&router).await;
    let operations = versioned_operations();

    // Every refusal's message, collected: the rule says there is exactly ONE sentence over
    // the whole table, so the set this ends up holding has to hold just it.
    let mut worded = BTreeSet::new();

    for row in &rows {
        for operation in &operations {
            let case = format!("{operation:?} on {}", row.case);
            let reply = operation.send(&router, &zone, &row.id, &row.version).await;

            if row.get_still_serves && *operation == PolicyOperation::GetTrafficPolicy {
                // The one read that still answers for a flagged version: asserted here so
                // a build that refused it — and so worded this row by accident — fails.
                assert_eq!(
                    reply.status, 200,
                    "case {case:?}: the retained record must still read, got {} with body {}",
                    reply.status, reply.body
                );
                assert_eq!(
                    reply.first("TrafficPolicy/Version"),
                    Some(row.version.as_str()),
                    "case {case:?}: the read must report the version asked for, got {:?}; \
                     body {}",
                    reply.first("TrafficPolicy/Version"),
                    reply.body
                );
                continue;
            }

            assert_no_such_traffic_policy_version(&reply, &case);

            // Wholly FIXED text: nothing of the request reaches it, so none of the three
            // things the request named can appear in it.
            let message = message_of(&reply, &case);
            for (part, named) in [
                ("the policy id", row.id.as_str()),
                ("the version", row.version.as_str()),
                ("the policy name", row.name.as_str()),
            ] {
                assert!(
                    !message.contains(named),
                    "case {case:?}: the fixed sentence must not carry {part} ({named:?}), \
                     got {message:?}"
                );
            }
            worded.insert(message);
        }
    }

    assert_eq!(
        worded,
        BTreeSet::from([NO_SUCH_POLICY_VERSION_MESSAGE.to_string()]),
        "every operation and every way a version goes missing must word the refusal with \
         the one sentence {NO_SUCH_POLICY_VERSION_MESSAGE:?}, got {worded:?}"
    );

    // The OTHER half of the pair, asked side by side: the same versions under ids the
    // account holds no policy record under are reported by the error's identity alone, so
    // what decides the body is the missing half and not the version number.
    for row in &rows {
        for (id_case, unminted) in UNMINTED_IDS {
            for operation in &operations {
                let case = format!(
                    "{operation:?} on {id_case} at version {} (beside {})",
                    row.version, row.case
                );
                let reply = operation
                    .send(&router, &zone, unminted, &row.version)
                    .await;
                assert_no_such_traffic_policy(&reply, &case);
            }
        }
    }
}

#[tokio::test]
async fn a_refused_version_leaves_the_policy_as_it_was_and_repeats_the_same_refusal() {
    // A refusal changes nothing, so asking twice answers the same body both times and the
    // versions the policy DOES hold still read back afterwards.
    let router = router();
    let zone = create_zone_ok(&router, "example.com", "policy-version-wording-repeat").await;
    let name = "version-wording-repeated";
    let held = policy_of_height(&router, name, 3).await;
    let operations = versioned_operations();

    for version in ["4", VERSION_MAX] {
        for operation in &operations {
            let case = format!("{operation:?} on a three-version policy at version {version}");
            let first = operation.send(&router, &zone, &held, version).await;
            assert_no_such_traffic_policy_version(&first, &case);
            let again = operation.send(&router, &zone, &held, version).await;
            assert_no_such_traffic_policy_version(&again, &case);
            // The `Error` element alone: the envelope also carries a `RequestId`, which
            // identifies the REQUEST and so differs between two of them by design.
            assert_eq!(
                error_element(&first.body, &case),
                error_element(&again.body, &case),
                "case {case:?}: a refusal changes nothing, so the repeat must answer the \
                 same Error; first {}, again {}",
                first.body,
                again.body
            );
        }
    }

    for version in ["1", "2", "3"] {
        let read = get_policy(&router, &held, version).await;
        assert_eq!(
            read.status, 200,
            "version {version} must still read back after the refusals, got {} with body {}",
            read.status, read.body
        );
        assert_eq!(
            read.first("TrafficPolicy/Name"),
            Some(name),
            "version {version} must still carry the name it was created with, got {:?}; \
             body {}",
            read.first("TrafficPolicy/Name"),
            read.body
        );
    }
}
