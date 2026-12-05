// SPDX-License-Identifier: CC0-1.0

//! Importing a published Lambda function version as a Greengrass V2 component version,
//! across the two services that own the two halves of it.
//!
//! `greengrassv2:CreateComponentVersion` takes either an `inlineRecipe` or a
//! `lambdaFunction`, which names "the ARN of the Lambda function. The ARN must include the
//! version of the function to import. You can't use version aliases like `$LATEST`"
//! (`LambdaFunctionRecipeSource$lambdaArn`). The second form carries no recipe: the service
//! WRITES one from the function version the ARN names — a function that is a record of
//! Lambda, not of Greengrass — so this import is only observable because both services are
//! mounted on one emulator, which is what `core/router` ships.
//!
//! The rule these rows pin: **an import resolves `lambdaArn` to one published version in the
//! service that owns Lambda functions and publishes a component version whose recipe is
//! derived from what that service reports — `ComponentName` and `ComponentVersion` from the
//! request, else the function's name and its version as the semantic version
//! `<function version>.0.0`; `ComponentType` `aws.greengrass.lambda`; `ComponentSource` the
//! ARN that was imported; `ComponentDescription` the version's own; the function's handler
//! and runtime in the recipe's `Lifecycle.setenv`; and one artifact per manifest carrying the
//! `SHA-256` digest that service computed over the version's deployment package — and the
//! version reaches `DEPLOYABLE`. An ARN that names no published version of a function that
//! service holds is refused `400 ValidationException` with the sentence naming the value the
//! request carried, and stores nothing.**
//!
//! The rows differ along what the rule generalises over: which function is imported (two,
//! with different names, handlers, runtimes and deployment packages), which of its versions
//! (its first and its second, with different descriptions and one carrying none at all),
//! whether the request overrides the component's name, its version or its platforms, and
//! each way an ARN names no published version — a version number nobody published, a
//! function nobody created, an unqualified ARN, the unpublished version, an alias, and a
//! value that is no ARN at all.

use std::sync::Arc;

use aws_smithy_types::base64;
use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The account every emulated ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// The Region every request here is signed for, and so the Region of every ARN minted for
/// one.
const REGION: &str = "us-east-1";

/// The signing names this suite signs for, which is how the router picks the service that
/// serves each request.
const GREENGRASS: &str = "greengrass";
const LAMBDA: &str = "lambda";

/// An execution role ARN satisfying the Lambda control plane's modelled `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The two functions this suite imports from. They differ in the punctuation a function name
/// takes (hyphens and underscores, which is what `CreateFunctionRequest$FunctionName`'s own
/// pattern admits), in handler and runtime — which is what the derived recipe's environment
/// carries — and in their deployment packages, so the digest a recipe declares cannot be
/// right for both by accident.
const FIRST_FUNCTION: &str = "order-intake";
const FIRST_HANDLER: &str = "app.handler";
const FIRST_RUNTIME: &str = "python3.11";
const FIRST_PACKAGE: &[u8] = b"the first function's deployment package";

const SECOND_FUNCTION: &str = "fleet_telemetry";
const SECOND_HANDLER: &str = "index.main";
const SECOND_RUNTIME: &str = "nodejs20.x";
const SECOND_PACKAGE: &[u8] = b"the second function's deployment package, which differs";

/// The descriptions the first function's two published versions are published with. The
/// second function's one version is published with none, which is the row that pins what a
/// recipe says about the description such a version reports.
const FIRST_VERSION_DESCRIPTION: &str = "the first published version";
const SECOND_VERSION_DESCRIPTION: &str = "the second published version";

/// The component type IoT Greengrass assigns a component it generated from a Lambda
/// function, and the digest algorithm an artifact of such a component names.
const LAMBDA_COMPONENT_TYPE: &str = "aws.greengrass.lambda";
const ARTIFACT_ALGORITHM: &str = "SHA-256";

/// The component state a validated component version reaches.
const DEPLOYABLE: &str = "DEPLOYABLE";

/// The emulator as it is ASSEMBLED, on one engine: the function the import resolves is the
/// one Lambda's own readers report.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // These rows exercise handler behaviour, not request signing: each call carries a
    // credential scope so the router can name the target service.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` whose credential scope names `signing_name`, which is what routes
/// the request.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// Dispatch one `restJson1` request as it arrives on the wire, answering its status and the
/// document it carries.
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", &host)
        .header("authorization", authorization(signing_name));
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let payload = body.map_or_else(Bytes::new, |value| Bytes::from(value.to_string()));
    let response = Box::pin(
        router.dispatch(
            builder
                .body(payload)
                .expect("the test request is well formed"),
        ),
    )
    .await;
    let status = response.status().as_u16();
    let body = response.into_body();
    (
        status,
        serde_json::from_slice(&body).unwrap_or_else(|_| {
            Value::String(String::from_utf8_lossy(&body).into_owned())
        }),
    )
}

/// One call on the Lambda control plane's surface.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    call(router, LAMBDA, method, path, body).await
}

/// One call on the Greengrass V2 surface.
async fn greengrass(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    call(router, GREENGRASS, method, path, body).await
}

/// A string member of an answered document, addressed by JSON pointer.
fn text(document: &Value, pointer: &str) -> String {
    document
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The error code an answered refusal carries.
fn error_code(document: &Value) -> String {
    text(document, "/__type")
}

/// One published Lambda function version, as that service reported it when it was published.
#[derive(Debug, Clone)]
struct Published {
    /// The function's name.
    function: String,
    /// The handler it names and the runtime it runs on.
    handler: String,
    runtime: String,
    /// The published version number.
    version: String,
    /// The description the version carries, as that service reports it — which is the empty
    /// one for a version published without any.
    description: String,
    /// The digest that service computed over the version's deployment package.
    code_sha256: String,
}

impl Published {
    /// The ARN of this published version, which is what an import names.
    fn arn(&self) -> String {
        format!(
            "arn:aws:lambda:{REGION}:{ACCOUNT}:function:{}:{}",
            self.function, self.version
        )
    }
}

/// `lambda:CreateFunction` for one of the functions above.
async fn create_function(
    router: &MultiServiceRouter,
    name: &str,
    handler: &str,
    runtime: &str,
    package: &[u8],
) {
    // The function RUNS AS the role the create names, and this suite mounts IAM beside
    // Lambda — so that role has to be one this account's IAM holds, as it is in an account
    // where the client provisioned it (see
    // `crate::lambda_execution_role_trust::given_execution_role`).
    crate::lambda_execution_role_trust::given_execution_role(router, name, ROLE).await;
    let (status, created) = lambda(
        router,
        "POST",
        "/2015-03-31/functions",
        Some(&json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": runtime,
            "Handler": handler,
            "Code": { "ZipFile": base64::encode(package) },
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup: CreateFunction({name:?}) must answer 201, got {status} {created}"
    );
}

/// `lambda:PublishVersion`, optionally overriding the version's description — "a description
/// for the version to override the description in the function configuration".
async fn publish_version(
    router: &MultiServiceRouter,
    name: &str,
    handler: &str,
    runtime: &str,
    description: Option<&str>,
) -> Published {
    let body = match description {
        Some(description) => json!({ "Description": description }),
        None => json!({}),
    };
    let (status, published) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{name}/versions"),
        Some(&body),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup: PublishVersion({name:?}) must answer 201, got {status} {published}"
    );
    let version = text(&published, "/Version");
    assert!(
        !version.is_empty() && version.bytes().all(|byte| byte.is_ascii_digit()),
        "setup: PublishVersion({name:?}) must answer a published version number, got \
         {published}"
    );
    let code_sha256 = text(&published, "/CodeSha256");
    assert!(
        !code_sha256.is_empty(),
        "setup: PublishVersion({name:?}) must report the package's digest, got {published}"
    );
    Published {
        function: name.to_string(),
        handler: handler.to_string(),
        runtime: runtime.to_string(),
        version,
        // Read back from that service's own answer rather than from what was asked for: the
        // description a derived recipe carries is the one the OWNING service reports.
        description: text(&published, "/Description"),
        code_sha256,
    }
}

/// The published versions every row below reads: the first function's two versions, each with
/// its own description, and the second function's one version, which carries none.
async fn published_versions(router: &MultiServiceRouter) -> Vec<Published> {
    create_function(
        router,
        FIRST_FUNCTION,
        FIRST_HANDLER,
        FIRST_RUNTIME,
        FIRST_PACKAGE,
    )
    .await;
    create_function(
        router,
        SECOND_FUNCTION,
        SECOND_HANDLER,
        SECOND_RUNTIME,
        SECOND_PACKAGE,
    )
    .await;
    vec![
        publish_version(
            router,
            FIRST_FUNCTION,
            FIRST_HANDLER,
            FIRST_RUNTIME,
            Some(FIRST_VERSION_DESCRIPTION),
        )
        .await,
        publish_version(
            router,
            FIRST_FUNCTION,
            FIRST_HANDLER,
            FIRST_RUNTIME,
            Some(SECOND_VERSION_DESCRIPTION),
        )
        .await,
        publish_version(router, SECOND_FUNCTION, SECOND_HANDLER, SECOND_RUNTIME, None).await,
    ]
}

/// `greengrassv2:CreateComponentVersion` from a Lambda function version.
async fn import(router: &MultiServiceRouter, source: &Value, tags: Option<&Value>) -> (u16, Value) {
    let mut request = json!({ "lambdaFunction": source });
    if let Some(tags) = tags {
        request["tags"] = tags.clone();
    }
    greengrass(
        router,
        "POST",
        "/greengrass/v2/createComponentVersion",
        Some(&request),
    )
    .await
}

/// An ARN as a client percent-encodes a non-greedy `@httpLabel`: both separators it carries
/// are encoded, so a value holding either stays ONE path segment.
fn label(arn: &str) -> String {
    arn.replace(':', "%3A").replace('/', "%2F")
}

/// The component-version ARN this emulator mints for `name`@`version`.
fn version_arn(name: &str, version: &str) -> String {
    format!("arn:aws:greengrass:{REGION}:{ACCOUNT}:components:{name}:versions:{version}")
}

/// The name-level component ARN `ListComponentVersions` takes.
fn component_arn(name: &str) -> String {
    format!("arn:aws:greengrass:{REGION}:{ACCOUNT}:components:{name}")
}

/// The recipe `GetComponent` answers for one component version, as the JSON document it is
/// stored as.
async fn stored_recipe(router: &MultiServiceRouter, arn: &str) -> Value {
    let (status, answered) = greengrass(
        router,
        "GET",
        &format!(
            "/greengrass/v2/components/{}?recipeOutputFormat=JSON",
            label(arn)
        ),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "GetComponent({arn:?}) must answer 200, got {status} {answered}"
    );
    let document = base64::decode(text(&answered, "/recipe")).unwrap_or_default();
    serde_json::from_slice(&document).unwrap_or_else(|_| {
        panic!(
            "GetComponent({arn:?}) must answer a JSON recipe, got {:?}",
            String::from_utf8_lossy(&document)
        )
    })
}

/// Every version listed under one component name.
async fn listed_versions(router: &MultiServiceRouter, name: &str) -> Vec<String> {
    let (status, listed) = greengrass(
        router,
        "GET",
        &format!(
            "/greengrass/v2/components/{}/versions",
            label(&component_arn(name))
        ),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "ListComponentVersions({name:?}) must answer 200, got {status} {listed}"
    );
    let mut versions: Vec<String> = listed["componentVersions"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| text(entry, "/componentVersion"))
                .collect()
        })
        .unwrap_or_default();
    versions.sort();
    versions
}

/// One import row: what the request states beside the ARN, and the component name and version
/// the import must publish.
struct Row {
    case: &'static str,
    /// Which published version this row imports, by index into [`published_versions`].
    published: usize,
    /// The `componentName` the request states, when it states one.
    component_name: Option<&'static str>,
    /// The `componentVersion` the request states, when it states one.
    component_version: Option<&'static str>,
    /// The `componentPlatforms` the request states, when it states any.
    platforms: Option<&'static str>,
}

/// The imports, differing along what the rule generalises over: which function and which of
/// its versions is imported, and which of the request's own overrides are stated.
const ROWS: &[Row] = &[
    Row {
        case: "the second published version of a function, with no overrides",
        published: 1,
        component_name: None,
        component_version: None,
        platforms: None,
    },
    Row {
        case: "the first published version of the same function",
        published: 0,
        component_name: None,
        component_version: None,
        platforms: None,
    },
    Row {
        case: "a version of another function, published with no description of its own",
        published: 2,
        component_name: None,
        component_version: None,
        platforms: None,
    },
    Row {
        case: "the component name the request states",
        published: 1,
        component_name: Some("com.example.OrderIntake"),
        component_version: None,
        platforms: None,
    },
    Row {
        case: "the component name and version the request states, with its own platforms",
        published: 2,
        component_name: Some("com.example.Telemetry"),
        component_version: Some("9.4.2"),
        platforms: Some("Linux arm64"),
    },
];

#[tokio::test]
async fn a_published_lambda_version_is_imported_as_a_lambda_component() {
    let router = emulator();
    let versions = published_versions(&router).await;

    for row in ROWS {
        let published = &versions[row.published];
        let arn = published.arn();
        let mut source = json!({ "lambdaArn": arn });
        if let Some(name) = row.component_name {
            source["componentName"] = json!(name);
        }
        if let Some(version) = row.component_version {
            source["componentVersion"] = json!(version);
        }
        if let Some(platform) = row.platforms {
            source["componentPlatforms"] =
                json!([{ "name": platform, "attributes": { "os": "linux", "architecture": "arm64" } }]);
        }
        let tags = json!({ "imported-from": published.function.clone() });
        let (status, created) = import(&router, &source, Some(&tags)).await;
        assert_eq!(
            status, 201,
            "case {:?}: the import must answer 201, got {status} {created}",
            row.case
        );

        let expected_name = row
            .component_name
            .map_or_else(|| published.function.clone(), str::to_string);
        let expected_version = row
            .component_version
            .map_or_else(|| format!("{}.0.0", published.version), str::to_string);
        assert_eq!(
            (
                text(&created, "/componentName"),
                text(&created, "/componentVersion")
            ),
            (expected_name.clone(), expected_version.clone()),
            "case {:?}: expected the component {expected_name:?} at {expected_version:?}, got \
             {created}",
            row.case
        );
        let minted = version_arn(&expected_name, &expected_version);
        assert_eq!(
            text(&created, "/arn"),
            minted,
            "case {:?}: expected the component-version ARN {minted:?}, got {created}",
            row.case
        );

        // The version the import published is the one a later read reports, and it is
        // validated by then.
        let (status, described) = greengrass(
            &router,
            "GET",
            &format!("/greengrass/v2/components/{}/metadata", label(&minted)),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: DescribeComponent must answer 200, got {status} {described}",
            row.case
        );
        assert_eq!(
            text(&described, "/status/componentState"),
            DEPLOYABLE,
            "case {:?}: expected the imported version to be {DEPLOYABLE}, got {described}",
            row.case
        );

        // The recipe the import WROTE, read back through GetComponent: every fact in it
        // comes from the function version the ARN named or from the request.
        let recipe = stored_recipe(&router, &minted).await;
        let mut expected: Vec<(&str, String)> = vec![
            ("/ComponentName", expected_name.clone()),
            ("/ComponentVersion", expected_version.clone()),
            ("/ComponentType", LAMBDA_COMPONENT_TYPE.to_string()),
            ("/ComponentSource", arn.clone()),
            (
                "/Lifecycle/setenv/AWS_GREENGRASS_LAMBDA_FUNCTION_HANDLER",
                published.handler.clone(),
            ),
            (
                "/Lifecycle/setenv/AWS_GREENGRASS_LAMBDA_RUNTIME",
                published.runtime.clone(),
            ),
            (
                "/Manifests/0/Artifacts/0/Algorithm",
                ARTIFACT_ALGORITHM.to_string(),
            ),
            (
                "/Manifests/0/Artifacts/0/Digest",
                published.code_sha256.clone(),
            ),
            ("/ComponentDescription", published.description.clone()),
        ];
        match row.platforms {
            // A request that states platforms gets one manifest per platform, carrying the
            // name and the attributes it stated.
            Some(platform) => {
                expected.push(("/Manifests/0/Platform/name", platform.to_string()));
                expected.push(("/Manifests/0/Platform/architecture", "arm64".to_string()));
            }
            // "IoT Greengrass currently supports Lambda functions on only Linux core
            // devices", which is the one platform a request that states none gets.
            None => expected.push(("/Manifests/0/Platform/os", "linux".to_string())),
        }
        for (pointer, value) in expected {
            let found = text(&recipe, pointer);
            assert_eq!(
                found, value,
                "case {:?}: expected {pointer} to be {value:?}, got {found:?} in {recipe}",
                row.case
            );
        }

        // The tags the import asked for belong to the version it published.
        let (status, listed) = greengrass(
            &router,
            "GET",
            &format!("/tags/{}", label(&minted)),
            None,
        )
        .await;
        assert_eq!(
            (status, listed["tags"].clone()),
            (200, tags.clone()),
            "case {:?}: expected the imported version to carry {tags}, got {status} {listed}",
            row.case
        );
    }
}

#[tokio::test]
async fn an_arn_that_names_no_published_version_is_refused_and_stores_nothing() {
    let router = emulator();
    let versions = published_versions(&router).await;

    // One import that MUST succeed, so the refusals below are read against a component the
    // service really holds versions of.
    let imported = &versions[2];
    let (status, created) = import(&router, &json!({ "lambdaArn": imported.arn() }), None).await;
    assert_eq!(
        status, 201,
        "setup: importing {:?} must answer 201, got {status} {created}",
        imported.arn()
    );

    let unqualified = format!(
        "arn:aws:lambda:{REGION}:{ACCOUNT}:function:{}",
        imported.function
    );
    // Every way an ARN can name no published version of a function this account holds.
    let rows: Vec<(&str, String)> = vec![
        (
            "a version number nobody published",
            format!("{unqualified}:9"),
        ),
        (
            "a function nobody created",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:never-created:1"),
        ),
        (
            "a published version of another Region",
            format!(
                "arn:aws:lambda:eu-west-1:{ACCOUNT}:function:{}:{}",
                imported.function, imported.version
            ),
        ),
        ("an unqualified function ARN", unqualified.clone()),
        (
            "the unpublished version",
            format!("{unqualified}:$LATEST"),
        ),
        ("an alias rather than a version", format!("{unqualified}:live")),
        (
            "another resource of that service",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:layer:shared:1"),
        ),
        ("a value that is not an ARN at all", imported.function.clone()),
    ];
    for (case, lambda_arn) in rows {
        let (status, refused) = import(&router, &json!({ "lambdaArn": lambda_arn }), None).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for {lambda_arn:?}, got {status} {refused}"
        );
        assert!(
            error_code(&refused).contains("ValidationException"),
            "case {case:?}: expected ValidationException, got {}",
            error_code(&refused)
        );
        assert_eq!(
            text(&refused, "/message"),
            format!(
                "Invalid Input: Validation Error: \
                 {{{lambda_arn}=No corresponding Lambda function found for specified ARN}}"
            ),
            "case {case:?}: expected the refusal to state the ARN the request carried, got \
             {refused}"
        );
    }

    // Every refusal stored nothing: the component the one successful import published lists
    // exactly that version, and the function names the refusals used hold no component at
    // all.
    let listed = listed_versions(&router, &imported.function).await;
    let expected = vec![format!("{}.0.0", imported.version)];
    assert_eq!(
        listed, expected,
        "case \"after the refusals\": expected exactly {expected:?}, got {listed:?}"
    );
    for absent in ["never-created", "shared"] {
        let listed = listed_versions(&router, absent).await;
        assert!(
            listed.is_empty(),
            "case \"after the refusals\": {absent:?} must hold no component version, got \
             {listed:?}"
        );
    }
}
