// SPDX-License-Identifier: CC0-1.0

//! What the MANAGED-RESOURCE READ answers for a `resourceIdentifier` ARC holds no managed
//! resource for, driven end to end over the wire.
//!
//! RULE: ARC decides the caller's authorization on the resource a call named BEFORE it
//! resolves that resource, and the read of one managed resource discloses nothing about what
//! exists: an ARN-shaped `resourceIdentifier` (`ResourceArn`'s `@pattern`, `^arn:.*$`) ARC
//! holds no managed resource for — never registered, or registered and since withdrawn
//! because the integration was turned off or the resource itself deleted — is refused 403
//! `AccessDeniedException` (`@error client`, `@httpError 403`, `message` optional) stating the
//! one fixed non-disclosing sentence this service words that refusal with, never the
//! `ResourceNotFoundException` (404) the same operation also declares. That is the refusal the
//! traffic-shift mutations answer for the same miss (`access_denied_precedence.rs`); the one
//! operation of this service that RESOLVES the resource it was named and reports the miss as
//! 404 is the practice-run start (`practice_run_target_not_found.rs`), so the branch is per
//! operation.
//!
//! The error SHAPE travels in `x-amzn-errortype`, and a denial of this service names it there
//! qualified by the locator of the namespace of the LAYER that answers a denial, not by this
//! service's own model's (`src/service/error_type_locator.rs`); its document is that layer's
//! too — the text alone, under `Message` (`access_denial_envelope.rs`).
//!
//! The rows differ along what the rule generalises over: the FORM and SIZE of the identifier
//! (the resource type, account and Region an ARN names, each end of `ResourceIdentifier`'s
//! modelled `@length` 8..1024, a near miss on an ARN the store DOES hold), and HOW the
//! identifier came to name nothing (never held, or held and then withdrawn). The boundary is
//! here too: a resource ARC does hold reads back 200, so the refusal is computed from state
//! rather than answered unconditionally.

use serde_json::json;

use service_com_amazonaws_arczonalshift_percdataplane::state::TARGET_UNAVAILABLE_MESSAGE;

// The whole `x-amzn-errortype` value a denial carries — the shape name, then the locator of the
// namespace of the layer in FRONT of this service's operations, which is what answers a denial —
// taken from the suite that states that rule rather than written out a second time here.
use super::practice_run_target_not_found::DENIAL_ERROR_TYPE;
use super::registered_managed_resources::{deregister, register};
use super::zonal_shift_lifecycle::{emulator, encoded, seeded, served_error_type};

/// ARN-shaped `resourceIdentifier`s no managed resource carries, as `(identifier, case)`.
///
/// "ARN-shaped" is what `ResourceArn`'s `@pattern` requires — `^arn:.*$`
/// (`smithy_query(query="shape", shape="ResourceArn")`) — and the sizes come from
/// `ResourceIdentifier`, length 8..1024 with no pattern of its own
/// (`smithy_query(query="shape", shape="ResourceIdentifier")`), so the shortest ARN-shaped
/// value the model accepts is little more than the prefix itself. Each row names a resource an
/// IAM policy could have granted this action on and that ARC simply does not hold.
fn unheld_resource_arns() -> Vec<(String, &'static str)> {
    vec![
        (
            "arn:aws:elasticloadbalancing:us-east-1:111111111111:loadbalancer/net/absent/73e2d6bc24d8a067"
                .to_string(),
            "a Network Load Balancer ARN in another account",
        ),
        (
            "arn:aws:eks:us-east-1:111111111111:cluster/absent".to_string(),
            "an EKS cluster ARN ARC has no record of",
        ),
        (
            "arn:aws:autoscaling:us-west-2:000000000000:autoScalingGroupName/absent".to_string(),
            "an Auto Scaling group ARN in another Region",
        ),
        (
            "arn:aws:".to_string(),
            "the shortest ARN-shaped identifier the model accepts",
        ),
        (
            // The 43-character prefix below plus 981 characters is exactly the 1024 the
            // model's top bound admits.
            format!(
                "arn:aws:eks:us-east-1:111111111111:cluster/{}",
                "a".repeat(981)
            ),
            "the longest identifier the model accepts",
        ),
    ]
}

/// Read one managed resource over the wire, with the whole `x-amzn-errortype` value.
async fn get_managed_resource(
    router: &smithy_server_runtime::MultiServiceRouter,
    identifier: &str,
) -> (u16, String, serde_json::Value) {
    served_error_type(
        router,
        "GET",
        &format!("/managedresources/{}", encoded(identifier)),
        "",
    )
    .await
}

/// Assert one denial: 403, the class in the qualified header, the fixed sentence under the
/// member the denial envelope names, and nothing of the identifier in the document.
fn assert_denied(
    case: &str,
    identifier: &str,
    status: u16,
    error_type: &str,
    body: &serde_json::Value,
) {
    assert_eq!(
        status, 403,
        "case {case:?}: a resource ARC holds none for is denied 403, got {status} {body}"
    );
    assert_eq!(
        error_type, DENIAL_ERROR_TYPE,
        "case {case:?}: expected the error type {DENIAL_ERROR_TYPE:?}, got {error_type:?}"
    );
    assert_eq!(
        body,
        &json!({ "Message": TARGET_UNAVAILABLE_MESSAGE }),
        "case {case:?}: expected the fixed non-disclosing sentence alone, got {body}"
    );
    assert!(
        !body.to_string().contains(identifier),
        "case {case:?}: the denial discloses nothing of the identifier, got {body}"
    );
}

#[tokio::test]
async fn reading_a_resource_arc_holds_nothing_for_is_denied_rather_than_reported_absent() {
    let (router, engine) = emulator();
    let mut targets = unheld_resource_arns();
    // A near miss on an ARN the store DOES hold: still ARN-shaped, still not a managed
    // resource.
    let (held, _zones) = seeded(&engine)[0].clone();
    targets.push((
        format!("{held}0"),
        "a near miss on an ARN the store holds",
    ));

    for (identifier, case) in &targets {
        let (status, error_type, body) = get_managed_resource(&router, identifier).await;
        assert_denied(case, identifier, status, &error_type, &body);
    }
}

#[tokio::test]
async fn a_resource_whose_registration_was_withdrawn_is_denied_the_same_way() {
    // The route the refusal is actually reached by in practice: the service that owns the
    // resource registered it with ARC, so the read served it, and then withdrew it — the
    // integration turned off, or the resource deleted with the stack that created it. The
    // read then denies, with the same class and the same sentence as an ARN ARC never held.
    let (router, engine) = emulator();
    // (case, the ARN its owner names it by, its name, the zones it is deployed in)
    let rows: &[(&str, &str, &str, &[&str])] = &[
        (
            "a Network Load Balancer in two zones",
            "arn:aws:elasticloadbalancing:us-west-2:000000000000:loadbalancer/net/withdrawn-nlb/0123456789abcdef",
            "withdrawn-nlb",
            &["usw2-az1", "usw2-az2"],
        ),
        (
            "an Auto Scaling group in one zone",
            "arn:aws:autoscaling:us-west-2:000000000000:autoScalingGroupName/withdrawn-asg",
            "withdrawn-asg",
            &["usw2-az4"],
        ),
        (
            "an EKS cluster across a Region's six zones",
            "arn:aws:eks:us-east-1:000000000000:cluster/withdrawn-eks",
            "withdrawn-eks",
            &[
                "use1-az1", "use1-az2", "use1-az3", "use1-az4", "use1-az5", "use1-az6",
            ],
        ),
    ];

    for (case, arn, name, zones) in rows {
        register(&engine, arn, name, zones);
        let (status, error_type, view) = get_managed_resource(&router, arn).await;
        assert_eq!(
            (status, error_type.as_str()),
            (200, ""),
            "case {case:?}: a registered resource reads back, got {status} {view}"
        );
        assert_eq!(
            view["arn"].as_str(),
            Some(*arn),
            "case {case:?}: expected the registered ARN, got {view}"
        );

        deregister(&engine, arn);
        let (status, error_type, body) = get_managed_resource(&router, arn).await;
        assert_denied(case, arn, status, &error_type, &body);
    }
}

#[tokio::test]
async fn a_resource_arc_holds_is_read_rather_than_denied() {
    // The boundary: the branch is computed from what ARC holds, so every resource it does
    // hold is served — one the store seeds, and one the service that owns it registered.
    let (router, engine) = emulator();
    let registered = "arn:aws:elasticloadbalancing:us-east-1:000000000000:loadbalancer/net/held/4d1f2b3c5a6e7f80";
    register(&engine, registered, "held", &["use1-az1", "use1-az2"]);

    let mut held: Vec<(String, String)> = seeded(&engine)
        .into_iter()
        .map(|(arn, _zones)| ("a resource this store seeds".to_string(), arn))
        .collect();
    held.push((
        "a resource the service that owns it registered".to_string(),
        registered.to_string(),
    ));

    for (case, arn) in &held {
        let (status, error_type, view) = get_managed_resource(&router, arn).await;
        assert_eq!(
            (status, error_type.as_str()),
            (200, ""),
            "case {case:?}: {arn} is read rather than denied, got {status} {view}"
        );
        assert_eq!(
            view["arn"].as_str(),
            Some(arn.as_str()),
            "case {case:?}: expected the resource's own ARN, got {view}"
        );
        assert!(
            view["Message"].is_null(),
            "case {case:?}: a served answer carries no denial text, got {view}"
        );
    }
}
