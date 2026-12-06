// SPDX-License-Identifier: CC0-1.0

//! The address Amazon ECR publishes for a repository names the REGISTRY that holds it —
//! wherever a client picks that address up, including off an artifact another service derived
//! from it.
//!
//! The rule under test: **the URI Amazon ECR reports for a repository is the AUTHORITY this
//! emulator serves the registry holding it at — that registry's own documented labels
//! (`<registryId>.dkr.ecr.<region>`) over the zone and the port of its own socket, never the
//! address the emulator's own API is reached at — followed by `/` and
//! the repository's own name as the path; and every value another service derives from the URI
//! carries the same authority.** `Repository$repositoryUri` is "The URI for the repository.
//! You can use this URI for container image `push` and `pull` operations", so a container
//! client splits it on the first `/`, reads the registry out of the labels ahead of that `/`
//! and DIALS it: the value is usable only if those labels name the registry AND resolve to
//! something that answers, port included. It is
//! never published in the zone AWS serves a registry in
//! (`<account>.dkr.ecr.<region>.amazonaws.com` resolves
//! at genuine AWS infrastructure, so a client handed one leaves the emulated environment
//! carrying the credential its `docker login` was issued) and never in a zone nothing on the
//! machine a client runs on resolves — the loopback zone RFC 6761 reserves for the interface
//! this emulator's listeners are bound on is what it is written over.
//! WHICH registry holds the repository is said by those labels, one authority per registry, and
//! reported BESIDE it by `registryId` and the ARN, read off the
//! stored record. That is the rule the owning crate states and its own suites pin
//! (`services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921`:
//! `src/state/registry_address.rs`, `tests/all/repository_uri_registry_layout.rs`,
//! `tests/all/published_registry_address.rs`), and this suite reads it where three crates
//! have to agree on it.
//!
//! Three crates have to agree for one of these deployments to publish that address:
//! CloudFormation makes the create and publishes the repository's `RepositoryUri` attribute,
//! Amazon ECR assigns and reports the URI, and Amazon ECS stores whatever the registration
//! carried in `ContainerDefinition$image`. So the suite lives here — a crate-local test sees
//! one side of that call only — and each row reads the same address back through all three:
//! the stack's own output, Amazon ECR's `DescribeRepositories`, and the image of the revision
//! Amazon ECS registered.
//!
//! The rows differ along what the rule generalises over: the Region (and so the partition)
//! the stack deploys in, which the published authority and the reported ARN name the holding
//! registry by, the address this emulator is SERVED at — an IPv4 socket, an IPv6 socket, a host
//! an operator serves it at, and one carrying no port — which is the zone the published name
//! sits over, whether the template NAMES the repository or leaves the name to
//! CloudFormation, whether that name carries a namespace path, and how the declaration
//! derives the container image from the attribute (`Fn::Sub` over it, `Fn::Join` over it, and
//! the bare `Fn::GetAtt`, which carries no tag at all).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::{EndpointUrl, MultiServiceRouter};

use crate::query_wire::{form_encode, opt_element, outputs_of};

/// The account id this emulator mints every identity and every registry id from, which is the
/// registry id a repository is reported under and the account its ARN names.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The `X-Amz-Target` prefix each service's model fixes (Amazon ECR: `sigv4Name: ecr`, service
/// shape `AmazonEC2ContainerRegistry_V20150921`; Amazon ECS: `sigv4Name: ecs`, service shape
/// `AmazonEC2ContainerServiceV20141113`). Both speak awsJson1.1.
const ECR_TARGET_PREFIX: &str = "AmazonEC2ContainerRegistry_V20150921";
const ECS_TARGET_PREFIX: &str = "AmazonEC2ContainerServiceV20141113";

/// How a stack read waits for the deployment's clock-owed span to come due: look again, with a
/// deadline generous enough that a loaded host still reaches it.
const POLL_INTERVAL: Duration = Duration::from_millis(250);
const POLL_ATTEMPTS: usize = 120;

/// The emulator with the three services a row exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them, SERVED at `served_base` — which is the address
/// `OperationContext::endpoint` reports, and so the authority every address these
/// services announce carries. Request authentication is off, as in every other suite
/// here; the in-process callback CloudFormation makes signs its request either way (the
/// credential scope is what routes it).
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

/// Call one awsJson1.1 operation of the service `signing_name` routes to, in `region`.
async fn json_rpc(
    router: &MultiServiceRouter,
    region: &str,
    signing_name: &str,
    target_prefix: &str,
    operation: &str,
    request: &Value,
) -> (u16, Value) {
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
    (status, payload)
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

/// How a declaration derives the container image from the repository's `RepositoryUri`
/// attribute: every form resolves to the address Amazon ECR assigned, so the image the
/// registered revision carries names that registry.
#[derive(Debug, Clone, Copy)]
enum Derived {
    /// `Fn::Sub` over the attribute, with a tag appended.
    Sub(&'static str),
    /// `Fn::Join` over the attribute, with a tag appended.
    Join(&'static str),
    /// The bare attribute, which carries no tag at all.
    GetAtt,
}

impl Derived {
    /// The `Image` member a declaration states for this derivation.
    fn image(self, registry: &str) -> Value {
        match self {
            Self::Sub(tag) => json!({ "Fn::Sub": format!("${{{registry}.RepositoryUri}}:{tag}") }),
            Self::Join(tag) => json!({
                "Fn::Join": ["", [{ "Fn::GetAtt": [registry, "RepositoryUri"] }, format!(":{tag}")]]
            }),
            Self::GetAtt => json!({ "Fn::GetAtt": [registry, "RepositoryUri"] }),
        }
    }

    /// What this derivation appends to the address it resolved: the tag it states, or nothing
    /// at all for the bare attribute.
    fn tag_suffix(self) -> String {
        match self {
            Self::Sub(tag) | Self::Join(tag) => format!(":{tag}"),
            Self::GetAtt => String::new(),
        }
    }

    /// The image that derivation must resolve to, given the address `uri` Amazon ECR assigned.
    fn resolved(self, uri: &str) -> String {
        format!("{uri}{}", self.tag_suffix())
    }
}

/// One deployment: where the emulator is served, the Region the stack is made in, what the
/// template declares, and therefore the registry whose host the published address carries.
struct Row {
    case: &'static str,
    /// The address this emulator is SERVED at for this row, which is the endpoint a caller
    /// reaches this process at.
    served_base: &'static str,
    region: &'static str,
    stack: &'static str,
    /// The repository name the template states, or `None` where CloudFormation generates it.
    repository_name: Option<&'static str>,
    /// The family the declared revision belongs to, which is how it is read back.
    family: &'static str,
    /// How the declaration derives the container image from the repository's address.
    derived: Derived,
}

/// The two fixed labels every Amazon ECR registry name carries between the owning account's id
/// and the Region, as the registry URL format `AuthorizationData$proxyEndpoint` documents it
/// (`https://aws_account_id.dkr.ecr.region.amazonaws.com`). Every authority this emulator
/// publishes for a repository carries them — they are what say which registry holds it — so
/// these are spelled out to assert a published authority is one.
const REGISTRY_LABELS: [&str; 2] = ["dkr", "ecr"];

/// The DNS zone a resolver answers with the LOOPBACK interface — the interface the core binds
/// its listeners on — which RFC 6761 reserves `localhost` and every name under it for. Spelled
/// out here rather than imported, so an authority published in another zone fails these rows.
const LOOPBACK_ZONE: &str = "localhost";

/// The authority this emulator, served at `served_base`, is reached at: the base URL without
/// its scheme. No repository is published at it — a repository is published at its own
/// registry's authority — which is what [`assert_registry_uri`] holds a published authority
/// against.
fn served_authority(served_base: &str) -> &str {
    served_base
        .split_once("://")
        .map_or(served_base, |(_scheme, authority)| authority)
        .trim_end_matches('/')
}

const ROWS: &[Row] = &[
    Row {
        case: "a named repository and an Fn::Sub image, served on an IPv4 socket",
        served_base: "https://127.0.0.1:36063",
        region: "us-west-2",
        stack: "registry-authority-ipv4",
        repository_name: Some("registry-authority-worker"),
        family: "registry-authority-worker",
        derived: Derived::Sub("latest"),
    },
    Row {
        case: "a namespaced repository and an Fn::Join image, in another partition's Region, \
               served on an IPv6 socket",
        served_base: "https://[::1]:9443",
        region: "cn-north-1",
        stack: "registry-authority-ipv6",
        repository_name: Some("team/registry-authority-worker"),
        family: "registry-authority-namespaced",
        derived: Derived::Join("2026-01"),
    },
    Row {
        case: "a repository CloudFormation names and an Fn::Sub image, served at a host an \
               operator chose",
        served_base: "https://registry.emulator.test:8443",
        region: "eu-central-1",
        stack: "registry-authority-named-host",
        repository_name: None,
        family: "registry-authority-generated",
        derived: Derived::Sub("1.0"),
    },
    Row {
        case: "a named repository and the bare attribute as the image, served at a host \
               carrying no port",
        served_base: "https://registry.emulator.test",
        region: "us-east-1",
        stack: "registry-authority-no-port",
        repository_name: Some("registry-authority-untagged"),
        family: "registry-authority-untagged",
        derived: Derived::GetAtt,
    },
];

/// The template a row deploys: the repository, the revision whose image is derived from the
/// repository's `RepositoryUri` attribute, and the outputs a client reads both back from.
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
                        "Image": row.derived.image("Registry"),
                    }],
                },
            },
        },
        "Outputs": {
            // "Ref returns the repository name", which is the resource's physical id.
            "RepositoryName": { "Value": { "Ref": "Registry" } },
            "RepositoryUri": { "Value": { "Fn::GetAtt": ["Registry", "RepositoryUri"] } },
        },
    })
    .to_string()
}

/// The `host` and the path of `uri`, split on the FIRST `/`: a client splits a
/// repository URI exactly so, the authority being the registry it reads and the remainder being
/// the repository's own name — which may itself carry `/` as a namespace path.
fn authority_and_path<'uri>(case: &str, uri: &'uri str) -> (&'uri str, &'uri str) {
    uri.split_once('/').unwrap_or_else(|| {
        panic!("case {case:?}: expected a repositoryUri of the form <authority>/<name>, got {uri:?}")
    })
}

/// Assert that `uri` is the URI an Amazon ECR registry publishes for `repository`, as the rule
/// this suite states reads it: the AUTHORITY serving the registry holding it — that registry's
/// own labels over a zone leading back to this emulator, with the port serving it — and the
/// repository's own name as the path.
fn assert_registry_uri(case: &str, row: &Row, uri: &str, repository: &str) {
    let (authority, path) = authority_and_path(case, uri);
    // A registry NAME of AWS's own layout: its labels are what a consumer reads the account and
    // the Region out of.
    let [dkr, ecr] = REGISTRY_LABELS;
    assert!(
        authority.starts_with(&format!("{ACCOUNT}.{dkr}.{ecr}.{}.", row.region)),
        "case {case:?}: expected the authority of {uri:?} to name the registry {ACCOUNT:?} owns \
         in {:?} by the labels {ACCOUNT}.{dkr}.{ecr}.{}.<zone>, got {authority:?}",
        row.region,
        row.region
    );
    // An authority a client on this machine resolves and opens a connection to, as it stands:
    // the zone RFC 6761 reserves for the interface the core binds its listeners on, and the port
    // the socket serving that registry answers on.
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, port.parse::<u16>().ok()),
        None => (authority, None),
    };
    let lowered = host.to_ascii_lowercase();
    assert!(
        lowered.ends_with(&format!(".{LOOPBACK_ZONE}")) && port.is_some_and(|port| port > 0),
        "case {case:?}: expected an authority in the zone reserved for the interface this \
         emulator binds its listeners on, with the port that socket answers on, got \
         {authority:?} in {uri:?}"
    );
    // Never the address this emulator's own API is served at: the registry has an authority of
    // its own, which is what makes it say which registry holds the repository.
    assert_ne!(
        authority,
        served_authority(row.served_base),
        "case {case:?}: expected the registry's own authority rather than the address this \
         deployment's API is served at, got {authority:?}"
    );
    assert!(
        !authority.to_ascii_lowercase().ends_with(".amazonaws.com"),
        "case {case:?}: expected a name this emulator answers in, got {authority:?}, which \
         resolves at genuine AWS infrastructure"
    );
    assert_eq!(
        path, repository,
        "case {case:?}: expected the repository's own name as the path of {uri:?}, got {path:?}"
    );
}

/// Every authority a client picks the repository up at — the stack's published attribute, the
/// registry's own read, and the image of the revision the stack registered — names the registry
/// that HOLDS the repository, which is also what is reported beside it.
#[tokio::test]
async fn a_published_repository_uri_names_the_registry_that_holds_it() {
    // The registry id reported beside the address is an account id: "the 12-digit ID of the
    // Amazon Web Services account" (`Repository$registryId`).
    assert!(
        ACCOUNT.len() == 12 && ACCOUNT.chars().all(|digit| digit.is_ascii_digit()),
        "expected this emulator's account id to be 12 digits, got {ACCOUNT:?}"
    );
    for row in ROWS {
        let case = row.case;
        let router = build_router(row.served_base);
        let outputs = deploy(&router, case, row.region, row.stack, &template(row)).await;
        let repository = outputs.get("RepositoryName").cloned().unwrap_or_else(|| {
            panic!("case {case:?}: no RepositoryName output with a value, got {outputs:?}")
        });
        let published = outputs.get("RepositoryUri").cloned().unwrap_or_else(|| {
            panic!("case {case:?}: no RepositoryUri output with a value, got {outputs:?}")
        });

        // What the stack published for the attribute.
        assert_registry_uri(case, row, &published, &repository);

        // What the registry that OWNS the address reports for the repository: the same value,
        // read through its own API, with the registry id reported beside it.
        let (status, reported) = json_rpc(
            &router,
            row.region,
            "ecr",
            ECR_TARGET_PREFIX,
            "DescribeRepositories",
            &json!({ "repositoryNames": [&repository] }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ecr DescribeRepositories on {repository:?} to answer 200, \
             got {status} with body {reported}"
        );
        let held = &reported["repositories"][0];
        let described = held["repositoryUri"].as_str().unwrap_or_default();
        assert_registry_uri(case, row, described, &repository);
        assert_eq!(
            (described, held["registryId"].as_str()),
            (published.as_str(), Some(ACCOUNT)),
            "case {case:?}: expected Amazon ECR to report the address the stack published, got \
             {reported}"
        );
        // WHICH registry holds it is on the record beside the address as well: the owning
        // account and the Region, so the two readings of the one identity agree.
        let arn = held["repositoryArn"].as_str().unwrap_or_default();
        let names_the_registry = format!(":ecr:{}:{ACCOUNT}:repository/{repository}", row.region);
        assert!(
            arn.starts_with("arn:") && arn.ends_with(&names_the_registry),
            "case {case:?}: expected the repository's ARN to end in {names_the_registry:?}, got \
             {arn:?}"
        );

        // And the artifact another service derived from it: the image of the revision Amazon
        // ECS registered, which is the value a client reads to learn where that container is
        // pulled from.
        let (status, reported) = json_rpc(
            &router,
            row.region,
            "ecs",
            ECS_TARGET_PREFIX,
            "DescribeTaskDefinition",
            &json!({ "taskDefinition": row.family }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ecs DescribeTaskDefinition on {:?} to answer 200, got \
             {status} with body {reported}",
            row.family
        );
        let image = reported["taskDefinition"]["containerDefinitions"][0]["image"]
            .as_str()
            .unwrap_or_default();
        let expected = row.derived.resolved(&published);
        assert_eq!(
            image, expected,
            "case {case:?}: expected the registered revision to carry {expected:?} as its \
             image, got {reported}"
        );
        // The image is that address with the tag the declaration stated, so the reference a
        // puller reads it as names this registry too.
        let suffix = row.derived.tag_suffix();
        let image_uri = image.strip_suffix(&suffix).unwrap_or(image);
        assert_registry_uri(case, row, image_uri, &repository);
    }
}
