// SPDX-License-Identifier: CC0-1.0

//! The container image a CloudFormation-deployed Amazon ECS task definition is read back with,
//! where the declaration derived it from the stack's own Amazon ECR repository.
//!
//! The rule under test: **the URI Amazon ECR publishes for a repository is the AUTHORITY this
//! emulator serves the registry that holds it at — that registry's own documented labels over
//! the zone and the port of its own socket — and every artifact derived from it carries that
//! authority unchanged, so a consumer
//! that splits the value on the first `/` reads the registry out of the labels ahead of the `/`,
//! RESOLVES them and reaches that
//! registry there.** `Repository$repositoryUri` is "The URI for the repository. You can
//! use this URI for container image `push` and `pull` operations", so the labels are the ones
//! AWS publishes for a registry (`aws_account_id.dkr.ecr.region.<zone>`, the
//! registry URL format `AuthorizationData$proxyEndpoint` documents) while the ZONE is one that
//! leads back to this process: AWS's own zone resolves at genuine Amazon
//! ECR and would take the next push out of the emulated environment carrying the credential its
//! `docker login` was issued, and a zone nothing on the machine a client runs on resolves leads
//! nowhere — the loopback zone RFC 6761 reserves for the interface this emulator's listeners are
//! bound on is what the labels are written over, with the port that socket answers on.
//!
//! What this suite reads is the consumer end of that rule, over the three crates a deployment
//! makes it pass through: CloudFormation creates the repository and resolves its
//! `RepositoryUri` attribute into `ContainerDefinition$image`, Amazon ECR authors the URI, and
//! Amazon ECS stores and reports the image of the revision the stack registered. A sibling
//! suite (`crate::ecr_repository_uri_is_a_registry_authority_for_its_consumers`) spans the
//! derivations a template can write; what is added here is the two properties a client that
//! HOLDS the described image depends on:
//!
//! * the registry the image belongs to is the one Amazon ECR reports beside the repository —
//!   the account `Repository$registryId` names and the Region `Repository$repositoryArn` names,
//!   at the very address the repository is published at — so a cross-account or cross-Region
//!   decision made on the image agrees with the registry's own records;
//! * that authority is one this registry's Docker Registry v2 plane answers at: the manifest
//!   pushed to the repository is served at the very address the image names, for the
//!   credential `GetAuthorizationToken` issued;
//! * and nothing of the address the emulator's own API is served at is in it: the same template
//!   deployed in the same Region on two emulators served on two different sockets reports the
//!   same repository and tag, each behind the address its own registry answers on.
//!
//! The rows differ along what the rule generalises over: the Region (and so the partition) the
//! stack deploys in, whether the template NAMES the repository or leaves the name to
//! CloudFormation, whether that name carries a namespace path, and the tag the declaration
//! appends to the attribute it read.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::{EndpointUrl, MultiServiceRouter};

use crate::query_wire::{form_encode, opt_element, outputs_of};

/// The account id this emulator mints every identity and every registry id from, which is the
/// account a repository's registry belongs to and the first label of the name that registry is
/// published under.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The two fixed labels every Amazon ECR registry name carries between the owning account's id
/// and the Region, as the registry URL format `AuthorizationData$proxyEndpoint` documents it
/// (`https://aws_account_id.dkr.ecr.region.amazonaws.com`). Spelled out here so a value that
/// lost them, or ordered them differently, fails these rows.
const REGISTRY_LABELS: [&str; 2] = ["dkr", "ecr"];

/// The DNS zone a resolver answers with the LOOPBACK interface — the interface the core binds
/// its listeners on — which RFC 6761 reserves `localhost` and every name under it for. Spelled
/// out here rather than imported, so an authority published in another zone fails these rows.
const LOOPBACK_ZONE: &str = "localhost";

/// The `X-Amz-Target` prefix each service's model fixes (Amazon ECR: service shape
/// `AmazonEC2ContainerRegistry_V20150921`, `sigv4Name: ecr`; Amazon ECS: service shape
/// `AmazonEC2ContainerServiceV20141113`, `sigv4Name: ecs`). Both speak awsJson1.1.
const ECR_TARGET_PREFIX: &str = "AmazonEC2ContainerRegistry_V20150921";
const ECS_TARGET_PREFIX: &str = "AmazonEC2ContainerServiceV20141113";

/// The media type a Docker v2 manifest is pushed and served under.
const DOCKER_V2_MANIFEST: &str = "application/vnd.docker.distribution.manifest.v2+json";

/// The media type of the config blob a Docker v2 manifest references.
const DOCKER_CONFIG_MEDIA_TYPE: &str = "application/vnd.docker.container.image.v1+json";

/// How a stack read waits for the deployment's clock-owed span to come due: look again, with a
/// deadline generous enough that a loaded host still reaches it.
const POLL_INTERVAL: Duration = Duration::from_millis(250);
const POLL_ATTEMPTS: usize = 160;

/// One deployment: where the emulator is served, the Region the stack is made in, what the
/// template declares and the tag the declaration appends to the attribute it read.
struct Row {
    case: &'static str,
    /// The address this emulator is SERVED at for this row, which is what
    /// `OperationContext::endpoint` reports and so the zone every name these services announce
    /// sits over.
    served_base: &'static str,
    region: &'static str,
    stack: &'static str,
    /// The repository name the template states, or `None` where CloudFormation generates it.
    repository_name: Option<&'static str>,
    family: &'static str,
    /// The tag the declaration appends to the repository's URI.
    tag: &'static str,
}

/// The rows: a commercial Region with a named repository, another partition's Region with a
/// namespaced name, and a Region where CloudFormation generates the name — each with a tag of
/// its own, and each served at an address of a different form.
const ROWS: &[Row] = &[
    Row {
        case: "a named repository, served on an IPv4 socket",
        served_base: "https://127.0.0.1:38081",
        region: "us-west-2",
        stack: "stack-image-named",
        repository_name: Some("stack-image-worker"),
        family: "stack-image-worker",
        tag: "latest",
    },
    Row {
        case: "a namespaced repository in another partition's Region, served on an IPv6 socket",
        served_base: "https://[::1]:38082",
        region: "cn-north-1",
        stack: "stack-image-namespaced",
        repository_name: Some("team/stack-image-worker"),
        family: "stack-image-namespaced",
        tag: "2026-01",
    },
    Row {
        case: "a repository CloudFormation names, served at a host an operator chose",
        served_base: "https://registry.emulator.test:8443",
        region: "eu-central-1",
        stack: "stack-image-generated",
        repository_name: None,
        family: "stack-image-generated",
        tag: "1.0",
    },
];

/// The emulator a row drives: CloudFormation, Amazon ECR and Amazon ECS on ONE engine, exactly
/// as `core/router/src/lib.rs` mounts them, SERVED at `served_base`. Request authentication is
/// off, as in every other suite here; the in-process callback CloudFormation makes signs its
/// request either way (the credential scope is what routes it).
fn build_router(served_base: &str) -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.set_url_base(
        EndpointUrl::parse(served_base)
            .unwrap_or_else(|| panic!("the base URL {served_base} must parse")),
    );
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_ecr_amazonec2containerregistry_v20150921::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which is
/// what routes the request and which Region it is made in. The signature is never checked:
/// this router runs with request authentication off.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire, in `region`.
async fn cloudformation(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    members: &[(&str, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation", region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Call one awsJson1.1 operation of the service `signing_name` routes to, in `region`, which
/// has to be served.
async fn json_rpc(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    signing_name: &str,
    target_prefix: &str,
    operation: &str,
    request: &Value,
) -> Value {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name, region))
        .body(Bytes::from(request.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let payload: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "case {case:?}: expected {signing_name} {operation} to answer 200, got {status} with \
         {payload}"
    );
    payload
}

/// One Amazon ECR call of `case`'s row.
async fn ecr(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    operation: &str,
    request: &Value,
) -> Value {
    json_rpc(
        router,
        case,
        region,
        "ecr",
        ECR_TARGET_PREFIX,
        operation,
        request,
    )
    .await
}

/// `GET <path>` at the registry address `authority`, presenting `token` the way a container
/// client presents a `docker login` credential (HTTP Basic, which is what an Amazon ECR
/// authorization token decodes to): the status and body a registry client would see.
async fn registry_get(
    router: &MultiServiceRouter,
    authority: &str,
    path: &str,
    token: &str,
    accept: &str,
) -> (u16, String) {
    let request = http::Request::builder()
        .method("GET")
        .uri(path)
        .header("host", authority)
        .header("accept", accept)
        .header("authorization", format!("Basic {token}"))
        .body(Bytes::new())
        .expect("a well-formed registry request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Read a stack until it reports a status no longer in progress, and answer that read's body.
async fn poll_to_terminal(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack: &str,
) -> String {
    let mut described = String::new();
    for _ in 0..POLL_ATTEMPTS {
        let (status, body) = cloudformation(
            router,
            region,
            "DescribeStacks",
            &[("StackName", stack.to_string())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with body {body}"
        );
        described = body;
        if !opt_element(&described, "StackStatus")
            .unwrap_or_default()
            .ends_with("_IN_PROGRESS")
        {
            break;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    described
}

/// The template a row deploys: the repository, and the revision whose container image is the
/// repository's own `RepositoryUri` attribute with the row's tag appended.
fn template(row: &Row) -> String {
    let mut repository = json!({ "Type": "AWS::ECR::Repository" });
    if let Some(name) = row.repository_name {
        repository["Properties"] = json!({ "RepositoryName": name });
    }
    json!({
        "Resources": {
            "Registry": repository,
            "Worker": {
                "Type": "AWS::ECS::TaskDefinition",
                "DependsOn": "Registry",
                "Properties": {
                    "Family": row.family,
                    "NetworkMode": "bridge",
                    "ContainerDefinitions": [{
                        "Name": "worker",
                        "Memory": 512,
                        "Essential": true,
                        "Image": { "Fn::Sub": format!("${{Registry.RepositoryUri}}:{}", row.tag) },
                    }],
                },
            },
        },
        "Outputs": {
            // "Ref returns the repository name", which is the resource's physical id.
            "RepositoryName": { "Value": { "Ref": "Registry" } },
        },
    })
    .to_string()
}

/// Create a stack from `template` and read it to a terminal status that must be
/// `CREATE_COMPLETE`. The answer is the outputs that read published.
async fn deploy(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack: &str,
    template: &str,
) -> BTreeMap<String, String> {
    let (status, body) = cloudformation(
        router,
        region,
        "CreateStack",
        &[
            ("StackName", stack.to_string()),
            ("TemplateBody", template.to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
    let described = poll_to_terminal(router, case, region, stack).await;
    let (_, events) = cloudformation(
        router,
        region,
        "DescribeStackEvents",
        &[("StackName", stack.to_string())],
    )
    .await;
    assert_eq!(
        opt_element(&described, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: expected the stack to complete; reason {:?}; events {events}",
        opt_element(&described, "StackStatusReason"),
    );
    outputs_of(&described)
}

/// The repository name the stack's output published, which is the repository the image names.
async fn deployed_repository(router: &MultiServiceRouter, row: &Row) -> String {
    let outputs = deploy(router, row.case, row.region, row.stack, &template(row)).await;
    outputs.get("RepositoryName").cloned().unwrap_or_else(|| {
        panic!(
            "case {:?}: no RepositoryName output with a value, got {outputs:?}",
            row.case
        )
    })
}

/// The image of the one container the revision of `family` carries, as Amazon ECS reports it.
async fn described_image(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    family: &str,
) -> String {
    let reported = json_rpc(
        router,
        case,
        region,
        "ecs",
        ECS_TARGET_PREFIX,
        "DescribeTaskDefinition",
        &json!({ "taskDefinition": family }),
    )
    .await;
    reported["taskDefinition"]["containerDefinitions"][0]["image"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a container image, got {reported}")
        })
        .to_string()
}

/// What a consumer reads out of a container image reference, splitting it on the first `/`
/// exactly as a container client does: the REGISTRY ahead of that `/`, and the repository with
/// the tag behind it.
struct ReadImage<'image> {
    authority: &'image str,
    path: &'image str,
}

/// Read `image` as a container client reads it, and answer what it recovered.
fn read_image<'image>(case: &str, image: &'image str) -> ReadImage<'image> {
    let (authority, path) = image.split_once('/').unwrap_or_else(|| {
        panic!("case {case:?}: expected <registry>/<repository>:<tag>, got {image:?}")
    });
    ReadImage { authority, path }
}

/// Assert that `authority` is the AUTHORITY this emulator serves the registry of `region` at:
/// that registry's own documented labels — the owning account, the fixed labels and `region` —
/// over the zone RFC 6761 reserves for the interface the core binds its listeners on, carrying
/// the port that socket answers on — the value a consumer RESOLVES and DIALS.
fn assert_names_the_registry(case: &str, authority: &str, region: &str) {
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, port.parse::<u16>().ok()),
        None => (authority, None),
    };
    let [dkr, ecr_label] = REGISTRY_LABELS;
    let lowered = host.to_ascii_lowercase();
    assert!(
        lowered.starts_with(&format!("{ACCOUNT}.{dkr}.{ecr_label}.{region}.")),
        "case {case:?}: expected the registry of {region:?} to be named by \
         {ACCOUNT}.{dkr}.{ecr_label}.{region}.<zone>, got {authority:?}"
    );
    assert!(
        lowered.ends_with(&format!(".{LOOPBACK_ZONE}")) && port.is_some_and(|port| port > 0),
        "case {case:?}: expected an authority in the zone reserved for the interface this \
         emulator binds its listeners on, with the port that socket answers on, got {authority:?}"
    );
    assert!(
        !authority.to_ascii_lowercase().ends_with(".amazonaws.com"),
        "case {case:?}: expected an address this emulator answers on, got {authority:?}, which \
         resolves at genuine Amazon ECR"
    );
}

/// RULE: the image a stack-deployed revision is read back with names the registry holding the
/// repository it was derived from — the account, the fixed labels, the Region and the zone that
/// registry is served in — and the identity a consumer recovers from it is the one Amazon ECR
/// reports beside the repository.
#[tokio::test]
async fn a_stack_derived_task_definition_image_names_the_registry_that_holds_the_repository() {
    // The registry id a repository is reported under is an account id: "the 12-digit ID of the
    // Amazon Web Services account" (`Repository$registryId`).
    assert!(
        ACCOUNT.len() == 12 && ACCOUNT.chars().all(|digit| digit.is_ascii_digit()),
        "expected this emulator's account id to be 12 digits, got {ACCOUNT:?}"
    );
    for row in ROWS {
        let case = row.case;
        let router = build_router(row.served_base);
        let repository = deployed_repository(&router, row).await;

        let image = described_image(&router, case, row.region, row.family).await;
        let read = read_image(case, &image);
        assert_names_the_registry(case, read.authority, row.region);
        assert_eq!(
            read.path,
            format!("{repository}:{}", row.tag),
            "case {case:?}: expected the repository and the declared tag behind the registry in \
             {image:?}, got {:?}",
            read.path
        );

        // What the image's authority says about the registry is what Amazon ECR reports beside
        // the repository: it is the very address that registry publishes the repository at, and
        // the owning account and the Region are reported beside it.
        let held = ecr(
            &router,
            case,
            row.region,
            "DescribeRepositories",
            &json!({ "repositoryNames": [&repository] }),
        )
        .await;
        let held = &held["repositories"][0];
        let arn = held["repositoryArn"].as_str().unwrap_or_default();
        let arn_region = arn.split(':').nth(3).unwrap_or_default();
        assert_eq!(
            (held["registryId"].as_str(), arn_region),
            (Some(ACCOUNT), row.region),
            "case {case:?}: expected the owning account and this Region beside the address the \
             image names, got {held}"
        );
        // And the registry publishes the repository at that very authority, so the artifact the
        // stack derived carries no address of its own.
        assert_eq!(
            held["repositoryUri"].as_str(),
            Some(format!("{}/{repository}", read.authority).as_str()),
            "case {case:?}: expected Amazon ECR to publish the repository at the authority the \
             image names, got {held}"
        );
    }
}

/// RULE: the authority the described image names is one this registry's Docker Registry v2
/// plane answers at — so a client holding only that image, with the credential
/// `GetAuthorizationToken` issued, is served the manifest the repository holds.
#[tokio::test]
async fn a_pull_at_the_described_images_registry_serves_the_repositorys_manifest() {
    let row = &ROWS[0];
    let case = row.case;
    let router = build_router(row.served_base);
    let repository = deployed_repository(&router, row).await;
    let image = described_image(&router, case, row.region, row.family).await;
    let read = read_image(case, &image);

    // One image in that repository, pushed through the documented sequence, so the pull answers
    // what the push stored rather than anything this test composed.
    let config_bytes = format!("config of {repository}").into_bytes();
    let config = given_layer(&router, case, row.region, &repository, &config_bytes).await;
    let manifest = json!({
        "schemaVersion": 2,
        "mediaType": DOCKER_V2_MANIFEST,
        "config": {
            "mediaType": DOCKER_CONFIG_MEDIA_TYPE,
            "digest": config,
            "size": config_bytes.len(),
        },
        "layers": [],
    })
    .to_string();
    ecr(
        &router,
        case,
        row.region,
        "PutImage",
        &json!({
            "repositoryName": &repository,
            "imageManifest": manifest,
            "imageTag": row.tag,
        }),
    )
    .await;

    // The credential a `docker login` of this caller presents, which is what the token decodes
    // to (`AWS:<password>`).
    let issued = ecr(&router, case, row.region, "GetAuthorizationToken", &json!({})).await;
    let token = issued["authorizationData"][0]["authorizationToken"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an authorizationToken, got {issued}"))
        .to_string();

    // Followed exactly as a container runtime follows an image: the registry ahead of the first
    // `/`, the repository and the tag behind it.
    let (repository_path, tag) = read
        .path
        .rsplit_once(':')
        .unwrap_or_else(|| panic!("case {case:?}: {image:?} names no tag"));
    let (status, served) = registry_get(
        &router,
        read.authority,
        &format!("/v2/{repository_path}/manifests/{tag}"),
        &token,
        DOCKER_V2_MANIFEST,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: a pull at the registry {:?} the image names must reach this registry, \
         got HTTP {status} with {served:?}",
        read.authority
    );
    assert_eq!(
        served, manifest,
        "case {case:?}: expected the manifest pushed to {repository:?}, got {served:?}"
    );
}

/// RULE: nothing of the per-run SERVING socket is in the published value — the address is the
/// registry's own socket — so one template deployed in one Region on two emulators served on
/// two different sockets reports one and the same repository and tag behind an address each
/// emulator answers on, which is what makes a task definition derived from a repository
/// readable whichever emulator answered.
#[tokio::test]
async fn two_emulators_on_different_sockets_report_one_image_for_one_template() {
    let row = &ROWS[0];
    let mut reported: Vec<(&str, String)> = Vec::new();
    for served_base in ["https://127.0.0.1:38091", "https://127.0.0.1:38092"] {
        let case = served_base;
        let router = build_router(served_base);
        let repository = deployed_repository(&router, row).await;
        let image = described_image(&router, case, row.region, row.family).await;
        let read = read_image(case, &image);
        assert_names_the_registry(case, read.authority, row.region);
        assert!(
            !image.contains("38091") && !image.contains("38092"),
            "case {case:?}: expected no serving port in the image, got {image:?}"
        );
        assert_eq!(
            read.path,
            format!("{repository}:{}", row.tag),
            "case {case:?}: expected the repository and the declared tag in {image:?}"
        );
        reported.push((case, read.path.to_string()));
    }
    let (first_case, first) = &reported[0];
    for (case, path) in &reported[1..] {
        assert_eq!(
            path, first,
            "case {case:?}: expected the repository and tag {first:?} the deployment served at \
             {first_case:?} reported, got {path:?}"
        );
    }
}

/// Put `content` into `repository` as a layer, through the documented push sequence —
/// `InitiateLayerUpload`, `UploadLayerPart`, `CompleteLayerUpload` — and answer the digest the
/// registry registered it under, which is the digest a manifest references it by.
async fn given_layer(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    repository: &str,
    content: &[u8],
) -> String {
    let opened = ecr(
        router,
        case,
        region,
        "InitiateLayerUpload",
        &json!({ "repositoryName": repository }),
    )
    .await;
    let upload_id = opened["uploadId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an uploadId, got {opened}"))
        .to_string();
    let last = i64::try_from(content.len()).expect("a test layer fits in an i64") - 1;
    ecr(
        router,
        case,
        region,
        "UploadLayerPart",
        &json!({
            "repositoryName": repository,
            "uploadId": upload_id,
            "partFirstByte": 0,
            "partLastByte": last,
            // A blob travels base64-encoded on the awsJson1.1 wire, with the codec the wire
            // serializer itself uses.
            "layerPartBlob": aws_smithy_types::base64::encode(content),
        }),
    )
    .await;
    let completed = ecr(
        router,
        case,
        region,
        "CompleteLayerUpload",
        &json!({
            "repositoryName": repository,
            "uploadId": upload_id,
            "layerDigests": [content_digest(content)],
        }),
    )
    .await;
    let registered = completed["layerDigest"].as_str().unwrap_or_default();
    assert_eq!(
        registered,
        content_digest(content),
        "case {case:?}: expected the layer to be registered under its own content digest"
    );
    registered.to_string()
}

/// The content digest of `content`: the `sha256:<hex>` form a registry addresses a blob by,
/// computed here independently of the emulator's own helper.
fn content_digest(content: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("sha256:{}", hex::encode(Sha256::digest(content)))
}
