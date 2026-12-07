// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for WHERE a resolved container image path sends the client that
//! follows it: the REGISTRY component of `DeployedImage$ResolvedImage`.
//!
//! The RULE under test, over a TABLE of references rather than one recorded call:
//!
//! > `DeployedImage$ResolvedImage` is "The specific digest path of the image hosted in this
//! > `ProductionVariant`", in the `registry/repository[@digest]` form `DeployedImage`
//! > documents a resolution takes
//! > (`smithy_query(query="shape",shape="DeployedImage")`). A client reads it as an address:
//! > it splits the path on the first `/`, DIALS what is ahead of that `/` and asks it for the
//! > repository at the digest. So the registry component names the registry that HOSTS the
//! > image for this deployment — which, for an image registry this emulator stands in for, is
//! > the authority Amazon ECR of THIS emulator publishes that registry at
//! > (`Repository$repositoryUri`, "You can use this URI for container image `push` and `pull`
//! > operations"), never a host AWS serves; the repository and the `@digest` are kept, because
//! > they name the image, and the path the caller wrote is reported beside it as
//! > `SpecifiedImage` ("The image path you specified when you created the model").
//!
//! The rows span what the rule generalises over: WHOSE Amazon ECR registry the reference
//! addresses (the caller's own, another account's, and an account AWS publishes SageMaker's
//! containers from), which Region's registry it addresses and whether that is the Region the
//! request is signed for, the zone the registry host sits in, how the reference names the
//! image inside the repository (a tag, no tag at all, a pinned digest), whether the repository
//! is namespaced, and the references that address no registry this emulator stands in for (a
//! registry that is no Amazon ECR registry, and a bare repository naming no registry at all),
//! which are reported exactly as they resolved.
//!
//! What every assertion compares the published authority against is the address Amazon ECR
//! ITSELF publishes a repository of that registry at, read back over that service's own API on
//! the SAME engine — so this suite states the rule as "one registry, one address, whichever
//! service reports it" rather than comparing against a value it composed, and the Amazon ECR
//! suites own the assertion that the emulator answers a registry request at that address. A
//! registry Amazon ECR has published no socket for is published at the endpoint this emulator
//! answers registry requests at for every registry it holds, which that service reports as the
//! registry URL a `docker login` is pointed at (`AuthorizationData$proxyEndpoint`), and the last
//! test below reads it from there.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>` and Amazon
//! ECR's own target form, `awsJson1_1`) through the same `MultiServiceRouter` the production
//! router assembles, with both services mounted on ONE engine.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The canonical account id every emulator ARN carries (`engine::EMULATOR_ACCOUNT_ID`), which
/// is the account whose Amazon ECR registry this emulator serves.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// A digest in the form `ImageDigest` carries, for the row that PINS the image it names.
const PINNED_DIGEST: &str =
    "sha256:2222222222222222222222222222222222222222222222222222222222222222";

/// SageMaker and Amazon ECR on ONE shared engine: the registry a reference addresses, the
/// digest it resolves to and the address that registry is published at all belong to that
/// registry's store, so a push, a resolution and a published address have to meet in one
/// engine.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These tests exercise handler behaviour, not SigV4; a request below carries a
        // credential scope only so the Region is the one it names.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_sagemaker_sagemaker::EmulatedService::new(Arc::clone(&engine)),
        );
        router.register_service(
            service_com_amazonaws_ecr_amazonec2containerregistry_v20150921::EmulatedService::new(
                engine,
            ),
        );
        Self { router }
    }

    /// One call on an `awsJson1_1` target, signed for `region`, with whatever it answered.
    async fn call(
        &self,
        region: &str,
        service: &str,
        target: &str,
        body: &Value,
    ) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", target)
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/{service}/\
                     aws4_request, SignedHeaders=host;x-amz-target, Signature=not-verified"
                ),
            )
            .body(bytes::Bytes::from(body.to_string()))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// One SageMaker call in `region` that must be served.
    async fn sagemaker(&self, case: &str, region: &str, target: &str, body: &Value) -> Value {
        let (status, answered) = self
            .call(region, "sagemaker", &format!("SageMaker.{target}"), body)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from {target} in {region}, got {status} with \
             {answered}"
        );
        answered
    }

    /// One Amazon ECR call in `region`, over that service's own target form.
    async fn ecr(&self, region: &str, operation: &str, body: &Value) -> (u16, Value) {
        self.call(
            region,
            "ecr",
            &format!("AmazonEC2ContainerRegistry_V20150921.{operation}"),
            body,
        )
        .await
    }

    /// The authority Amazon ECR publishes a repository of the registry this account owns in
    /// `region` at, read off `Repository$repositoryUri` — the value a container client splits
    /// on the first `/` and dials.
    ///
    /// Asked of that service's OWN API, so what the assertions compare against is the address
    /// the registry publishes rather than anything this suite composed. Creating a repository
    /// is how a client learns the address of its registry, and it is what makes that registry
    /// publish one at all; which repository it is does not change the address, since one
    /// registry is published at one address.
    async fn published_registry_authority(&self, case: &str, region: &str) -> String {
        let (status, created) = self
            .ecr(
                region,
                "CreateRepository",
                &json!({ "repositoryName": "published-address-probe" }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the probe repository in {region} must be created, got {status} \
             with {created}"
        );
        let uri = created
            .pointer("/repository/repositoryUri")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: expected a repositoryUri, got {created}"));
        uri.split_once('/')
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected <authority>/<repository>, got {uri:?}")
            })
            .0
            .to_string()
    }

    /// The endpoint Amazon ECR answers THIS caller's registry requests at, read off the
    /// registry URL a `docker login` is pointed at (`AuthorizationData$proxyEndpoint`, "The
    /// Amazon ECR registry URL format is `https://aws_account_id.dkr.ecr.region.amazonaws.com`"
    /// — on this emulator, an address it answers on) with its scheme removed.
    ///
    /// The address that service publishes a registry at when it has opened no socket of its
    /// own for it: it answers for every registry it holds, so it is also what a resolved path
    /// into such a registry has to carry. Asked of that service's own API, and asking does not
    /// publish a registry.
    async fn login_registry_endpoint(&self, case: &str, region: &str) -> String {
        let (status, answered) = self
            .ecr(region, "GetAuthorizationToken", &json!({}))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the login endpoint in {region} must be served, got {status} with \
             {answered}"
        );
        let url = answered
            .pointer("/authorizationData/0/proxyEndpoint")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: expected a proxyEndpoint, got {answered}"));
        url.split_once("://")
            .map_or(url, |(_scheme, authority)| authority)
            .trim_end_matches('/')
            .to_string()
    }

    /// Push a manifest to `repository` of `region`'s registry under `tag` through Amazon ECR's
    /// OWN `CreateRepository`/`PutImage`, and answer the manifest digest that registry minted.
    ///
    /// The manifest declares no layer and no configuration blob, so the push needs no layer
    /// upload behind it.
    async fn push_image(&self, case: &str, region: &str, repository: &str, tag: &str) -> String {
        let manifest = json!({
            "schemaVersion": 2,
            "mediaType": "application/vnd.docker.distribution.manifest.v2+json",
            "layers": [],
            "annotations": { "org.opencontainers.image.ref.name": repository },
        })
        .to_string();
        let (status, created) = self
            .ecr(region, "CreateRepository", &json!({ "repositoryName": repository }))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the repository {repository} must be created, got {status} with \
             {created}"
        );
        let (status, pushed) = self
            .ecr(
                region,
                "PutImage",
                &json!({
                    "repositoryName": repository,
                    "imageTag": tag,
                    "imageManifest": manifest,
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the push of {repository}:{tag} must be served, got {status} with \
             {pushed}"
        );
        pushed
            .pointer("/image/imageId/imageDigest")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: expected a pushed digest, got {pushed}"))
            .to_string()
    }

    /// Host `image` on an endpoint and answer its first variant's first `DeployedImages` entry:
    /// a model around that one container image, an endpoint config naming it and an endpoint,
    /// all in `region`, then `DescribeEndpoint`.
    async fn deployed_image(&self, case: &str, region: &str, name: &str, image: &str) -> Value {
        self.sagemaker(
            case,
            region,
            "CreateModel",
            &json!({ "ModelName": name, "PrimaryContainer": { "Image": image } }),
        )
        .await;
        self.sagemaker(
            case,
            region,
            "CreateEndpointConfig",
            &json!({
                "EndpointConfigName": name,
                "ProductionVariants": [{
                    "VariantName": "AllTraffic",
                    "ModelName": name,
                    "InstanceType": "ml.m5.large",
                    "InitialInstanceCount": 1,
                }],
            }),
        )
        .await;
        self.sagemaker(
            case,
            region,
            "CreateEndpoint",
            &json!({ "EndpointName": name, "EndpointConfigName": name }),
        )
        .await;
        let described = self
            .sagemaker(case, region, "DescribeEndpoint", &json!({ "EndpointName": name }))
            .await;
        described
            .pointer("/ProductionVariants/0/DeployedImages/0")
            .cloned()
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected a DeployedImages entry in {described}")
            })
    }
}

/// Whether `digest` is in the form every reported image digest carries — the `ImageDigest`
/// shape's modelled pattern (`smithy_query(query="shape",shape="ImageDigest")`:
/// `^[Ss][Hh][Aa]256:[0-9a-fA-F]{64}$`).
fn is_image_digest(digest: &str) -> bool {
    match digest.split_once(':') {
        Some((algorithm, hex)) => {
            algorithm.eq_ignore_ascii_case("sha256")
                && hex.len() == 64
                && hex.chars().all(|digit| digit.is_ascii_hexdigit())
        }
        None => false,
    }
}

/// A resolved image path read the way a container client reads one: the authority it DIALS, the
/// repository it then asks for, and the digest that repository is pinned to.
///
/// Written here independently of the service's own reading of a reference, so what the
/// assertions compare against is not the code under test. A path whose first component names no
/// host carries no authority at all, which is what a bare repository resolves to.
fn followed(case: &str, resolved: &str) -> (Option<String>, String, String) {
    let (repository, digest) = resolved.rsplit_once('@').unwrap_or_else(|| {
        panic!("case {case:?}: expected <repository>@<digest>, got {resolved:?}")
    });
    match repository.split_once('/') {
        Some((authority, path)) if names_a_host(authority) => (
            Some(authority.to_string()),
            path.to_string(),
            digest.to_string(),
        ),
        _ => (None, repository.to_string(), digest.to_string()),
    }
}

/// Whether the first component of a path is a REGISTRY, which is the published image-reference
/// grammar's own rule: it carries a `.` or a `:`, or it is `localhost`.
fn names_a_host(component: &str) -> bool {
    component.contains('.') || component.contains(':') || component == "localhost"
}

/// The repository a reference names, without the `:tag` or `@digest` qualifying its last
/// component and without the registry it addresses: the path a client asks the registry for.
fn repository_asked_for(image: &str) -> String {
    let path = match image.split_once('/') {
        Some((authority, path)) if names_a_host(authority) => path,
        _ => image,
    };
    let (prefix, last) = match path.rsplit_once('/') {
        Some((prefix, last)) => (format!("{prefix}/"), last),
        None => (String::new(), path),
    };
    let repository = last.split_once(['@', ':']).map_or(last, |(name, _)| name);
    format!("{prefix}{repository}")
}

/// Whether `authority` sits in a zone AWS serves its own endpoints in, read through the tree's
/// own reading of one (`service_common::data_plane_addressing::addresses_an_aws_endpoint`): no
/// address this emulator publishes may, because a client following such a name leaves the
/// emulator for real AWS.
fn addresses_aws(authority: &str) -> bool {
    service_common::data_plane_addressing::addresses_an_aws_endpoint(authority)
}

/// One row of the table: a reference a model is created around, and WHERE the resolved path it
/// is reported as has to be published.
struct Row {
    /// What this row varies, named in every assertion it makes.
    case: &'static str,
    /// The Region every call of the row is signed for.
    region: &'static str,
    /// The Region of the registry the reference ADDRESSES, whose published address the
    /// resolved path has to carry — and `None` for a reference addressing no registry this
    /// emulator stands in for, whose resolved path keeps the registry component as written.
    registry_region: Option<&'static str>,
    /// The reference the model's container names.
    image: String,
    /// The digest the resolved path has to be pinned to, where the row's reference fixes it —
    /// a reference that pins a digest names the image by it.
    digest: Option<&'static str>,
}

/// The references the rule is asserted over (the module docs state what the rows span).
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the caller's own registry in the Region the request is signed for",
            region: "us-east-1",
            registry_region: Some("us-east-1"),
            image: format!("{ACCOUNT}.dkr.ecr.us-east-1.amazonaws.com/inference:1"),
            digest: None,
        },
        Row {
            case: "the caller's own registry in ANOTHER Region",
            region: "us-east-1",
            registry_region: Some("us-west-2"),
            image: format!("{ACCOUNT}.dkr.ecr.us-west-2.amazonaws.com/inference:1"),
            digest: None,
        },
        Row {
            case: "a registry AWS publishes a built-in algorithm's image from",
            region: "us-west-2",
            registry_region: Some("us-west-2"),
            image: "433757028032.dkr.ecr.us-west-2.amazonaws.com/xgboost:1".to_string(),
            digest: None,
        },
        Row {
            case: "another account's registry, a namespaced repository pinned by a digest",
            region: "eu-west-1",
            registry_region: Some("eu-west-1"),
            image: format!(
                "210987654321.dkr.ecr.eu-west-1.amazonaws.com/team/inference@{PINNED_DIGEST}"
            ),
            digest: Some(PINNED_DIGEST),
        },
        Row {
            case: "a repository named with no tag at all",
            region: "ap-southeast-2",
            registry_region: Some("ap-southeast-2"),
            image: format!("{ACCOUNT}.dkr.ecr.ap-southeast-2.amazonaws.com/inference"),
            digest: None,
        },
        Row {
            case: "a registry host in another partition's zone",
            region: "cn-north-1",
            registry_region: Some("cn-north-1"),
            image: format!("{ACCOUNT}.dkr.ecr.cn-north-1.amazonaws.com.cn/inference:1"),
            digest: None,
        },
        Row {
            case: "a registry that is no Amazon ECR registry",
            region: "us-east-1",
            registry_region: None,
            image: "registry.example.com:5000/team/inference:v1.2".to_string(),
            digest: None,
        },
        Row {
            case: "a bare repository naming no registry at all",
            region: "us-east-1",
            registry_region: None,
            image: "inference:latest".to_string(),
            digest: None,
        },
    ]
}

/// RULE: the resolved path a deployed image is reported as names the repository and digest of
/// the image, published under the authority THIS emulator serves the addressed registry at —
/// the same authority Amazon ECR publishes that registry's repositories at, and never a host
/// AWS serves — while a reference addressing no registry this emulator stands in for is
/// reported exactly as it resolved.
#[tokio::test]
async fn a_deployed_image_is_published_in_a_registry_this_emulator_serves() {
    for (index, row) in rows().into_iter().enumerate() {
        let Row {
            case,
            region,
            registry_region,
            image,
            digest,
        } = row;
        let emulator = Emulator::new();
        // The registry the reference addresses is published by Amazon ECR before the model is
        // created, exactly as a client learns where its registry is before naming an image in
        // it; what the published path has to carry is that same address.
        let published = match registry_region {
            Some(registry_region) => Some(
                emulator
                    .published_registry_authority(case, registry_region)
                    .await,
            ),
            None => None,
        };
        let name = format!("served-registry-{index}");
        let deployed = emulator.deployed_image(case, region, &name, &image).await;

        // The path the caller wrote is echoed, whatever the resolution published.
        assert_eq!(
            deployed.get("SpecifiedImage").and_then(Value::as_str),
            Some(image.as_str()),
            "case {case:?}: expected SpecifiedImage {image:?}, got {deployed}"
        );
        let resolved = deployed
            .get("ResolvedImage")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: expected a ResolvedImage, got {deployed}"));
        let (authority, repository, reported) = followed(case, resolved);

        // The repository and the digest name the IMAGE, so they survive the publication.
        assert_eq!(
            repository,
            repository_asked_for(&image),
            "case {case:?}: expected the repository {:?} of {image:?} in {resolved:?}, got \
             {repository:?}",
            repository_asked_for(&image)
        );
        assert!(
            is_image_digest(&reported),
            "case {case:?}: expected a sha256 digest in {resolved:?}, got {reported:?}"
        );
        if let Some(pinned) = digest {
            assert_eq!(
                reported, pinned,
                "case {case:?}: a reference pinning a digest names the image by it, got \
                 {resolved:?}"
            );
        }

        match (registry_region, published) {
            (Some(registry_region), Some(published)) => {
                assert_eq!(
                    authority.as_deref(),
                    Some(published.as_str()),
                    "case {case:?}: expected the address Amazon ECR publishes the registry of \
                     {registry_region} at ({published:?}) in {resolved:?}, got {authority:?}"
                );
                assert!(
                    !addresses_aws(&published),
                    "case {case:?}: a published registry must not sit in a zone AWS serves, \
                     got {published:?} in {resolved:?}"
                );
            }
            _ => {
                let written = image.split_once('/').map(|(authority, _)| authority);
                let written = written.filter(|authority| names_a_host(authority));
                assert_eq!(
                    authority.as_deref(),
                    written,
                    "case {case:?}: a reference addressing no registry this emulator serves \
                     keeps the registry it names, got {resolved:?}"
                );
            }
        }
    }
}

/// RULE: the published path leads back to the image the registry HOLDS — it carries the
/// address that registry is published at and the digest that registry minted — so the two
/// spellings of one reference, the address a client was handed and the host AWS publishes,
/// resolve to the SAME published path.
#[tokio::test]
async fn the_published_path_names_the_image_the_registry_holds() {
    let case = "an image pushed to this emulator's own registry";
    let region = "us-east-1";
    let repository = "held-inference";
    let emulator = Emulator::new();
    let pushed = emulator.push_image(case, region, repository, "1").await;
    assert!(
        is_image_digest(&pushed),
        "case {case:?}: the registry must mint a sha256 digest, got {pushed:?}"
    );
    let published = emulator.published_registry_authority(case, region).await;
    let expected = format!("{published}/{repository}@{pushed}");

    // Two spellings of the one reference: the address Amazon ECR handed the client that pushed
    // the image, and the host AWS publishes that registry under.
    let references = [
        ("the address the registry published", format!("{published}/{repository}:1")),
        (
            "the host AWS publishes the registry under",
            format!("{ACCOUNT}.dkr.ecr.{region}.amazonaws.com/{repository}:1"),
        ),
    ];
    for (spelling, image) in references {
        let case = format!("{case}, named by {spelling}");
        let name = format!("held-{}", spelling.replace(' ', "-"));
        let deployed = emulator.deployed_image(&case, region, &name, &image).await;
        assert_eq!(
            deployed.get("ResolvedImage").and_then(Value::as_str),
            Some(expected.as_str()),
            "case {case:?}: expected the published path {expected:?}, got {deployed}"
        );
    }
}

/// RULE: a registry Amazon ECR has opened no socket of its own for is published at the
/// endpoint this emulator answers registry requests at for every registry it holds — the one
/// address such a caller is known to reach — so a resolved path into it is still a path a
/// client can follow without leaving the emulator.
#[tokio::test]
async fn a_registry_with_no_socket_is_published_at_the_endpoint_this_emulator_answers_at() {
    let case = "a registry nothing has published a socket for";
    let region = "us-west-2";
    let emulator = Emulator::new();
    // Nothing has created a repository in this Region's registry, so that registry has no
    // socket of its own; the address it is published at is the endpoint Amazon ECR answers
    // this caller's registry requests at, which is what a `docker login` is pointed at.
    let endpoint = emulator.login_registry_endpoint(case, region).await;
    assert!(
        !addresses_aws(&endpoint),
        "case {case:?}: the endpoint this emulator answers at must not sit in a zone AWS \
         serves, got {endpoint:?}"
    );
    let image = "433757028032.dkr.ecr.us-west-2.amazonaws.com/xgboost:1";
    let deployed = emulator
        .deployed_image(case, region, "unpublished-registry", image)
        .await;
    let resolved = deployed
        .get("ResolvedImage")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a ResolvedImage, got {deployed}"));
    let (authority, repository, reported) = followed(case, resolved);
    assert_eq!(
        authority.as_deref(),
        Some(endpoint.as_str()),
        "case {case:?}: expected the endpoint this emulator answers registry requests at \
         ({endpoint:?}) in {resolved:?}, got {authority:?}"
    );
    assert_eq!(
        repository, "xgboost",
        "case {case:?}: expected the repository the reference names in {resolved:?}, got \
         {repository:?}"
    );
    assert!(
        is_image_digest(&reported),
        "case {case:?}: expected a sha256 digest in {resolved:?}, got {reported:?}"
    );
}

/// RULE: the same publication holds wherever a deployed image is reported — an inference
/// component's own container reports its image at the address this emulator serves the
/// addressed registry at, exactly as a production variant does.
#[tokio::test]
async fn an_inference_component_publishes_its_image_in_a_served_registry() {
    let case = "an inference component carrying its own container";
    let region = "us-east-1";
    let emulator = Emulator::new();
    let image = format!("{ACCOUNT}.dkr.ecr.{region}.amazonaws.com/component:3");
    // Published before the component is created, as a client learns where its registry is
    // before naming an image in it.
    let published = emulator.published_registry_authority(case, region).await;
    emulator
        .sagemaker(
            case,
            region,
            "CreateEndpointConfig",
            &json!({
                "EndpointConfigName": "component-config",
                "ProductionVariants": [{
                    "VariantName": "AllTraffic",
                    "InstanceType": "ml.m5.large",
                    "InitialInstanceCount": 1,
                }],
            }),
        )
        .await;
    emulator
        .sagemaker(
            case,
            region,
            "CreateEndpoint",
            &json!({
                "EndpointName": "component-endpoint",
                "EndpointConfigName": "component-config",
            }),
        )
        .await;
    emulator
        .sagemaker(
            case,
            region,
            "CreateInferenceComponent",
            &json!({
                "InferenceComponentName": "image-component",
                "EndpointName": "component-endpoint",
                "VariantName": "AllTraffic",
                "Specification": {
                    "Container": { "Image": image },
                    "ComputeResourceRequirements": { "MinMemoryRequiredInMb": 1024 },
                },
                "RuntimeConfig": { "CopyCount": 1 },
            }),
        )
        .await;

    let described = emulator
        .sagemaker(
            case,
            region,
            "DescribeInferenceComponent",
            &json!({ "InferenceComponentName": "image-component" }),
        )
        .await;
    let deployed = described
        .pointer("/Specification/Container/DeployedImage")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a DeployedImage in {described}"));
    assert_eq!(
        deployed.get("SpecifiedImage").and_then(Value::as_str),
        Some(image.as_str()),
        "case {case:?}: expected SpecifiedImage {image:?}, got {deployed}"
    );
    let resolved = deployed
        .get("ResolvedImage")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a ResolvedImage, got {deployed}"));
    let (authority, repository, reported) = followed(case, resolved);
    assert_eq!(
        authority.as_deref(),
        Some(published.as_str()),
        "case {case:?}: expected the address Amazon ECR publishes this registry at \
         ({published:?}) in {resolved:?}, got {authority:?}"
    );
    assert_eq!(
        repository, "component",
        "case {case:?}: expected the repository the reference names in {resolved:?}, got \
         {repository:?}"
    );
    assert!(
        is_image_digest(&reported),
        "case {case:?}: expected a sha256 digest in {resolved:?}, got {reported:?}"
    );
}
