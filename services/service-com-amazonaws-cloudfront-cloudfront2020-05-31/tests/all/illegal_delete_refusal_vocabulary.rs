// SPDX-License-Identifier: CC0-1.0

//! The two conditions this service refuses under the ONE `IllegalDelete` code read DIFFERENTLY,
//! end to end over HTTP.
//!
//! The rule under test: a refusal's message is the service's own fixed text for the CONDITION it
//! states about the resource kind it states it about, so two conditions that share one error code
//! are served DIFFERENT sentences, and neither is served the model's documentation of the shape
//! ("Deletion is not allowed for this entity.",
//! `smithy_query(query="shape",shape="IllegalDelete")`), which documents the condition for every
//! kind. That difference is the whole of what a caller holding a 400 `IllegalDelete` can branch
//! on: the sentence of a resource whose create is still propagating is the retryable one, and the
//! sentence of a resource AWS publishes is not.
//!
//! What this adds to its siblings, which is all it asserts: [`crate::vpc_origin_delete`] and
//! [`crate::vpc_origin_delete_retry_contract`] pin the still-propagating sentence and the retry
//! that lands once the clock has settled the deployment, and
//! [`crate::managed_cache_policy_catalog`] and [`crate::managed_cache_policy_delete_gate`] pin the
//! published-policy sentence over the versions and attachments a request can state — no suite
//! reads the two conditions TOGETHER, so nothing here holds them apart. The published half is
//! read over every entry of the published catalogue rather than one identifier, so the sentence is
//! asserted over the whole class.
//!
//! The codes and sentences are LITERALS here rather than the crate's own constants, so a reworded
//! refusal fails this suite; the identifiers of the published policies come from the catalogue the
//! service serves them from. The harness is reused rather than copied: the router and request
//! helpers are [`crate::distribution_lifecycle`]'s, the create is
//! [`crate::vpc_origin_lifecycle`]'s, and the cache policy read and delete are
//! [`crate::cache_policy_lifecycle`]'s and [`crate::distributions_by_cache_policy_id`]'s.

use service_com_amazonaws_cloudfront_cloudfront2020_05_31::state::MANAGED_CACHE_POLICIES;

use crate::cache_policy_lifecycle::get_policy;
use crate::distribution_lifecycle::{call, emulator, Answer, API_VERSION};
use crate::distributions_by_cache_policy_id::delete_policy;
use crate::vpc_origin_lifecycle::{create_vpc_origin, load_balancer_arn};

/// The one error code both conditions are refused under.
const ILLEGAL_DELETE: &str = "IllegalDelete";

/// `VpcOrigin$Status` while the endpoint is still being deployed to the edge locations — the
/// condition the first sentence states.
const DEPLOYING: &str = "Deploying";

/// The sentence the still-propagating condition is served.
const PROPAGATING_SENTENCE: &str =
    "The request failed because delete is not allowed for this vpc origin";

/// The sentence the published-resource condition is served — the same code, another condition.
const PUBLISHED_SENTENCE: &str = "The request failed because delete is not allowed for this policy.";

/// How the model DOCUMENTS the shared shape: one sentence for every kind sharing the code, which
/// is not what either condition is served.
const MODEL_DOCUMENTATION: &str = "Deletion is not allowed for this entity.";

/// Assert `answer` is a 400 `IllegalDelete` and report the whole sentence it carried.
fn illegal_delete_sentence(answer: &Answer, case: &str) -> String {
    assert_eq!(
        answer.status, 400,
        "case {case}: expected HTTP 400, got {} with {}",
        answer.status, answer.raw
    );
    assert_eq!(
        answer.error_code(),
        ILLEGAL_DELETE,
        "case {case}: expected {ILLEGAL_DELETE}, got {:?} ({})",
        answer.error_code(),
        answer.raw
    );
    answer
        .root()
        .find_text("Message")
        .unwrap_or_default()
        .to_string()
}

/// Assert `sentence` is `expected`, is not the model's documentation of the shape, and carries
/// none of the values `forbidden` names — the sentence states its condition and nothing else.
///
/// A value of three characters or fewer is no evidence either way (it can occur inside ordinary
/// words of the sentence), so it is passed over rather than asserted on.
fn assert_states_the_condition_alone(
    sentence: &str,
    case: &str,
    expected: &str,
    forbidden: &[(&str, &str)],
) {
    assert_eq!(
        sentence, expected,
        "case {case}: expected message {expected:?}, got {sentence:?}"
    );
    assert_ne!(
        sentence, MODEL_DOCUMENTATION,
        "case {case}: the sentence the model documents for the shape is not what a condition is \
         served, got {sentence:?}"
    );
    for (what, value) in forbidden {
        if value.len() <= 3 {
            continue;
        }
        assert!(
            !sentence.contains(value),
            "case {case}: the refusal must interpolate nothing, but its message {sentence:?} \
             carries {what} {value:?}"
        );
    }
}

/// The two conditions sharing the `IllegalDelete` code are served different fixed sentences, so
/// the sentence identifies the condition the caller is holding.
#[tokio::test]
async fn the_two_illegal_delete_conditions_are_served_different_sentences() {
    let router = emulator();

    // Condition one: a VPC origin whose create is still propagating to the edge locations. The
    // caller holds the current version token and acts straight after the create, so the only
    // thing that can refuse the delete is the resource's own state.
    let case = "a VPC origin whose create is still propagating";
    let endpoint_name = "catalogue-alb";
    let endpoint_arn = load_balancer_arn("catalogue");
    let created = create_vpc_origin(
        &router,
        &format!(
            "<CreateVpcOriginRequest xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
             <VpcOriginEndpointConfig><Name>{endpoint_name}</Name><Arn>{endpoint_arn}</Arn>\
             <HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
             <OriginProtocolPolicy>https-only</OriginProtocolPolicy>\
             </VpcOriginEndpointConfig></CreateVpcOriginRequest>"
        ),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "case {case}: expected HTTP 202 from the create, got {} with {}",
        created.status, created.raw
    );
    assert_eq!(
        created.root().find_text("Status").unwrap_or_default(),
        DEPLOYING,
        "case {case}: expected a created VPC origin to report {DEPLOYING}, got {}",
        created.raw
    );
    let id = created
        .root()
        .find_text("Id")
        .unwrap_or_default()
        .to_string();
    let etag = created.header("etag").to_string();
    assert!(
        !id.is_empty() && !etag.is_empty(),
        "case {case}: expected a minted id and a version token from the create, got {}",
        created.raw
    );

    let refused = call(
        &router,
        "DELETE",
        &format!("/{API_VERSION}/vpc-origin/{id}"),
        None,
        Some(&etag),
    )
    .await;
    let propagating = illegal_delete_sentence(&refused, case);
    assert_states_the_condition_alone(
        &propagating,
        case,
        PROPAGATING_SENTENCE,
        &[
            ("the VPC origin id", id.as_str()),
            ("the endpoint ARN", endpoint_arn.as_str()),
            ("the endpoint name", endpoint_name),
            ("the version token", etag.as_str()),
            ("the status word", DEPLOYING),
        ],
    );

    // Condition two: a cache policy AWS published — read over EVERY entry of the catalogue this
    // service serves them from, so the sentence is asserted over the whole class rather than one
    // identifier. A policy AWS publishes is there to begin with, so the refusal is about what the
    // request asked for and not about a resource that is missing.
    for policy in MANAGED_CACHE_POLICIES {
        let case = policy.name;
        let read = get_policy(&router, policy.id).await;
        assert_eq!(
            read.status, 200,
            "case {case}: expected the published policy to read back, got {} with {}",
            read.status, read.raw
        );
        let policy_etag = read.header("etag").to_string();
        assert!(
            !policy_etag.is_empty(),
            "case {case}: expected a version token from the read, got {}",
            read.raw
        );

        let refused = delete_policy(&router, policy.id, Some(&policy_etag)).await;
        let published = illegal_delete_sentence(&refused, case);
        assert_states_the_condition_alone(
            &published,
            case,
            PUBLISHED_SENTENCE,
            &[
                ("the policy id", policy.id),
                ("the policy name", policy.name),
                ("the version token", policy_etag.as_str()),
            ],
        );

        // The two conditions share the code, so the SENTENCE is all that tells them apart.
        assert_ne!(
            published, propagating,
            "case {case}: a published resource and a still-propagating one must not read alike \
             under {ILLEGAL_DELETE}, both read {published:?}"
        );
    }
}
