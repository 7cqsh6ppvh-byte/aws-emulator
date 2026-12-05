// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for what every route of the DISTRIBUTION configuration family answers
//! an ARN the calling Region resolves nothing under — a configuration that was created and then
//! deleted among them.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is what a
//! signed AWS SDK request observes.
//!
//! The rule under test: a call that resolves one of this service's ARNs to nothing in the
//! calling Region is refused with the error the model defines for a resource the service does
//! not hold (`ResourceNotFoundException`, HTTP 404; the shape carries one `message` member and
//! no text, `smithy_query(query="shape",shape="ResourceNotFoundException")`), and WHICH of this
//! service's two not-found sentences the refusal carries is a fact of the ROUTE that performed
//! the lookup, not of the request's shape nor of why the ARN resolves to nothing. Every route of
//! the distribution-configuration family — its read (`GetDistributionConfiguration`), its update
//! (`UpdateDistributionConfiguration`), its delete and a tagging write on it — reports the
//! configuration as the required resource it is, naming the kind its ARN identifies: "The
//! following required resource 'DistributionConfiguration' cannot be found: '<arn>'.", whose
//! only variable part is the ARN as the request carried it. The two routes of this service
//! recorded quoting the ARN by itself, "The resource ARN '<arn>' was not found.", are the sibling
//! INFRASTRUCTURE configuration's own read and its own delete, which the boundary test pins
//! beside the kind-naming reads of the other families.
//!
//! The rows span what the rule generalises over: why the ARN resolves to nothing (nothing ever
//! created it, it was created and deleted, it was created, updated and then deleted, it was
//! created with no target Region at all and deleted, it is a stored configuration reached
//! through another Region's endpoint), the form of the configuration name the modelled pattern
//! admits (`DistributionConfigurationArn` is
//! `^arn:aws[^:]*:imagebuilder:[^:]+:(?:[0-9]{12}|aws):distribution-configuration/[a-z0-9-_]+$`,
//! `smithy_query(query="shape",shape="DistributionConfigurationArn")`), the account field that
//! pattern admits (a 12-digit account or the literal `aws`), and which route of the family looks
//! the configuration up.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The ARN the tagging routes take in their URI path travels percent-encoded, through the one
// helper this suite's siblings already share for it.
use crate::untag_resource::encode_label;

/// The Region a call is signed for unless a row says otherwise.
const REGION: &str = "us-west-2";

/// A second Region, so a stored configuration can be asked for through another endpoint and a
/// distribution can name a target Region of its own.
const OTHER_REGION: &str = "eu-west-1";

/// The canonical emulator account (`engine::EMULATOR_ACCOUNT_ID`) every minted ARN carries.
const ACCOUNT: &str = "000000000000";

/// The sentence a resource of this service is reported missing in, naming the kind its ARN
/// identifies. Spelled out here rather than taken from the crate, so a reworded refusal fails.
fn kind_sentence(kind: &str, arn: &str) -> String {
    format!("The following required resource '{kind}' cannot be found: '{arn}'.")
}

/// The sentence the two routes recorded quoting the ARN alone carry.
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
/// folded into the body as `__type` and the header and the body are read as one.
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

/// The error code a refusal carries, read from the folded `__type`.
fn error_code(case: &str, body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected an error shape, got {body}"))
        .rsplit(['#', '/'])
        .next()
        .expect("a non-empty error type")
        .to_string()
}

/// The `message` an answer carries.
fn error_message(case: &str, body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a message in {body}"))
        .to_string()
}

/// Assert one call is refused as a resource this service does not hold, carrying `expected`,
/// and answer the message it carried.
async fn assert_reports_missing(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
    expected: &str,
) -> String {
    let (status, answer) = call_in(router, region, method, uri, body).await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected HTTP 404, got {status} with {answer}"
    );
    let code = error_code(case, &answer);
    assert_eq!(
        code, "ResourceNotFoundException",
        "case {case:?}: expected ResourceNotFoundException, got {code:?} with {answer}"
    );
    let actual = error_message(case, &answer);
    assert_eq!(
        actual, expected,
        "case {case:?}: expected the message {expected:?}, got {actual:?}"
    );
    actual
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

/// `GET /GetDistributionConfiguration` for `arn`.
fn distribution_read(arn: &str) -> String {
    format!("/GetDistributionConfiguration?distributionConfigurationArn={arn}")
}

/// `DELETE /DeleteDistributionConfiguration` for `arn`.
fn distribution_delete(arn: &str) -> String {
    format!("/DeleteDistributionConfiguration?distributionConfigurationArn={arn}")
}

/// The body an `UpdateDistributionConfiguration` of `arn` carries: the ARN, one target Region
/// and an idempotency token inside the modelled bound, so what a row observes is the lookup
/// rather than a constraint refusal.
fn update_body(arn: &str, token: &str) -> Value {
    json!({
        "distributionConfigurationArn": arn,
        "clientToken": token,
        "distributions": [entry(REGION)],
    })
}

/// Store one distribution configuration named `name` in `region` with `distributions`,
/// answering the ARN it minted.
async fn create_distribution(
    router: &MultiServiceRouter,
    region: &str,
    name: &str,
    distributions: Value,
) -> String {
    let case = format!("create the distribution configuration {name} in {region}");
    let body = json!({
        "name": name,
        "clientToken": format!("create-{region}-{name}"),
        "distributions": distributions,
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
    answer
        .get("distributionConfigurationArn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected the minted ARN in {answer}"))
        .to_string()
}

/// Read `arn` back and require the configuration to be there, so a row that follows reports
/// what is absent rather than a store the suite broke.
async fn assert_reads_back(router: &MultiServiceRouter, case: &str, region: &str, arn: &str) {
    let (status, answer) = call_in(router, region, "GET", &distribution_read(arn), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {answer}"
    );
}

/// Every route of the distribution-configuration family that looks one up, as (the route's
/// name, method, target, body). Each update carries an idempotency token of its own, so what a
/// row observes is the lookup rather than a replay of an earlier request.
fn family_routes(arn: &str) -> Vec<(&'static str, &'static str, String, Option<Value>)> {
    let name = arn.rsplit('/').next().unwrap_or(arn);
    vec![
        (
            "GetDistributionConfiguration",
            "GET",
            distribution_read(arn),
            None,
        ),
        (
            "UpdateDistributionConfiguration",
            "PUT",
            "/UpdateDistributionConfiguration".to_string(),
            Some(update_body(arn, &format!("update-{name}"))),
        ),
        (
            "DeleteDistributionConfiguration",
            "DELETE",
            distribution_delete(arn),
            None,
        ),
        (
            "TagResource",
            "POST",
            format!("/tags/{}", encode_label(arn)),
            Some(json!({ "tags": { "owner": "platform" } })),
        ),
    ]
}

/// RULE: every route of the distribution-configuration family reports an ARN the calling Region
/// resolves nothing under by naming the kind that ARN identifies, whatever the reason it
/// resolves to nothing and whatever form the ARN takes — and the ARN is the sentence's only
/// variable part.
#[tokio::test]
async fn every_distribution_configuration_route_names_the_kind_of_an_arn_it_cannot_resolve() {
    let router = emulator();

    // Three configurations that are created, read back and then deleted, so their rows ask for
    // an ARN that resolved a moment earlier: one plain, one whose distributions list an update
    // replaced with a second target Region, and one created with no target Region at all.
    let deleted = create_distribution(&router, REGION, "dead-one", json!([entry(REGION)])).await;
    assert_reads_back(&router, "the configuration dead-one", REGION, &deleted).await;

    let updated = create_distribution(&router, REGION, "dead_two_2", json!([entry(REGION)])).await;
    let case = "the update that adds a second target Region";
    let (status, answer) = call_in(
        &router,
        REGION,
        "PUT",
        "/UpdateDistributionConfiguration",
        Some(&json!({
            "distributionConfigurationArn": updated,
            "clientToken": "update-before-the-delete",
            "distributions": [entry(REGION), entry(OTHER_REGION)],
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {answer}"
    );
    assert_reads_back(&router, "the configuration dead_two_2", REGION, &updated).await;

    let empty = create_distribution(&router, REGION, "d33", json!([])).await;
    assert_reads_back(&router, "the configuration d33", REGION, &empty).await;

    for arn in [&deleted, &updated, &empty] {
        let case = format!("the delete that clears {arn}");
        let (status, answer) =
            call_in(&router, REGION, "DELETE", &distribution_delete(arn), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {answer}"
        );
    }

    // One configuration left standing, so the row that reaches it through another Region's
    // endpoint asks for an ARN this service does hold — in another Region.
    let standing =
        create_distribution(&router, REGION, "standing-one", json!([entry(REGION)])).await;

    // (row, the Region the calls are signed for, the ARN they name)
    let rows: Vec<(&str, &str, String)> = vec![
        ("a configuration that was created and deleted", REGION, deleted),
        (
            "a configuration that was created, updated and deleted",
            REGION,
            updated,
        ),
        (
            "a configuration created with no target Region and deleted",
            REGION,
            empty,
        ),
        (
            "a one-character name nothing created",
            REGION,
            distribution_arn(REGION, ACCOUNT, "k"),
        ),
        (
            "the account field's service-owned alternative",
            REGION,
            distribution_arn(REGION, "aws", "absent-service-owned"),
        ),
        (
            "a stored configuration reached through another Region's endpoint",
            OTHER_REGION,
            standing.clone(),
        ),
    ];

    for (row, region, arn) in &rows {
        let expected = kind_sentence("DistributionConfiguration", arn);
        for (operation, method, uri, body) in family_routes(arn) {
            let case = format!("{operation} on {row}");
            let message = assert_reports_missing(
                &router,
                &case,
                region,
                method,
                &uri,
                body.as_ref(),
                &expected,
            )
            .await;

            // Two rows differ in the ARN alone, so their sentences differ in the ARN alone:
            // strip the ARN out and what is left is one and the same fixed text.
            let skeleton = message.replace(arn.as_str(), "<arn>");
            let fixed = kind_sentence("DistributionConfiguration", "<arn>");
            assert_eq!(
                skeleton, fixed,
                "case {case:?}: expected the fixed text {fixed:?}, got {skeleton:?}"
            );
        }
    }

    // Nothing above wrote anything: the configuration left standing still answers its own
    // Region, and the same dead ARN read again carries the same sentence.
    assert_reads_back(
        &router,
        "the configuration left standing",
        REGION,
        &standing,
    )
    .await;
    let (_, _, repeated) = &rows[0];
    let expected = kind_sentence("DistributionConfiguration", repeated);
    assert_reports_missing(
        &router,
        "the same dead ARN read again",
        REGION,
        "GET",
        &distribution_read(repeated),
        None,
        &expected,
    )
    .await;
}

/// One route that reports a missing resource by naming the kind its ARN identifies: how to
/// send it, and what it has to name.
struct KindNamingRoute {
    /// What this row is, named in every assertion it makes.
    case: &'static str,
    /// The HTTP method the modelled operation binds.
    method: &'static str,
    /// The request target, the ARN included where the operation takes it in the URI.
    uri: String,
    /// The request body, for an operation that takes the ARN in one.
    body: Option<Value>,
    /// The kind the sentence has to name.
    kind: &'static str,
    /// The ARN the sentence has to quote, verbatim as the request carried it.
    arn: String,
}

/// RULE's boundary: the sentence follows the ROUTE, so the only routes that quote the ARN alone
/// are the INFRASTRUCTURE configuration's own read and its own delete — its update, a tagging
/// write on it and the reads of the other families all name the kind their ARN identifies.
#[tokio::test]
async fn only_the_infrastructure_configuration_read_and_delete_quote_the_arn_alone() {
    let router = emulator();

    let infrastructure =
        format!("arn:aws:imagebuilder:{REGION}:{ACCOUNT}:infrastructure-configuration/absent-infra");

    // (case, method, target, body) — the two routes recorded quoting the ARN alone.
    let arn_only: Vec<(&str, &str, String, Option<Value>)> = vec![
        (
            "the read of an infrastructure configuration nothing created",
            "GET",
            format!(
                "/GetInfrastructureConfiguration?infrastructureConfigurationArn={infrastructure}"
            ),
            None,
        ),
        (
            "the delete of an infrastructure configuration nothing created",
            "DELETE",
            format!(
                "/DeleteInfrastructureConfiguration?\
                 infrastructureConfigurationArn={infrastructure}"
            ),
            None,
        ),
    ];

    for (case, method, uri, body) in &arn_only {
        assert_reports_missing(
            &router,
            case,
            REGION,
            method,
            uri,
            body.as_ref(),
            &arn_sentence(&infrastructure),
        )
        .await;
    }

    // The routes that name a kind, one per other family this service mints an ARN for.
    let recipe = format!("arn:aws:imagebuilder:{REGION}:{ACCOUNT}:image-recipe/absent-recipe/1.0.0");
    let component =
        format!("arn:aws:imagebuilder:{REGION}:{ACCOUNT}:component/absent-component/1.0.0/1");
    let pipeline = format!("arn:aws:imagebuilder:{REGION}:{ACCOUNT}:image-pipeline/absent-pipeline");
    let kind_naming: Vec<KindNamingRoute> = vec![
        KindNamingRoute {
            case: "the update of an infrastructure configuration nothing created",
            method: "PUT",
            uri: "/UpdateInfrastructureConfiguration".to_string(),
            body: Some(json!({
                "infrastructureConfigurationArn": infrastructure,
                "clientToken": "update-the-absent-infra",
                "instanceProfileName": "EC2InstanceProfileForImageBuilder",
            })),
            kind: "InfrastructureConfiguration",
            arn: infrastructure.clone(),
        },
        KindNamingRoute {
            case: "a tagging write naming an infrastructure configuration nothing created",
            method: "POST",
            uri: format!("/tags/{}", encode_label(&infrastructure)),
            body: Some(json!({ "tags": { "owner": "platform" } })),
            kind: "InfrastructureConfiguration",
            arn: infrastructure.clone(),
        },
        KindNamingRoute {
            case: "the read of an image recipe nothing created",
            method: "GET",
            uri: format!("/GetImageRecipe?imageRecipeArn={recipe}"),
            body: None,
            kind: "ImageRecipe",
            arn: recipe.clone(),
        },
        KindNamingRoute {
            case: "the read of a component build version nothing created",
            method: "GET",
            uri: format!("/GetComponent?componentBuildVersionArn={component}"),
            body: None,
            kind: "Component",
            arn: component.clone(),
        },
        KindNamingRoute {
            case: "the read of an image pipeline nothing created",
            method: "GET",
            uri: format!("/GetImagePipeline?imagePipelineArn={pipeline}"),
            body: None,
            kind: "ImagePipeline",
            arn: pipeline.clone(),
        },
    ];

    for route in &kind_naming {
        assert_reports_missing(
            &router,
            route.case,
            REGION,
            route.method,
            &route.uri,
            route.body.as_ref(),
            &kind_sentence(route.kind, &route.arn),
        )
        .await;
    }
}
