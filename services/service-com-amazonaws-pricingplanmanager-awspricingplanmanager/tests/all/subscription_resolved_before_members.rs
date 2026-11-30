// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal a mutation ADDRESSED AT a subscription takes when the subscription it names
//! is not there and the request's own members are faulty too, driven end to end over the same
//! `MultiServiceRouter` the emulator serves from.
//!
//! RULE under test: a call addressed at a subscription resolves THAT subscription before it
//! weighs any member of the request body, so a well-formed `arn` this account holds no
//! subscription under is answered with the modelled `ResourceNotFoundException` (HTTP 404)
//! naming the ARN the request carried — whatever else the request asks for. A caller is told
//! what it has to fix first: a member of a request no subscription would have taken is not an
//! answer about the subscription it addressed.
//!
//! The boundaries either side of it are rows too: the `arn`'s own SYNTAX is read before
//! anything is resolved (a value that is no subscription ARN is the modelled
//! `ValidationException`), and once the subscription DOES resolve the same faulty members are
//! refused as the members they are — so the ordering is a statement about the target, not a
//! blanket not-found.
//!
//! The rows differ along what the rule generalises over: the operation (both mutations the
//! model binds a `resourceArns` member on), what is wrong with the body (a resource named
//! twice, an entry that is not written as a resource ARN, both at once, and a body whose
//! members are all well formed), whether the request carries an `If-Match` the record would
//! have refused, and the ARN of the absent subscription.

use serde_json::{json, Value};

use super::subscription_lifecycle::{create_body_naming, distribution, hosted_zone, web_acl};
use super::subscription_wire_form::{call, create, router, Answer};

/// The modelled error a call naming a subscription this account does not hold answers with.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The modelled error a faulty request member answers with.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The plan family and tier the control subscription is created on.
const CLOUDFRONT: &str = "CloudFront";
const TIER: &str = "PRO";

/// The sentence a call naming a subscription this account holds none of is refused with:
/// fixed text around the ARN the request carried. Written out here rather than read from the
/// service, so a re-wording of it fails these rows.
fn not_found_message(arn: &str) -> String {
    format!(
        "Subscription not found: {arn}. Verify the ARN is correct and the subscription exists \
         in your account."
    )
}

/// A well-formed subscription ARN of this account that no create ever minted, as the service
/// mints them: `arn:aws:pricingplanmanager::<account>:subscription/<id>`.
fn absent_subscription(id: &str) -> String {
    format!(
        "arn:aws:pricingplanmanager::{}:subscription/{id}",
        engine::EMULATOR_ACCOUNT_ID
    )
}

/// One mutation the model binds a `resourceArns` member on.
#[derive(Clone, Copy, Debug)]
enum Mutation {
    Associate,
    Disassociate,
}

impl Mutation {
    fn operation(self) -> &'static str {
        match self {
            Self::Associate => "AssociateResourcesToSubscription",
            Self::Disassociate => "DisassociateResourcesFromSubscription",
        }
    }
}

/// Make `mutation` against `arn` over `resources`, optionally under `If-Match`.
async fn mutate(
    router: &smithy_server_runtime::MultiServiceRouter,
    mutation: Mutation,
    arn: &str,
    resources: &[String],
    if_match: Option<&str>,
) -> Answer {
    call(
        router,
        mutation.operation(),
        json!({ "arn": arn, "resourceArns": resources }),
        if_match,
    )
    .await
}

/// RULE: the subscription a mutation addresses is resolved before any member of its body is
/// weighed, so an `arn` naming none is answered as the absence it is.
#[tokio::test]
async fn an_absent_subscription_is_reported_before_the_requests_own_members() {
    // (case, the resources the mutation names, the `If-Match` it carries — required on this
    // surface, so every row carries one)
    let bodies: Vec<(&str, Vec<String>, Option<&str>)> = vec![
        (
            "a body whose members are all well formed",
            vec![distribution("E1A2B3C4D5E6F7")],
            Some("\"1\""),
        ),
        (
            "a resource named twice",
            vec![
                hosted_zone("Z1D633PJN98FT9"),
                hosted_zone("Z1D633PJN98FT9"),
            ],
            Some("\"1\""),
        ),
        (
            "an entry that is not written as a resource ARN",
            vec![hosted_zone("zone-for-example-com")],
            Some("\"1\""),
        ),
        (
            "an ARN of another vendor, with a region and account of its own",
            vec!["arn:aws:route53:::hostedzone/Zone-9aa9bfc9".to_string()],
            Some("\"1\""),
        ),
        (
            "both faults at once, under an entity tag the record would refuse",
            vec![
                distribution("not-a-distribution-id"),
                distribution("not-a-distribution-id"),
            ],
            Some("\"0\""),
        ),
    ];

    for mutation in [Mutation::Associate, Mutation::Disassociate] {
        for (index, (body_case, resources, if_match)) in bodies.iter().enumerate() {
            let router = router();
            let case = format!("{}/{body_case}", mutation.operation());
            let arn = absent_subscription(&format!("sub_absent{index}"));

            let answer = mutate(&router, mutation, &arn, resources, *if_match).await;
            assert_eq!(
                (answer.status, answer.error_code.as_deref()),
                (404, Some(RESOURCE_NOT_FOUND)),
                "case {case:?}: expected 404 {RESOURCE_NOT_FOUND} for a subscription this \
                 account does not hold, got {} {:?}",
                answer.status,
                answer.body
            );
            let expected = not_found_message(&arn);
            assert_eq!(
                answer.message(&case),
                expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                answer.body
            );
            assert_eq!(
                answer.body["resourceId"],
                json!(arn),
                "case {case:?}: the refusal names the ARN the request carried, got {:?}",
                answer.body
            );
        }
    }
}

/// The boundary BELOW the rule: a value that is no subscription ARN at all is read out of the
/// request before anything is resolved, so it is the modelled validation refusal rather than
/// an absence.
#[tokio::test]
async fn a_value_that_is_no_subscription_arn_is_refused_on_its_syntax() {
    let resources = vec![distribution("E1A2B3C4D5E6F7")];
    let values: [(&str, &str); 4] = [
        ("not an ARN at all", "sub_1234"),
        (
            "an ARN of another service",
            "arn:aws:cloudfront::000000000000:distribution/E1A2B3C4D5E6F7",
        ),
        ("an ARN missing its resource", "arn:aws:pricingplanmanager::000000000000:"),
        ("the empty string", ""),
    ];

    for mutation in [Mutation::Associate, Mutation::Disassociate] {
        for (value_case, value) in values {
            let router = router();
            let case = format!("{}/{value_case}", mutation.operation());
            let answer = mutate(&router, mutation, value, &resources, Some("\"1\"")).await;
            assert_eq!(
                (answer.status, answer.error_code.as_deref()),
                (400, Some(VALIDATION_EXCEPTION)),
                "case {case:?}: expected the validation refusal for a value that is no \
                 subscription ARN, got {} {:?}",
                answer.status,
                answer.body
            );
        }
    }
}

/// The boundary ABOVE it: once the subscription DOES resolve, the same faulty members are
/// refused as the members they are — so the rows above are answers about the target rather
/// than a blanket not-found.
#[tokio::test]
async fn a_subscription_that_resolves_weighs_the_requests_own_members() {
    let held = vec![distribution("E1A2B3C4D5E6F7"), web_acl("probe-acl")];

    // (case, the resources the association names, the sentence it earns)
    let faulty: Vec<(&str, Vec<String>, String)> = vec![
        (
            "a resource named twice",
            vec![
                hosted_zone("Z1D633PJN98FT9"),
                hosted_zone("Z1D633PJN98FT9"),
            ],
            "Cannot use the same resource more than once for the subscription.".to_string(),
        ),
        (
            "an entry that is not written as a resource ARN",
            vec![hosted_zone("zone-for-example-com")],
            format!(
                "Invalid resource ARN: {}",
                hosted_zone("zone-for-example-com")
            ),
        ),
    ];

    for (case, resources, expected) in faulty {
        let router = router();
        let created = create(
            &router,
            create_body_naming(CLOUDFRONT, TIER, &held, Some("IMMEDIATE")),
        )
        .await;
        let arn = created.string("arn");
        let etag = created.require_etag(case);

        let answer = mutate(
            &router,
            Mutation::Associate,
            &arn,
            &resources,
            Some(&etag),
        )
        .await;
        assert_eq!(
            (answer.status, answer.error_code.as_deref()),
            (400, Some(VALIDATION_EXCEPTION)),
            "case {case:?}: expected the member's own refusal once the subscription resolves, \
             got {} {:?}",
            answer.status,
            answer.body
        );
        assert_eq!(
            answer.message(case),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            answer.body
        );

        // INERT: the subscription still covers exactly what the create left it covering.
        let read = call(&router, "GetSubscription", json!({ "arn": arn }), None).await;
        assert_eq!(
            read.body["resourceArns"],
            json!(held),
            "case {case:?}: a refused association must change no resource, got {:?}",
            read.body
        );
    }
}

/// A value this suite names nowhere else: the listing is untouched by every refusal above, so
/// nothing a refused mutation carried was stored.
#[tokio::test]
async fn no_refused_mutation_stores_a_subscription() {
    let router = router();
    let arn = absent_subscription("sub_nothing_stored");
    let answer = mutate(
        &router,
        Mutation::Associate,
        &arn,
        &[distribution("E1A2B3C4D5E6F7")],
        Some("\"1\""),
    )
    .await;
    assert_eq!(
        answer.status, 404,
        "expected the absent subscription to be reported, got {} {:?}",
        answer.status, answer.body
    );
    let listed = call(&router, "ListSubscriptions", json!({}), None).await;
    let entries: Vec<Value> = listed.body["subscriptions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        entries.is_empty(),
        "a refused mutation must store nothing, got {entries:?}"
    );
}
