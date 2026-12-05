// SPDX-License-Identifier: CC0-1.0

//! Which of this service's two missing-resource sentences a CONFIGURATION's own READ carries.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization and the handlers — so what is asserted is what a signed AWS SDK request
//! observes.
//!
//! RULE: a call whose whole subject is one configuration's own ARN, and which resolves nothing
//! else — `GetDistributionConfiguration` and `GetInfrastructureConfiguration`, each taking that
//! one required `@httpQuery` ARN
//! (`smithy_query(query="operation",operation="GetDistributionConfiguration,GetInfrastructureConfiguration")`)
//! — reports an ARN the calling Region resolves nothing for with the error this service models
//! for a resource it does not hold (`ResourceNotFoundException`, HTTP 404,
//! `smithy_query(query="shape",shape="ResourceNotFoundException")`), in the sentence recorded
//! for THAT route: the DISTRIBUTION configuration's read names the kind its ARN identifies,
//! "The following required resource '<Kind>' cannot be found: '<arn>'.", the sentence every
//! other route of that family carries too, while the INFRASTRUCTURE configuration's own read
//! quotes the ARN by itself and names no kind, "The resource ARN '<arn>' was not found."
//!
//! The rows span what the rule generalises over: which configuration family the ARN names, why
//! the ARN resolves to nothing (nothing ever created it, it was created and deleted, its name
//! only resembles a stored one, it is a stored configuration reached through another Region's
//! endpoint), and the form of the configuration name the ARN carries — against the contrast
//! rows, which send the SAME absent ARN through the calls that mutate one.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region a call is signed for unless a row says otherwise.
const REGION: &str = "us-west-2";

/// A second Region, so a stored configuration can be asked for through another endpoint.
const OTHER_REGION: &str = "eu-west-1";

/// The canonical emulator account (`engine::EMULATOR_ACCOUNT_ID`) every ARN carries.
const ACCOUNT: &str = "000000000000";

/// The sentence a configuration's own read carries, spelled out here rather than taken from
/// the crate so a reworded refusal fails.
fn arn_sentence(arn: &str) -> String {
    format!("The resource ARN '{arn}' was not found.")
}

/// The sentence a call that mutates a configuration carries for one it cannot resolve.
fn kind_sentence(kind: &str, arn: &str) -> String {
    format!("The following required resource '{kind}' cannot be found: '{arn}'.")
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
/// folded into the body as `__type`.
async fn call(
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

/// The error code a refusal carries, from `__type`.
fn error_code(case: &str, body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected an error shape, got {body}"))
        .rsplit(['#', '/'])
        .next()
        .expect("a non-empty error type")
        .to_string()
}

/// Read a text member out of an answer.
fn text(case: &str, body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected text in {name} of {body}"))
        .to_string()
}

/// Assert the call was refused as a resource this service does not hold, carrying `expected`.
async fn assert_reported_missing(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
    expected: &str,
) {
    let (status, answer) = call(router, region, method, uri, body).await;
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

/// One configuration family: how one is created, read and deleted.
#[derive(Clone, Copy)]
struct Family {
    label: &'static str,
    /// The sentence this family's own READ carries for an ARN it cannot resolve — a fact of
    /// that route, recorded per family rather than derived from the request's shape.
    read_sentence: fn(&str) -> String,
    /// The resource type an ARN of this family carries, as the modelled ARN patterns spell it
    /// (`smithy_query(query="shape",shape="DistributionConfigurationArn,InfrastructureConfigurationArn")`).
    resource: &'static str,
    create: &'static str,
    body: fn(&str, &str) -> Value,
    minted: &'static str,
    read: &'static str,
    delete: &'static str,
}

/// The body a `CreateDistributionConfiguration` carries: one target Region with one output,
/// the least a distribution entry may carry.
fn distribution_body(region: &str, name: &str) -> Value {
    json!({
        "name": name,
        "clientToken": format!("dist-{region}-{name}"),
        "distributions": [{ "region": region, "amiDistributionConfiguration": {} }],
    })
}

/// The body a `CreateInfrastructureConfiguration` carries: a name, a token of its own and the
/// instance profile the model requires.
fn infrastructure_body(region: &str, name: &str) -> Value {
    json!({
        "name": name,
        "clientToken": format!("infra-{region}-{name}"),
        "instanceProfileName": "EC2InstanceProfileForImageBuilder",
    })
}

/// The distribution configuration's read names the kind its ARN identifies.
fn distribution_read_sentence(arn: &str) -> String {
    kind_sentence("DistributionConfiguration", arn)
}

/// The infrastructure configuration's read quotes the ARN alone.
fn infrastructure_read_sentence(arn: &str) -> String {
    arn_sentence(arn)
}

const DISTRIBUTION: Family = Family {
    label: "the distribution configuration",
    read_sentence: distribution_read_sentence,
    resource: "distribution-configuration",
    create: "/CreateDistributionConfiguration",
    body: distribution_body,
    minted: "distributionConfigurationArn",
    read: "/GetDistributionConfiguration?distributionConfigurationArn=",
    delete: "/DeleteDistributionConfiguration?distributionConfigurationArn=",
};

const INFRASTRUCTURE: Family = Family {
    label: "the infrastructure configuration",
    read_sentence: infrastructure_read_sentence,
    resource: "infrastructure-configuration",
    create: "/CreateInfrastructureConfiguration",
    body: infrastructure_body,
    minted: "infrastructureConfigurationArn",
    read: "/GetInfrastructureConfiguration?infrastructureConfigurationArn=",
    delete: "/DeleteInfrastructureConfiguration?infrastructureConfigurationArn=",
};

/// The ARN a configuration of `family` named `name` carries in `region`.
fn arn_of(family: Family, region: &str, name: &str) -> String {
    format!(
        "arn:aws:imagebuilder:{region}:{ACCOUNT}:{}/{name}",
        family.resource
    )
}

/// Store one configuration of `family` in `region`, answering the ARN it minted.
async fn create(router: &MultiServiceRouter, family: Family, region: &str, name: &str) -> String {
    let case = format!("create {} {name} in {region}", family.label);
    let body = (family.body)(region, name);
    let (status, answer) = call(router, region, "PUT", family.create, Some(&body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {answer}"
    );
    text(&case, &answer, family.minted)
}

/// RULE: each configuration family's own read reports an ARN it could not resolve in the
/// sentence recorded for that route.
#[tokio::test]
async fn a_configuration_read_quotes_the_arn_it_could_not_resolve() {
    for family in [DISTRIBUTION, INFRASTRUCTURE] {
        let router = emulator();

        // One stored configuration per name form the modelled pattern admits, each read back,
        // so every row below reports what is absent rather than a store this suite broke.
        let mut stored = Vec::new();
        for name in ["kept-one", "kept_two_2", "k33"] {
            let arn = create(&router, family, REGION, name).await;
            let case = format!("{} {name} read back after its create", family.label);
            let (status, read) =
                call(&router, REGION, "GET", &format!("{}{arn}", family.read), None).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200, got {status} with {read}"
            );
            stored.push(arn);
        }

        // One that WAS stored and is then deleted, so a row reads an ARN that resolved a
        // moment earlier.
        let deleted = stored[0].clone();
        let (status, cleared) = call(
            &router,
            REGION,
            "DELETE",
            &format!("{}{deleted}", family.delete),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case \"{}: the delete that clears it\": expected HTTP 200, got {status} with \
             {cleared}",
            family.label
        );

        // (row, the Region the read is signed for, the ARN it names)
        let rows: Vec<(&str, &str, String)> = vec![
            ("a configuration that was deleted", REGION, deleted),
            (
                "a hyphenated name nothing created",
                REGION,
                arn_of(family, REGION, "absent-configuration"),
            ),
            (
                "a name of underscores and digits nothing created",
                REGION,
                arn_of(family, REGION, "absent_2_config_7"),
            ),
            (
                "a one-character name nothing created",
                REGION,
                arn_of(family, REGION, "k"),
            ),
            (
                "a name that only resembles a stored one",
                REGION,
                arn_of(family, REGION, "kept-one-2"),
            ),
            (
                "a name of another Region nothing created",
                REGION,
                arn_of(family, OTHER_REGION, "absent-elsewhere"),
            ),
            (
                "a stored configuration read through another Region's endpoint",
                OTHER_REGION,
                stored[1].clone(),
            ),
        ];

        for (row, region, arn) in &rows {
            let case = format!("{} on {row}", family.label);
            assert_reported_missing(
                &router,
                &case,
                region,
                "GET",
                &format!("{}{arn}", family.read),
                None,
                &(family.read_sentence)(arn),
            )
            .await;
        }

        // A read writes nothing: the configurations the rows did not name still answer.
        for arn in &stored[1..] {
            let case = format!("{}: the configurations left standing", family.label);
            let (status, read) =
                call(&router, REGION, "GET", &format!("{}{arn}", family.read), None).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200, got {status} with {read}"
            );
        }
    }
}

/// RULE's boundary: the SAME absent ARN sent through a call that MUTATES a distribution
/// configuration names the kind that ARN identifies instead, so the sentence follows the route
/// rather than the ARN.
#[tokio::test]
async fn a_call_that_mutates_a_configuration_names_the_kind_its_arn_identifies() {
    let router = emulator();
    let absent = arn_of(DISTRIBUTION, REGION, "absent-for-the-mutations");
    let expected = kind_sentence("DistributionConfiguration", &absent);

    // (case, method, uri, body) — every route that mutates the configuration the ARN names, or
    // writes its tags.
    let rows: Vec<(&str, &str, String, Option<Value>)> = vec![
        (
            "the delete of a distribution configuration nothing created",
            "DELETE",
            format!("/DeleteDistributionConfiguration?distributionConfigurationArn={absent}"),
            None,
        ),
        (
            "the update of a distribution configuration nothing created",
            "PUT",
            "/UpdateDistributionConfiguration".to_string(),
            Some(json!({
                "distributionConfigurationArn": absent,
                "clientToken": "update-the-absent-one",
                "distributions": [{ "region": REGION, "amiDistributionConfiguration": {} }],
            })),
        ),
    ];

    for (case, method, uri, body) in rows {
        assert_reported_missing(
            &router,
            case,
            REGION,
            method,
            &uri,
            body.as_ref(),
            &expected,
        )
        .await;
    }
}
