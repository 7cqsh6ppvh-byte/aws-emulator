// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the sentence a CONFIGURATION READ carries when the ARN it is
//! addressed by resolves to nothing, against the sentence the routes that resolve a resource
//! their request REQUIRED carry.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is what a
//! signed AWS SDK request observes.
//!
//! The rule under test: a configuration read — the route whose whole subject is one
//! configuration's own ARN, `GetDistributionConfiguration` and `GetInfrastructureConfiguration`
//! (`smithy_query(query="operation",operation="GetDistributionConfiguration,GetInfrastructureConfiguration")`
//! shows each taking one required `@httpQuery` ARN and nothing else) — reports an ARN the
//! calling Region resolves to nothing with the not-found error this service models
//! (`ResourceNotFoundException`, HTTP 404,
//! `smithy_query(query="shape",shape="ResourceNotFoundException")`), and the sentence it carries
//! is the one that ROUTE's own recorded answer gives it: the INFRASTRUCTURE configuration's read
//! quotes the ARN and names no kind, "The resource ARN '<arn>' was not found.", while the
//! DISTRIBUTION configuration's read names the kind its ARN identifies, "The following required
//! resource '<Kind>' cannot be found: '<arn>'." — the sentence every other route of this service
//! carries too, for a resource some request REQUIRED a reference to, which the boundary test
//! pins.
//!
//! The rows span what the rule generalises over: which configuration family the ARN names, the
//! form of the configuration name it carries (one character, hyphens, underscores and digits, a
//! long name), the account field it carries (the modelled `DistributionConfigurationArn` and
//! `InfrastructureConfigurationArn` patterns both admit a 12-digit account or the literal `aws`,
//! `smithy_query(query="shape",shape="DistributionConfigurationArn,InfrastructureConfigurationArn")`),
//! the Region inside the ARN, and why the ARN resolves to nothing (never created, deleted, a name
//! that only resembles a stored one, a stored configuration reached through another Region's
//! endpoint).

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region a row signs for unless it says otherwise; the ARNs it creates carry it.
const REGION: &str = "us-west-2";

/// A second Region, for the rows that reach a stored configuration from another endpoint.
const OTHER_REGION: &str = "eu-west-1";

/// The canonical emulator account (`engine::EMULATOR_ACCOUNT_ID`) every minted ARN carries.
const ACCOUNT: &str = "000000000000";

/// The fixed text that opens the sentence a configuration read carries, up to the ARN it quotes.
/// Spelled out here rather than taken from the crate, so a reworded refusal fails.
const ARN_SENTENCE_HEAD: &str = "The resource ARN '";

/// The fixed text that closes that sentence after the ARN.
const ARN_SENTENCE_TAIL: &str = "' was not found.";

/// A build component document: one `build` phase, all the component the boundary rows need.
const BUILD_DOCUMENT: &str = "name: HelloWorld\nschemaVersion: 1.0\nphases:\n  - name: build\n    steps:\n      - name: Greet\n        action: ExecuteBash\n        inputs:\n          commands:\n            - echo hello\n";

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

/// Percent-encode one path segment, as an AWS SDK encodes a NON-greedy `@httpLabel`: the `:` and
/// `/` of an ARN travel as `%3A` and `%2F`, so the whole ARN stays ONE segment.
fn encode_label(value: &str) -> String {
    percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC).to_string()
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

/// The text one member of an answer carries.
fn text(case: &str, body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected text in {member} of {body}"))
        .to_string()
}

/// Assert one call was refused as the modelled not-found error carrying `expected`, and answer
/// the message it carried.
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
    let actual = text(case, &answer, "message");
    assert_eq!(
        actual, expected,
        "case {case:?}: expected the message {expected:?}, got {actual:?}"
    );
    actual
}

/// The whole sentence a configuration read has to carry for `arn`.
fn arn_sentence(arn: &str) -> String {
    format!("{ARN_SENTENCE_HEAD}{arn}{ARN_SENTENCE_TAIL}")
}

/// The whole sentence a call that had to resolve a REQUIRED reference has to carry.
fn kind_sentence(kind: &str, identifier: &str) -> String {
    format!("The following required resource '{kind}' cannot be found: '{identifier}'.")
}

/// The body a `CreateDistributionConfiguration` of `name` carries in `region`: one target Region
/// with the AMI settings that are the least a distribution entry may carry.
fn distribution_body(region: &str, name: &str) -> Value {
    json!({
        "name": name,
        "clientToken": format!("dist-{region}-{name}"),
        "distributions": [{ "region": region, "amiDistributionConfiguration": {} }],
    })
}

/// The body a `CreateInfrastructureConfiguration` of `name` carries in `region`: the name, a
/// token of its own and the instance profile the model requires.
fn infrastructure_body(region: &str, name: &str) -> Value {
    json!({
        "name": name,
        "clientToken": format!("infra-{region}-{name}"),
        "instanceProfileName": "EC2InstanceProfileForImageBuilder",
    })
}

/// One configuration family: how one is created, read and deleted, and the resource type its ARN
/// carries as the modelled ARN patterns spell it.
#[derive(Clone, Copy)]
struct Family {
    /// What this family is, named in the case of every row about it.
    label: &'static str,
    /// The resource type field of an ARN of this family.
    resource: &'static str,
    /// The create that stores one.
    create: &'static str,
    /// The body that create carries, for a Region and a name.
    body: fn(&str, &str) -> Value,
    /// The output member the create answers the minted ARN in.
    minted: &'static str,
    /// The read under test, up to the ARN it takes in its query string.
    read: &'static str,
    /// The delete that clears one, up to the ARN it takes in its query string.
    delete: &'static str,
    /// The kind this family's own READ names in its not-found sentence, where that route is
    /// recorded naming one, and `None` where it is recorded quoting the ARN alone.
    read_kind: Option<&'static str>,
}

impl Family {
    /// The whole sentence this family's own READ has to carry for `arn`: the one recorded for
    /// THAT route — the kind-naming sentence for the distribution configuration, as every other
    /// route of that family carries, and the ARN quoted by itself for the infrastructure
    /// configuration.
    fn read_sentence(self, arn: &str) -> String {
        match self.read_kind {
            Some(kind) => kind_sentence(kind, arn),
            None => arn_sentence(arn),
        }
    }
}

/// The distribution configuration, as the model addresses it.
const DISTRIBUTION: Family = Family {
    label: "the distribution configuration",
    resource: "distribution-configuration",
    create: "/CreateDistributionConfiguration",
    body: distribution_body,
    minted: "distributionConfigurationArn",
    read: "/GetDistributionConfiguration?distributionConfigurationArn=",
    delete: "/DeleteDistributionConfiguration?distributionConfigurationArn=",
    read_kind: Some("DistributionConfiguration"),
};

/// The infrastructure configuration, as the model addresses it.
const INFRASTRUCTURE: Family = Family {
    label: "the infrastructure configuration",
    resource: "infrastructure-configuration",
    create: "/CreateInfrastructureConfiguration",
    body: infrastructure_body,
    minted: "infrastructureConfigurationArn",
    read: "/GetInfrastructureConfiguration?infrastructureConfigurationArn=",
    delete: "/DeleteInfrastructureConfiguration?infrastructureConfigurationArn=",
    read_kind: None,
};

/// The ARN a configuration of `family` named `name` carries in `region` under `account`.
fn arn_of(family: Family, region: &str, account: &str, name: &str) -> String {
    format!(
        "arn:aws:imagebuilder:{region}:{account}:{}/{name}",
        family.resource
    )
}

/// Store one configuration of `family` in `region`, answering the ARN it minted.
async fn create(router: &MultiServiceRouter, family: Family, region: &str, name: &str) -> String {
    let case = format!("create {} {name} in {region}", family.label);
    let body = (family.body)(region, name);
    let (status, answer) = call_in(router, region, "PUT", family.create, Some(&body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {answer}"
    );
    text(&case, &answer, family.minted)
}

/// RULE: the read of either configuration family reports an ARN the calling Region resolves to
/// nothing under the sentence its own route carries, whatever form the ARN takes and whatever the
/// reason it resolves to nothing — and the ARN is that sentence's ONLY variable part.
#[tokio::test]
async fn a_configuration_read_reports_an_unresolvable_arn_in_its_routes_sentence() {
    for family in [DISTRIBUTION, INFRASTRUCTURE] {
        let router = emulator();

        // One stored configuration per name form the modelled pattern admits, each read back, so
        // every row below reports what is absent rather than a store this suite broke.
        let mut stored = Vec::new();
        for name in ["kept-one", "kept_two_2", "k33"] {
            let arn = create(&router, family, REGION, name).await;
            let case = format!("{} {name} read back after its create", family.label);
            let (status, read) =
                call_in(&router, REGION, "GET", &format!("{}{arn}", family.read), None).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200, got {status} with {read}"
            );
            stored.push(arn);
        }

        // One that WAS stored and then deleted, so a row reads an ARN that resolved a moment ago.
        let deleted = create(&router, family, REGION, "stored-then-deleted").await;
        let case = format!("the delete that clears {}", family.label);
        let (status, cleared) = call_in(
            &router,
            REGION,
            "DELETE",
            &format!("{}{deleted}", family.delete),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {cleared}"
        );

        // (row, the Region the read is signed for, the ARN it names)
        let rows: Vec<(&str, &str, String)> = vec![
            ("a configuration that was deleted", REGION, deleted),
            (
                "a hyphenated name nothing created",
                REGION,
                arn_of(family, REGION, ACCOUNT, "absent-configuration"),
            ),
            (
                "a name of underscores and digits nothing created",
                REGION,
                arn_of(family, REGION, ACCOUNT, "absent_2_config_7"),
            ),
            (
                "a one-character name nothing created",
                REGION,
                arn_of(family, REGION, ACCOUNT, "k"),
            ),
            (
                "a long name nothing created",
                REGION,
                arn_of(
                    family,
                    REGION,
                    ACCOUNT,
                    "absent-configuration-with-a-much-longer-generated-name-0123456789",
                ),
            ),
            (
                "a name that only resembles a stored one",
                REGION,
                arn_of(family, REGION, ACCOUNT, "kept-one-2"),
            ),
            (
                "the account field's service-owned alternative",
                REGION,
                arn_of(family, REGION, "aws", "absent-service-owned"),
            ),
            (
                "a name of another Region nothing created",
                REGION,
                arn_of(family, OTHER_REGION, ACCOUNT, "k33"),
            ),
            (
                "a stored configuration read through another Region's endpoint",
                OTHER_REGION,
                stored[1].clone(),
            ),
        ];

        // Each row's sentence, kept so the fixed text can be compared across them.
        let mut sentences = Vec::new();
        for (row, region, arn) in &rows {
            let case = format!("{} on {row}", family.label);
            let sentence = assert_reports_missing(
                &router,
                &case,
                region,
                "GET",
                &format!("{}{arn}", family.read),
                None,
                &family.read_sentence(arn),
            )
            .await;
            sentences.push(sentence);
        }

        // Two rows differ in the ARN alone, so their sentences differ in the ARN alone: strip
        // each ARN out and what is left is one and the same fixed text.
        for (index, (row, _, arn)) in rows.iter().enumerate() {
            let case = format!("{} on {row}", family.label);
            let skeleton = sentences[index].replace(arn.as_str(), "<arn>");
            let expected = family.read_sentence("<arn>");
            assert_eq!(
                skeleton, expected,
                "case {case:?}: expected the fixed text {expected:?}, got {skeleton:?}"
            );
        }

        // A read is a read: the configurations the rows did not name still answer, and asking
        // again for an absent one answers the same sentence rather than a different one.
        for arn in &stored[1..] {
            let case = format!("{} {arn} left standing", family.label);
            let (status, read) =
                call_in(&router, REGION, "GET", &format!("{}{arn}", family.read), None).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200, got {status} with {read}"
            );
        }
        let repeated = arn_of(family, REGION, ACCOUNT, "absent-configuration");
        assert_reports_missing(
            &router,
            &format!("{}: the same absent ARN read twice", family.label),
            REGION,
            "GET",
            &format!("{}{repeated}", family.read),
            None,
            &family.read_sentence(&repeated),
        )
        .await;
    }
}

/// RULE's boundary: the kind-naming sentence reports a resource some request REQUIRED a reference
/// to — a mutation of a configuration, a tagging write on one, or a create that had to resolve
/// one — and the reads of the versioned families keep it too, so the ARN-only sentence belongs to
/// the INFRASTRUCTURE configuration's own read rather than to every call that mentions a
/// configuration.
#[tokio::test]
async fn a_required_reference_that_resolves_to_nothing_names_its_kind() {
    let router = emulator();

    // The resources the rows need beside the absent ones, so each refusal is about the ARN the
    // row names rather than about the request's other members.
    let component = create_component(&router, "boundary-component").await;
    let stored_distribution = create(&router, DISTRIBUTION, REGION, "boundary-dist").await;

    let absent_distribution = arn_of(DISTRIBUTION, REGION, ACCOUNT, "absent-dist");
    let absent_infrastructure = arn_of(INFRASTRUCTURE, REGION, ACCOUNT, "absent-infra");
    let absent_component =
        format!("arn:aws:imagebuilder:{REGION}:{ACCOUNT}:component/absent-component/1.0.0/1");

    // One call whose request REQUIRED a reference that resolves to nothing.
    struct Reference {
        /// What this row is, named in every assertion it makes.
        case: &'static str,
        /// The HTTP method the modelled operation binds.
        method: &'static str,
        /// The request target, the identifier included where the operation takes it in the URI.
        uri: String,
        /// The request body, for an operation that takes the identifier in one.
        body: Option<Value>,
        /// The resource-type token the sentence has to name.
        kind: &'static str,
        /// The identifier the sentence has to quote, verbatim as the request carried it.
        identifier: String,
    }

    let rows: Vec<Reference> = vec![
        Reference {
            case: "a delete of a distribution configuration nothing created",
            method: "DELETE",
            uri: format!("{}{absent_distribution}", DISTRIBUTION.delete),
            body: None,
            kind: "DistributionConfiguration",
            identifier: absent_distribution.clone(),
        },
        Reference {
            case: "an update of a distribution configuration nothing created",
            method: "PUT",
            uri: "/UpdateDistributionConfiguration".to_string(),
            body: Some(json!({
                "distributionConfigurationArn": absent_distribution,
                "clientToken": "boundary-update-dist",
                "distributions": [{ "region": REGION, "amiDistributionConfiguration": {} }],
            })),
            kind: "DistributionConfiguration",
            identifier: absent_distribution.clone(),
        },
        Reference {
            case: "a tagging write naming a distribution configuration nothing created",
            method: "POST",
            uri: format!("/tags/{}", encode_label(&absent_distribution)),
            body: Some(json!({ "tags": { "owner": "platform" } })),
            kind: "DistributionConfiguration",
            identifier: absent_distribution.clone(),
        },
        Reference {
            case: "a tagging write naming an infrastructure configuration nothing created",
            method: "POST",
            uri: format!("/tags/{}", encode_label(&absent_infrastructure)),
            body: Some(json!({ "tags": { "owner": "platform" } })),
            kind: "InfrastructureConfiguration",
            identifier: absent_infrastructure.clone(),
        },
        Reference {
            case: "a read of a component build version nothing created",
            method: "GET",
            uri: format!("/GetComponent?componentBuildVersionArn={absent_component}"),
            body: None,
            kind: "Component",
            identifier: absent_component.clone(),
        },
        Reference {
            case: "a create resolving a component reference that reaches nothing",
            method: "PUT",
            uri: "/CreateImageRecipe".to_string(),
            body: Some(json!({
                "name": "boundary-recipe",
                "semanticVersion": "1.0.0",
                "parentImage": "ami-0123456789abcdef0",
                "clientToken": "boundary-recipe-token",
                "components": [{ "componentArn": absent_component }],
            })),
            kind: "Component",
            identifier: absent_component.clone(),
        },
    ];

    for row in &rows {
        assert_reports_missing(
            &router,
            row.case,
            REGION,
            row.method,
            &row.uri,
            row.body.as_ref(),
            &kind_sentence(row.kind, &row.identifier),
        )
        .await;
    }

    // Nothing the boundary rows named that DOES exist was touched by them.
    for (case, uri) in [
        (
            "the stored component",
            format!("/GetComponent?componentBuildVersionArn={component}"),
        ),
        (
            "the stored distribution configuration",
            format!("{}{stored_distribution}", DISTRIBUTION.read),
        ),
    ] {
        let (status, read) = call_in(&router, REGION, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {read}"
        );
    }
}

/// `CreateComponent` for one build version of `name`, answering its build version ARN.
async fn create_component(router: &MultiServiceRouter, name: &str) -> String {
    let body = json!({
        "name": name,
        "semanticVersion": "1.0.0",
        "platform": "Linux",
        "clientToken": format!("component-{name}"),
        "data": BUILD_DOCUMENT,
    });
    let case = format!("create the component {name}");
    let (status, answer) = call_in(router, REGION, "PUT", "/CreateComponent", Some(&body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {answer}"
    );
    text(&case, &answer, "componentBuildVersionArn")
}
