// SPDX-License-Identifier: CC0-1.0

//! What a practice-run start answers for a `resourceIdentifier` ARC holds no managed
//! resource for, driven end to end over the wire.
//!
//! RULE: how ARC refuses a call whose named resource it does not hold is PER OPERATION, and
//! the practice-run start RESOLVES the resource it was named and reports what it found: an
//! ARN-shaped `resourceIdentifier` ARC holds no managed resource for is answered 404
//! `ResourceNotFoundException` (`@error client`, `@httpError 404`, member `message`
//! `@required`), whose `message` is the one fixed sentence this service words that miss with
//! and interpolates nothing of the request or of this account. An identifier that is not
//! shaped like a resource ARN (`ResourceArn`'s `@pattern`, `^arn:.*$`) is one no IAM policy
//! could have granted the action on, so it is denied 403 before the store is consulted, with
//! no reason at all. The operations whose refusal for the same miss is a DENIAL — the
//! traffic-shift mutations and the managed-resource read (`access_denied_precedence.rs`,
//! `managed_resource_read_denial.rs`) and the calls on a resource's practice run
//! configuration (`unmanaged_configuration_target.rs`) — keep it.
//!
//! The error SHAPE travels in `x-amzn-errortype`, and this service's wire names it there in
//! the qualified form: the shape name, then the locator of the namespace that DECLARES the
//! shape — its own model's shapes under the namespace its wire declares them in, the class
//! the layer in front of its operations answers under that layer's
//! (`src/service/error_type_locator.rs`). Both are asserted below on the whole header value,
//! which is what a client that logs or validates it reads.
//!
//! The rows span what the rule generalises over: the FORM and SIZE of the identifier (the
//! resource type, account and Region an ARN names, each end of `ResourceIdentifier`'s
//! modelled `@length` 8..1024 and one value past its top, a near miss on an ARN the store
//! DOES hold, and identifiers that are not ARN-shaped at all) and the zone and comment
//! carried with it. The boundary is here too: a resource ARC does hold — one the store seeds
//! and one the service that owns it registered — is resolved, so the run starts and reads
//! back.

use serde_json::json;

use service_com_amazonaws_arczonalshift_percdataplane::state::MANAGED_RESOURCE_NOT_FOUND_MESSAGE;

use super::practice_run_start::{given_configuration, start_practice_run};
use super::registered_managed_resources::register;
use super::zonal_shift_lifecycle::{call, emulator, encoded, error_code, seeded, served_error_type};

/// The whole `x-amzn-errortype` value a not-found report of this service carries: the shape
/// name, then the locator of the namespace this service's wire declares its model's shapes
/// under.
const NOT_FOUND_ERROR_TYPE: &str =
    "ResourceNotFoundException:http://internal.amazon.com/coral/com.amazon.percdataplane/";

/// The whole `x-amzn-errortype` value a denial carries: the same form, under the namespace of
/// the layer in FRONT of this service's operations, which is what answers a denial.
pub(crate) const DENIAL_ERROR_TYPE: &str =
    "AccessDeniedException:http://internal.amazon.com/coral/com.amazon.coral.service/";

/// The `x-amzn-errortype` value a framework-level constraint refusal carries, which is the
/// framework renderer's and is not this service's to qualify: the bare shape name.
const VALIDATION_ERROR_TYPE: &str = "ValidationException";

/// ARN-shaped `resourceIdentifier`s no managed resource carries, as `(identifier, class)`.
///
/// "ARN-shaped" is what `ResourceArn`'s `@pattern` requires — `^arn:.*$`
/// (`smithy_query(query="shape", shape="ResourceArn")`) — and the sizes come from
/// `ResourceIdentifier`, length 8..1024 with no pattern of its own
/// (`smithy_query(query="shape", shape="ResourceIdentifier")`), so the shortest ARN-shaped
/// value the model accepts is the prefix itself. Each row names a resource an IAM policy
/// could have granted the action on and that is simply not registered.
fn unknown_resource_arns() -> Vec<(String, &'static str)> {
    vec![
        (
            "arn:aws:eks:us-east-1:111111111111:cluster/absent".to_string(),
            "an EKS cluster ARN ARC has no record of",
        ),
        (
            "arn:aws:elasticloadbalancing:us-east-1:111111111111:loadbalancer/app/absent/73e2d6bc24d8a067"
                .to_string(),
            "a load balancer ARN in another account",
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
            format!("arn:aws:eks:us-east-1:111111111111:cluster/{}", "a".repeat(981)),
            "the longest identifier the model accepts",
        ),
    ]
}

/// `resourceIdentifier`s that are not shaped like a resource ARN at all, inside
/// `ResourceIdentifier`'s `@length` 8..1024, as `(identifier, class)`.
const NON_ARN_RESOURCE_IDENTIFIERS: &[(&str, &str)] = &[
    ("abcdefgh", "the shortest identifier the model accepts"),
    ("not-an-arn-at-all", "a value that is not an ARN"),
    ("zonal-shift-alb", "a resource name rather than its ARN"),
    (
        "ARN:aws:eks:us-east-1:111111111111:cluster/absent",
        "an upper-cased arn: prefix, which the pattern does not admit",
    ),
    (
        "i-0123456789abcdef0",
        "an instance id: an AWS identifier that is not an ARN",
    ),
];

/// The zone and comment a row carries with its identifier: neither decides the branch, so
/// they are varied across the rows — including a zone no resource of the seeded Region is
/// deployed in, which would be refused 400 for a resource ARC DOES hold.
const SHAPES: &[(&str, &str)] = &[
    ("use1-az1", "a run for an unheld target"),
    ("usw2-az3", "another Region's zone"),
    ("use1-az6", ""),
];

/// `StartPracticeRun` over the wire, read back with the whole `x-amzn-errortype` value.
async fn start_practice_run_served(
    router: &smithy_server_runtime::MultiServiceRouter,
    resource: &str,
    away_from: &str,
    comment: &str,
) -> (u16, String, serde_json::Value) {
    served_error_type(
        router,
        "POST",
        "/practiceruns",
        &json!({
            "resourceIdentifier": resource,
            "awayFrom": away_from,
            "comment": comment,
        })
        .to_string(),
    )
    .await
}

/// Assert one not-found report: 404, the modelled shape named in the qualified header, the
/// fixed sentence under the modelled lowercase `message`, and nothing of the identifier in
/// the document.
fn assert_not_found(
    case: &str,
    identifier: &str,
    status: u16,
    error_type: &str,
    body: &serde_json::Value,
) {
    assert_eq!(
        status, 404,
        "case {case:?}: a resource ARC holds none for is reported not found, got {status} {body}"
    );
    assert_eq!(
        error_type, NOT_FOUND_ERROR_TYPE,
        "case {case:?}: expected the error type {NOT_FOUND_ERROR_TYPE:?}, got {error_type:?}"
    );
    assert_eq!(
        error_code(body),
        "ResourceNotFoundException",
        "case {case:?}: expected ResourceNotFoundException, got {body}"
    );
    assert_eq!(
        body["message"].as_str(),
        Some(MANAGED_RESOURCE_NOT_FOUND_MESSAGE),
        "case {case:?}: expected the fixed sentence at message, got {body}"
    );
    assert!(
        !body.to_string().contains(identifier),
        "case {case:?}: the report interpolates nothing of the identifier, got {body}"
    );
}

#[tokio::test]
async fn starting_a_practice_run_for_an_arn_arc_holds_nothing_for_is_reported_not_found() {
    let (router, engine) = emulator();
    let mut targets = unknown_resource_arns();
    // A near miss on an ARN the store DOES hold: still ARN-shaped, still unregistered.
    let (held, _zones) = seeded(&engine)[0].clone();
    targets.push((
        format!("{held}0"),
        "a near miss on an ARN the store holds",
    ));

    for (row, (identifier, class)) in targets.iter().enumerate() {
        let (away_from, comment) = SHAPES[row % SHAPES.len()];
        let case = format!("StartPracticeRun/{class}/awayFrom={away_from}");
        let (status, error_type, body) =
            start_practice_run_served(&router, identifier, away_from, comment).await;
        assert_not_found(&case, identifier, status, &error_type, &body);
    }
}

#[tokio::test]
async fn the_managed_resource_read_denies_the_same_miss_instead_of_reporting_it() {
    // The boundary of the rule: the operation that READS a managed resource resolves the
    // same identifier, but its refusal is a DENIAL that discloses nothing about what exists
    // — 403, and never this operation's 404 — which is `managed_resource_read_denial.rs`'s
    // subject; here it is the one assertion that the two operations differ.
    let (router, engine) = emulator();
    let mut targets = unknown_resource_arns();
    let (held, _zones) = seeded(&engine)[0].clone();
    targets.push((
        format!("{held}0"),
        "a near miss on an ARN the store holds",
    ));

    for (identifier, class) in &targets {
        let case = format!("GetManagedResource/{class}");
        let (status, error_type, body) = served_error_type(
            &router,
            "GET",
            &format!("/managedresources/{}", encoded(identifier)),
            "",
        )
        .await;
        assert_eq!(
            status, 403,
            "case {case:?}: the read denies rather than reports the miss, got {status} {body}"
        );
        assert_eq!(
            error_type, DENIAL_ERROR_TYPE,
            "case {case:?}: expected the error type {DENIAL_ERROR_TYPE:?}, got {error_type:?}"
        );
        assert_eq!(
            error_code(&body),
            "",
            "case {case:?}: a denial carries no class discriminator, got {body}"
        );
    }
}

#[tokio::test]
async fn an_identifier_that_is_not_arn_shaped_is_denied_before_the_target_is_resolved() {
    // The rule's other side: authorization on the named target is decided BEFORE the target
    // is resolved, and an identifier that is not shaped like a resource ARN matches no
    // resource ARN an IAM policy could have granted this action on — so the call is denied
    // rather than looked up, and reports nothing about whether anything is registered.
    let (router, _engine) = emulator();
    for (row, (identifier, class)) in NON_ARN_RESOURCE_IDENTIFIERS.iter().enumerate() {
        let (away_from, comment) = SHAPES[row % SHAPES.len()];
        let case = format!("StartPracticeRun/{class}/awayFrom={away_from}");
        let (status, error_type, body) =
            start_practice_run_served(&router, identifier, away_from, comment).await;
        assert_eq!(
            status, 403,
            "case {case:?}: a non-ARN identifier is denied 403, got {status} {body}"
        );
        assert_eq!(
            error_type, DENIAL_ERROR_TYPE,
            "case {case:?}: expected the error type {DENIAL_ERROR_TYPE:?}, got {error_type:?}"
        );
        // `AccessDeniedException$message` is optional, and a denial taken before the target
        // was resolved reports nothing about it: the denial envelope's empty document.
        assert_eq!(
            body,
            json!({}),
            "case {case:?}: expected the empty denial document, got {body}"
        );
    }
}

#[tokio::test]
async fn an_identifier_outside_the_modelled_length_is_refused_before_the_handler_runs() {
    // The boundary of the rule: outside `ResourceIdentifier`'s `@length` 8..1024 the
    // constraint walk refuses the request before the handler resolves anything, so the
    // answer is the framework's 400 `ValidationException` rather than either refusal above.
    let (router, _engine) = emulator();
    // (case, the identifier, how long it is)
    let rows: Vec<(&str, String)> = vec![
        ("one character under the shortest", "arn:aws".to_string()),
        (
            "one character over the longest",
            format!("arn:aws:eks:us-east-1:111111111111:cluster/{}", "a".repeat(982)),
        ),
    ];
    for (case, identifier) in rows {
        let (status, error_type, body) =
            start_practice_run_served(&router, &identifier, "use1-az1", "outside the bound").await;
        assert_eq!(
            status, 400,
            "case {case:?}: a value outside the modelled length is refused 400, \
             got {status} {body}"
        );
        assert_eq!(
            error_type, VALIDATION_ERROR_TYPE,
            "case {case:?}: expected the error type {VALIDATION_ERROR_TYPE:?}, \
             got {error_type:?}"
        );
    }
}

#[tokio::test]
async fn a_resource_arc_holds_is_resolved_and_the_run_starts() {
    // The branch is computed from the store, not answered unconditionally: a resource ARC
    // DOES hold is resolved, whichever way it reached ARC — seeded into this store, or
    // registered by the service that owns it — so the run starts and reads back.
    let (router, engine) = emulator();
    let (seeded_resource, seeded_zones) = seeded(&engine)[0].clone();
    let registered = "arn:aws:elasticloadbalancing:us-east-1:000000000000:loadbalancer/net/registered/4d1f2b3c5a6e7f80";
    register(&engine, registered, "registered", &["use1-az1", "use1-az2"]);

    // (case, the resource, the zone traffic moves away from)
    let rows: Vec<(&str, String, String)> = vec![
        (
            "a resource this store seeds",
            seeded_resource,
            seeded_zones[0].clone(),
        ),
        (
            "a resource the service that owns it registered",
            registered.to_string(),
            "use1-az2".to_string(),
        ),
    ];

    for (case, resource, away_from) in rows {
        given_configuration(&router, &resource, &[]).await;
        let (status, started) =
            start_practice_run(&router, &resource, &away_from, "a held target").await;
        assert_eq!(
            status, 200,
            "case {case:?}: a resource ARC holds is resolved, got {status} {started}"
        );
        let id = started["zonalShiftId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: zonalShiftId is required, got {started}"))
            .to_string();

        // Read back through an implemented reader: the run the resolved call created is
        // persisted for the resource it named.
        let (status, view) = call(
            &router,
            "GET",
            &format!("/managedresources/{}", encoded(&resource)),
            "",
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetManagedResource answers 200, got {status} {view}"
        );
        assert!(
            view["zonalShifts"].as_array().is_some_and(|shifts| shifts
                .iter()
                .any(|shift| shift["zonalShiftId"].as_str() == Some(id.as_str()))),
            "case {case:?}: the started practice run {id} is reported, got {view}"
        );
    }
}
