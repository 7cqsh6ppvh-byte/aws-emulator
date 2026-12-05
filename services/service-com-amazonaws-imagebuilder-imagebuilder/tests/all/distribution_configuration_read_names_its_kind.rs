// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the not-found sentence a DISTRIBUTION configuration's own READ
//! carries, beside the sentence its sibling INFRASTRUCTURE configuration's read carries.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is what
//! a signed AWS SDK request observes.
//!
//! The rule under test: a lookup this service resolves to nothing is refused with the error it
//! models for a resource it does not hold (`ResourceNotFoundException`, HTTP 404;
//! `smithy_query(query="shape",shape="ResourceNotFoundException")` gives the shape and no
//! message text), and a CONFIGURATION's own read — the route whose whole subject is that ARN,
//! on either configuration family — quotes the ARN by itself: "The resource ARN '<arn>' was not
//! found." The kind-naming sentence — "The following required resource '<Kind>' cannot be found:
//! '<arn>'." — reports a resource some other request REFERENCED or mutated, so which sentence a
//! refusal carries follows the ROUTE that looked the resource up, not the shape of the request.
//!
//! The rows span what the rule generalises over: why the ARN resolves to nothing (nothing ever
//! created it, it was created and deleted, it was created and then updated and deleted, its name
//! only resembles a stored one, it is a stored configuration reached through another Region's
//! endpoint), the form of the configuration name the modelled pattern admits, and the account
//! field of the ARN (`DistributionConfigurationArn` admits a 12-digit account or the literal
//! `aws`, `smithy_query(query="shape",shape="DistributionConfigurationArn")`).
//!
//! TODO: this file belongs at `distribution_configuration_read_quotes_the_arn.rs`. Its name
//! predates the rule above and now contradicts it; the suite itself is the rule's, and only
//! the file name is waiting to be moved.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region a call is signed for unless a row says otherwise.
const REGION: &str = "us-west-2";

/// A second Region, so a stored configuration of one Region can be asked for through
/// another's endpoint.
const OTHER_REGION: &str = "eu-west-1";

/// The canonical emulator account (`engine::EMULATOR_ACCOUNT_ID`) every ARN carries.
const ACCOUNT: &str = "000000000000";

/// The sentence a resource of this service is reported missing in, naming the kind its ARN
/// identifies. Spelled out here rather than taken from the crate, so a reworded refusal fails.
fn kind_sentence(kind: &str, arn: &str) -> String {
    format!("The following required resource '{kind}' cannot be found: '{arn}'.")
}

/// The sentence a CONFIGURATION's own read carries: the ARN alone.
fn arn_sentence(arn: &str) -> String {
    format!("The resource ARN '{arn}' was not found.")
}

/// One emulator with an empty store, mounted exactly as the router mounts it.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_imagebuilder_imagebuilder::EmulatedService::new(engine),
    );
    router
}

/// A request signed for `imagebuilder` in `region` — the signal the router routes on and the
/// handlers read the Region from.
fn request(
    region: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> http::Request<bytes::Bytes> {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("imagebuilder.{region}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDIMAGEBUILDER/20260101/{region}/imagebuilder/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        );
    let payload = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            bytes::Bytes::from(serde_json::to_vec(value).expect("serialize the request body"))
        }
        None => bytes::Bytes::new(),
    };
    builder.body(payload).expect("a well-formed test request")
}

/// Status and parsed body of one call; the error code travels in `x-amzn-errortype`, so it is
/// folded into the body as `__type` and the header and body are read as one.
async fn call_in(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let response = router.dispatch(request(region, method, uri, body)).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let raw = response.into_body();
    let mut parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    if let (Some(error_type), Value::Object(map)) = (error_type, &mut parsed) {
        map.entry("__type")
            .or_insert_with(|| Value::String(error_type));
    }
    (status, parsed)
}

/// The text one member of an answer carries.
fn text(case: &str, body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected text in {member} of {body}"))
        .to_string()
}

/// The error code a refusal carries, read from the folded `__type`.
fn error_code(case: &str, body: &Value) -> String {
    text(case, body, "__type")
        .rsplit(['#', '/'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// `GET /GetDistributionConfiguration` for `arn`, in `region`.
fn distribution_read(arn: &str) -> String {
    format!("/GetDistributionConfiguration?distributionConfigurationArn={arn}")
}

/// `GET /GetInfrastructureConfiguration` for `arn`, in `region`.
fn infrastructure_read(arn: &str) -> String {
    format!("/GetInfrastructureConfiguration?infrastructureConfigurationArn={arn}")
}

/// The ARN a distribution configuration named `name` carries in `region` under `account`.
fn distribution_arn(region: &str, account: &str, name: &str) -> String {
    format!("arn:aws:imagebuilder:{region}:{account}:distribution-configuration/{name}")
}

/// One `distributions` entry naming `region` as its target, with the AMI settings that are the
/// least an entry may carry.
fn entry(region: &str) -> Value {
    json!({ "region": region, "amiDistributionConfiguration": {} })
}

/// Store one distribution configuration named `name` in `region`, answering the minted ARN.
async fn create_distribution(router: &MultiServiceRouter, region: &str, name: &str) -> String {
    let case = format!("create the distribution configuration {name} in {region}");
    let body = json!({
        "name": name,
        "clientToken": format!("dist-{region}-{name}"),
        "distributions": [entry(region)],
    });
    let (status, answer) = call_in(
        router,
        region,
        "PUT",
        "/CreateDistributionConfiguration",
        Some(&body),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {answer}"
    );
    text(&case, &answer, "distributionConfigurationArn")
}

/// Assert the read of `arn` in `region` is refused as the modelled not-found error carrying
/// `expected`.
async fn assert_read_reports(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    uri: &str,
    expected: &str,
) {
    let (status, answer) = call_in(router, region, "GET", uri, None).await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected HTTP 404, got {status} with {answer}"
    );
    let code = error_code(case, &answer);
    assert_eq!(
        code, "ResourceNotFoundException",
        "case {case:?}: expected ResourceNotFoundException, got {code:?} with {answer}"
    );
    let actual = text(case, &answer, "message");
    assert_eq!(
        actual, expected,
        "case {case:?}: expected the message {expected:?}, got {actual:?}"
    );
}

/// RULE: the distribution configuration's own read quotes the ARN it could not resolve and
/// names no kind, whatever the reason the ARN resolves to nothing and whatever form the ARN
/// takes.
#[tokio::test]
async fn a_distribution_configuration_read_quotes_the_arn_it_could_not_resolve() {
    let router = emulator();

    // One stored configuration per name form the modelled pattern admits, each read back, so
    // every row below reports what is absent rather than a store this suite broke.
    let mut stored = Vec::new();
    for name in ["kept-one", "kept_two_2", "k33"] {
        let arn = create_distribution(&router, REGION, name).await;
        let case = format!("the configuration {name} read back after its create");
        let (status, read) = call_in(&router, REGION, "GET", &distribution_read(&arn), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {read}"
        );
        stored.push(arn);
    }

    // One configuration that WAS stored and then deleted, and one that was updated before its
    // delete, so two rows read an ARN that resolved a moment earlier.
    let deleted = create_distribution(&router, REGION, "stored-then-deleted").await;
    let updated_then_deleted = create_distribution(&router, REGION, "updated-then-deleted").await;
    let (status, updated) = call_in(
        &router,
        REGION,
        "PUT",
        "/UpdateDistributionConfiguration",
        Some(&json!({
            "distributionConfigurationArn": updated_then_deleted,
            "clientToken": "update-before-the-delete",
            "distributions": [entry(REGION), entry(OTHER_REGION)],
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the update before the delete\": expected HTTP 200, got {status} with {updated}"
    );
    for arn in [&deleted, &updated_then_deleted] {
        let (status, cleared) = call_in(
            &router,
            REGION,
            "DELETE",
            &format!("/DeleteDistributionConfiguration?distributionConfigurationArn={arn}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case \"the delete of {arn}\": expected HTTP 200, got {status} with {cleared}"
        );
    }

    // (row, the Region the read is signed for, the ARN it names)
    let rows: Vec<(&str, &str, String)> = vec![
        ("a configuration that was deleted", REGION, deleted),
        (
            "a configuration that was updated and then deleted",
            REGION,
            updated_then_deleted,
        ),
        (
            "a hyphenated name nothing created",
            REGION,
            distribution_arn(REGION, ACCOUNT, "absent-configuration"),
        ),
        (
            "a name of underscores and digits nothing created",
            REGION,
            distribution_arn(REGION, ACCOUNT, "absent_2_config_7"),
        ),
        (
            "a one-character name nothing created",
            REGION,
            distribution_arn(REGION, ACCOUNT, "k"),
        ),
        (
            "a name that only resembles a stored one",
            REGION,
            distribution_arn(REGION, ACCOUNT, "kept-one-2"),
        ),
        (
            "the account field's service-owned alternative",
            REGION,
            distribution_arn(REGION, "aws", "absent-service-owned"),
        ),
        (
            "a name of another Region nothing created",
            REGION,
            distribution_arn(OTHER_REGION, ACCOUNT, "k33"),
        ),
        (
            "a stored configuration read through another Region's endpoint",
            OTHER_REGION,
            stored[1].clone(),
        ),
    ];

    for (row, region, arn) in &rows {
        assert_read_reports(
            &router,
            row,
            region,
            &distribution_read(arn),
            &arn_sentence(arn),
        )
        .await;
    }

    // A read writes nothing: the same absent ARN read again answers the same sentence, and the
    // configurations the rows did not name still answer.
    let repeated = distribution_arn(REGION, ACCOUNT, "absent-configuration");
    assert_read_reports(
        &router,
        "the same absent ARN read twice",
        REGION,
        &distribution_read(&repeated),
        &arn_sentence(&repeated),
    )
    .await;
    for arn in &stored[1..] {
        let case = format!("the configuration {arn} left standing");
        let (status, read) = call_in(&router, REGION, "GET", &distribution_read(arn), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {read}"
        );
    }
}

/// RULE's boundary: the sentence follows the ROUTE, so the sibling INFRASTRUCTURE
/// configuration's own read quotes the ARN alone for the very same classes of miss, while a
/// request that REQUIRED that configuration names its kind.
#[tokio::test]
async fn the_infrastructure_configuration_read_also_quotes_the_arn_alone() {
    let router = emulator();

    // One stored configuration, read back, so the rows report what is absent.
    let case = "create the infrastructure configuration kept-one";
    let (status, created) = call_in(
        &router,
        REGION,
        "PUT",
        "/CreateInfrastructureConfiguration",
        Some(&json!({
            "name": "kept-one",
            "clientToken": "infra-kept-one",
            "instanceProfileName": "EC2InstanceProfileForImageBuilder",
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {created}"
    );
    let stored = text(case, &created, "infrastructureConfigurationArn");

    let absent = |name: &str| {
        format!("arn:aws:imagebuilder:{REGION}:{ACCOUNT}:infrastructure-configuration/{name}")
    };
    // (row, the Region the read is signed for, the ARN it names)
    let rows: Vec<(&str, &str, String)> = vec![
        ("a name nothing created", REGION, absent("absent-infra")),
        (
            "a name that only resembles a stored one",
            REGION,
            absent("kept-one-2"),
        ),
        (
            "a stored configuration read through another Region's endpoint",
            OTHER_REGION,
            stored.clone(),
        ),
    ];

    for (row, region, arn) in &rows {
        assert_read_reports(
            &router,
            row,
            region,
            &infrastructure_read(arn),
            &arn_sentence(arn),
        )
        .await;
    }

    // And the same absent infrastructure ARN, reached as a resource another request REQUIRED,
    // names the kind — so the ARN-only sentence belongs to that family's own routes rather than
    // to every call that mentions one.
    let referenced = absent("absent-infra");
    let (status, refused) = call_in(
        &router,
        REGION,
        "PUT",
        "/UpdateInfrastructureConfiguration",
        Some(&json!({
            "infrastructureConfigurationArn": referenced,
            "clientToken": "update-absent-infra",
            "instanceProfileName": "EC2InstanceProfileForImageBuilder",
        })),
    )
    .await;
    let case = "an update of an infrastructure configuration nothing created";
    assert_eq!(
        status, 404,
        "case {case:?}: expected HTTP 404, got {status} with {refused}"
    );
    let actual = text(case, &refused, "message");
    let expected = kind_sentence("InfrastructureConfiguration", &referenced);
    assert_eq!(
        actual, expected,
        "case {case:?}: expected the message {expected:?}, got {actual:?}"
    );
}
