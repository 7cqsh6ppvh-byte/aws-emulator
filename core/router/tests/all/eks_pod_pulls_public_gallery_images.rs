// SPDX-License-Identifier: CC0-1.0

//! A pod whose container image is a reference into the PUBLIC GALLERY this emulator serves:
//! the kubelet of the node it was scheduled onto pulls it there, and the cluster records what
//! that gallery answered.
//!
//! The RULE under test: **a container runs an image, and that image is fetched from the
//! registry its reference addresses before the container is created, so the kubelet records
//! the pull it made for every reference a registry THIS EMULATOR HOLDS answers for — `Pulling`
//! and then `Pulled` (with the manifest digest that registry resolved reported as the
//! container's `imageID`) for one it served, and `Pulling`, `Failed`, `Error: ErrImagePull`
//! and `BackOff` for one it would not. Two registries are this emulator's to answer for, so
//! the public gallery decides a reference into it exactly as the private Amazon ECR registry
//! decides one into itself: the repositories that gallery's own registry holds, and the
//! repositories the gallery AWS serves publishes ITSELF — whose catalogue is a published fact,
//! so a repository it lists is served and a name it does not list names no repository at all.
//! A public registry serves an ANONYMOUS pull, so no grant on the node's IAM role is in
//! question for it; and a reference no registry here holds is nobody's to answer, so no pull
//! is made and no pull event is recorded for it.**
//!
//! Three crates have to agree for that to hold — Amazon EKS serves the cluster's Kubernetes
//! API and schedules the pod, Amazon ECR Public holds the gallery and decides the pull, and
//! Amazon EC2 owns the subnets the cluster and its node group sit in — so the suite lives
//! here rather than in any one of them.
//!
//! The rows differ along what the rule generalises over: WHICH registry of the gallery the
//! reference addresses (the one this emulator holds the store of, under the URI that registry
//! published for the repository; the repositories that gallery publishes itself, at the host
//! AWS publishes the gallery at; and an alias no registry here answers for), and WHAT that
//! registry holds for the reference (the release, a tag it publishes no release under, a
//! repository its catalogue lists whose own entry is not held here, a repository it does not
//! hold at all). The node group's role carries no Amazon ECR grant in any row, which is what
//! shows a gallery pull is not held to one.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::eks_wire::{cluster_body, ec2, eks, iam, role_arn, Answer};
use crate::query_wire::elements;

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// How often a clock-owed read is looked at again, and how many times in all: nothing inside
/// the emulator sleeps for a due instant, so a condition is polled rather than waited for,
/// with a deadline far above every span this emulator owes.
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);
/// See [`POLL_INTERVAL`]: 600 looks at 50ms is a 30-second deadline.
const POLLS: usize = 600;

/// The Region a client signs an Amazon ECR Public call for: that service publishes one API
/// endpoint, in the Region AWS documents for it.
const GALLERY_API_REGION: &str = "us-east-1";

/// The AWS-managed policy AWS documents for an Amazon EKS node role, which carries no Amazon
/// ECR grant at all: every row below pulls as this role, so nothing it holds can stand in for
/// the gallery's own answer.
const WORKER_NODE_POLICY: &str = "arn:aws:iam::aws:policy/AmazonEKSWorkerNodePolicy";

/// The repository the rows create in the gallery's OWN registry, and the tag it publishes a
/// release under.
const GALLERY_REPOSITORY: &str = "pulled/gallery-app";
const GALLERY_TAG: &str = "1";

/// A Docker image manifest V2 schema 2 referencing no blob: what is under test is which
/// registry answers a pull and what it resolved, not which blobs an image is built from.
const MANIFEST: &str = concat!(
    r#"{"schemaVersion":2,"#,
    r#""mediaType":"application/vnd.docker.distribution.manifest.v2+json","#,
    r#""layers":[]}"#
);

/// The host AWS publishes the gallery at, which a reference written by hand carries.
const GALLERY_HOST: &str = "public.ecr.aws";

/// The alias the gallery publishes its mirror of the Docker Official Images under, and the
/// namespace those images carry on the registry it mirrors them from.
///
/// SOURCE: the gallery's own published catalogue of that mirror, as the Amazon ECR Public
/// crate holds it (`published_images::PUBLISHED_REPOSITORIES`, whose entries are published
/// under this alias with this namespace).
const MIRROR_ALIAS: &str = "docker";
const MIRROR_NAMESPACE: &str = "library";

/// Two releases that mirror publishes, each of a different repository and one under a tag that
/// is not the moving `latest` channel — the pair the served rows pull.
///
/// SOURCE: the gallery listing of those repositories, which the Amazon ECR Public crate holds
/// the entries of (`published_images::PUBLISHED_REPOSITORIES`), so each of these tags is one
/// its own repository's held release list publishes.
const MIRRORED_RELEASES: &[(&str, &str)] = &[("busybox", "latest"), ("httpd", "2.4-alpine")];

/// A repository name the Docker Official Images catalogue does not list, so the mirror
/// publishes no such repository at all rather than merely holding no release of it.
const UNPUBLISHED_REPOSITORY: &str = "not-an-official-image";

/// A registry alias the gallery of this emulator was not assigned and whose published images it
/// does not hold either: another account's public registry, which this emulator has no store
/// for and says nothing about.
const FOREIGN_ALIAS_IMAGE: &str = "public.ecr.aws/third-party-alias/app:1";

/// One answer from a cluster's published Kubernetes API address.
#[derive(Debug)]
struct ApiAnswer {
    status: u16,
    body: Value,
}

/// One request to that address, the way a kubeconfig-built client makes it: one HTTP/1.1
/// exchange on the port the cluster published, presenting the ACCOUNT's own credential — the
/// principal that created the cluster.
fn k8s(
    runtime: &tokio::runtime::Runtime,
    endpoint: &str,
    what: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> ApiAnswer {
    let authority = endpoint
        .strip_prefix("https://")
        .unwrap_or_else(|| panic!("{what}: expected an https endpoint, got {endpoint:?}"))
        .to_string();
    let (_, port) = authority
        .rsplit_once(':')
        .unwrap_or_else(|| panic!("{what}: the endpoint must carry a port, got {authority:?}"));
    let port: u16 = port
        .parse()
        .unwrap_or_else(|error| panic!("{what}: {port:?} must be a port: {error}"));
    let payload = body.map(Value::to_string).unwrap_or_default();
    runtime.block_on(async move {
        let mut stream = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap_or_else(|error| panic!("{what}: the published address must accept: {error}"));
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n\
             {payload}",
            crate::eks_wire::account_kubernetes_bearer_token(),
            payload.len()
        );
        stream
            .write_all(request.as_bytes())
            .await
            .unwrap_or_else(|error| panic!("{what}: the request must be written: {error}"));
        let mut raw = Vec::new();
        stream
            .read_to_end(&mut raw)
            .await
            .unwrap_or_else(|error| panic!("{what}: the answer must be read: {error}"));
        let text = String::from_utf8_lossy(&raw).to_string();
        let (head, answered) = text
            .split_once("\r\n\r\n")
            .unwrap_or_else(|| panic!("{what}: expected an HTTP answer, got {text:?}"));
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap_or_else(|| panic!("{what}: expected a status line, got {head:?}"));
        ApiAnswer {
            status,
            body: serde_json::from_str(answered).unwrap_or(Value::Null),
        }
    })
}

/// One Amazon ECR Public call (`awsJson1_1`, `SpencerFrontendService.<Operation>`), which must
/// answer 200.
fn gallery(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    operation: &str,
    body: &Value,
) -> Value {
    let host = format!("api.ecr-public.{GALLERY_API_REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{GALLERY_API_REGION}\
                 /ecr-public/aws4_request, SignedHeaders=host;x-amz-target, Signature=deadbeef"
            ),
        )
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("SpencerFrontendService.{operation}"))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = runtime.block_on(router.dispatch(request));
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "setup: the gallery must answer {operation}, got {status} with {text}"
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// Poll `read` until `holds` answers true, and answer the last read; panic naming `what` when
/// the deadline passes first.
fn read_until(
    what: &str,
    mut read: impl FnMut() -> Answer,
    holds: impl Fn(&Answer) -> bool,
) -> Answer {
    let mut last = read();
    for _ in 0..POLLS {
        if holds(&last) {
            return last;
        }
        std::thread::sleep(POLL_INTERVAL);
        last = read();
    }
    panic!("expected {what}; the last read answered {last:?}");
}

/// The account's own default subnets, read from EC2 rather than invented.
fn default_subnets(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime) -> Vec<String> {
    let defaults = ec2(
        router,
        runtime,
        "DescribeSubnets",
        &[
            ("Filter.1.Name", "default-for-az"),
            ("Filter.1.Value.1", "true"),
        ],
    );
    assert_eq!(
        defaults.status, 200,
        "setup: DescribeSubnets must succeed, got {defaults:?}"
    );
    let available = elements(&defaults.text, "subnetId");
    assert!(
        available.len() >= 2,
        "setup: the account must have default subnets, got {available:?}"
    );
    vec![available[0].clone(), available[1].clone()]
}

/// Create the node role the cluster's node group runs under: trusted by Amazon EC2, carrying
/// the node policy alone — no Amazon ECR grant.
fn node_role(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime, name: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "ec2.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }]
    })
    .to_string();
    let created = iam(
        router,
        runtime,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
    );
    assert_eq!(
        created.status, 200,
        "setup: the node role {name:?} must be created, got {created:?}"
    );
    let attached = iam(
        router,
        runtime,
        "AttachRolePolicy",
        &[("RoleName", name), ("PolicyArn", WORKER_NODE_POLICY)],
    );
    assert_eq!(
        attached.status, 200,
        "setup: {WORKER_NODE_POLICY} must attach to {name:?}, got {attached:?}"
    );
    role_arn(name)
}

/// Create the cluster `name` with one node group running under `role`, wait for the node group
/// to be ACTIVE and for the cluster's API server to report its node, and answer the address
/// the cluster published.
fn cluster_with_a_node(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    name: &str,
    role: &str,
    subnets: &[String],
) -> String {
    let created = eks(
        router,
        runtime,
        "POST",
        "/clusters",
        Some(cluster_body(name, subnets)),
    );
    assert_eq!(
        created.status, 200,
        "setup: the cluster {name:?} must be created, got {created:?} ({})",
        created.message()
    );
    let active = read_until(
        "the cluster to reach ACTIVE with its API server address published",
        || eks(router, runtime, "GET", &format!("/clusters/{name}"), None),
        |answer| {
            answer.body["cluster"]["status"] == json!("ACTIVE")
                && answer.body["cluster"]["endpoint"].is_string()
        },
    );
    let endpoint = active.body["cluster"]["endpoint"]
        .as_str()
        .expect("the published API server address")
        .to_string();
    let nodegroup = eks(
        router,
        runtime,
        "POST",
        &format!("/clusters/{name}/node-groups"),
        Some(json!({
            "nodegroupName": "pullers",
            "nodeRole": role,
            "subnets": subnets,
            "scalingConfig": { "minSize": 1, "maxSize": 1, "desiredSize": 1 },
        })),
    );
    assert_eq!(
        nodegroup.status, 200,
        "setup: the node group of {name:?} must be created, got {nodegroup:?} ({})",
        nodegroup.message()
    );
    read_until(
        "the node group to reach ACTIVE",
        || {
            eks(
                router,
                runtime,
                "GET",
                &format!("/clusters/{name}/node-groups/pullers"),
                None,
            )
        },
        |answer| answer.body["nodegroup"]["status"] == json!("ACTIVE"),
    );
    for _ in 0..POLLS {
        let nodes = k8s(
            runtime,
            &endpoint,
            "the cluster's nodes",
            "GET",
            "/api/v1/nodes",
            None,
        );
        if nodes.body["items"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
        {
            return endpoint;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    panic!("setup: the cluster {name:?} must report the node its node group launched");
}

/// What the gallery answered for one row's image.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pull {
    /// The gallery served the image. The digest is the one the registry that holds it reports,
    /// where an API of this emulator reports one; `None` asserts the FORM of the digest the
    /// gallery's published catalogue resolved instead, which no API hands a client.
    Served(Option<String>),
    /// The gallery would not serve it.
    Refused,
    /// No registry this emulator holds answers for the reference, so no pull is made.
    Undecided,
}

/// One row: the pod, the image its container runs, and what the gallery must have answered.
struct Row {
    case: String,
    pod: String,
    image: String,
    expected: Pull,
}

/// The events of the default namespace about the pod `pod`, as a client asks for them: the
/// collection narrowed by the field the server indexes an event's object by.
fn pod_events(
    runtime: &tokio::runtime::Runtime,
    endpoint: &str,
    what: &str,
    pod: &str,
) -> Vec<Value> {
    let answered = k8s(
        runtime,
        endpoint,
        what,
        "GET",
        &format!("/api/v1/namespaces/default/events?fieldSelector=involvedObject.name%3D{pod}"),
        None,
    );
    assert_eq!(
        answered.status, 200,
        "{what}: the pod's events must be served, got {answered:?}"
    );
    answered.body["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The event of `pod` carrying `reason` whose message starts with `starts_with`, polled for
/// until the clock-owed pull has been made; `None` once the deadline passes.
fn event_until(
    runtime: &tokio::runtime::Runtime,
    endpoint: &str,
    what: &str,
    pod: &str,
    reason: &str,
    starts_with: &str,
) -> Option<Value> {
    for _ in 0..POLLS {
        let found = pod_events(runtime, endpoint, what, pod)
            .into_iter()
            .find(|event| {
                event["reason"] == json!(reason)
                    && event["message"]
                        .as_str()
                        .is_some_and(|message| message.starts_with(starts_with))
            });
        if found.is_some() {
            return found;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    None
}

/// The container status the cluster reports for the one container of `pod`.
fn container_status(
    runtime: &tokio::runtime::Runtime,
    endpoint: &str,
    case: &str,
    pod: &str,
) -> Value {
    let read = k8s(
        runtime,
        endpoint,
        case,
        "GET",
        &format!("/api/v1/namespaces/default/pods/{pod}"),
        None,
    );
    read.body["status"]["containerStatuses"][0].clone()
}

/// A reference into the gallery's mirror of the Docker Official Images, at the host AWS
/// publishes the gallery at.
fn mirrored(repository: &str, tag: &str) -> String {
    format!("{GALLERY_HOST}/{MIRROR_ALIAS}/{MIRROR_NAMESPACE}/{repository}:{tag}")
}

#[test]
fn a_pods_image_is_pulled_from_the_public_gallery_this_emulator_serves() {
    std::thread::Builder::new()
        .name("eks-gallery-pull".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .enable_time()
                .build()
                .expect("a current-thread runtime");

            // THE GALLERY'S OWN RECORDS: one repository of this emulator's public registry,
            // holding one tagged release. The reference the rows pull is the URI that
            // registry PUBLISHED for it, which is what a client is handed.
            let repository = gallery(
                &router,
                &runtime,
                "CreateRepository",
                &json!({ "repositoryName": GALLERY_REPOSITORY }),
            );
            let repository_uri = repository["repository"]["repositoryUri"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("setup: the repository must publish a URI, got {repository}")
                })
                .to_string();
            let pushed = gallery(
                &router,
                &runtime,
                "PutImage",
                &json!({
                    "repositoryName": GALLERY_REPOSITORY,
                    "imageManifest": MANIFEST,
                    "imageTag": GALLERY_TAG,
                }),
            );
            let digest = pushed["image"]["imageId"]["imageDigest"]
                .as_str()
                .unwrap_or_else(|| panic!("setup: the push must report a digest, got {pushed}"))
                .to_string();
            // The registry's own URI is `<authority>/<alias>/<repository>`, so the prefix a
            // sibling reference of the same registry carries is that URI without its
            // repository name — taken from what the registry published rather than composed
            // here.
            let registry_prefix = repository_uri
                .strip_suffix(&format!("/{GALLERY_REPOSITORY}"))
                .unwrap_or_else(|| {
                    panic!(
                        "setup: the published URI must end in the repository name, got \
                         {repository_uri:?}"
                    )
                })
                .to_string();

            let subnets = default_subnets(&router, &runtime);
            let role = node_role(&router, &runtime, "eksGalleryPullNodeRole");
            let endpoint =
                cluster_with_a_node(&router, &runtime, "gallery-pulls", &role, &subnets);

            let mut rows = vec![
                Row {
                    case: "the release the gallery's own registry holds, by its published URI"
                        .to_string(),
                    pod: "gallery-served".to_string(),
                    image: format!("{repository_uri}:{GALLERY_TAG}"),
                    expected: Pull::Served(Some(digest.clone())),
                },
                Row {
                    case: "a tag the gallery's own repository publishes no release under"
                        .to_string(),
                    pod: "gallery-absent-tag".to_string(),
                    image: format!("{repository_uri}:absent"),
                    expected: Pull::Refused,
                },
                Row {
                    case: "a repository the gallery's own registry does not hold".to_string(),
                    pod: "gallery-absent-repository".to_string(),
                    image: format!("{registry_prefix}/no-such-repository:{GALLERY_TAG}"),
                    expected: Pull::Refused,
                },
                Row {
                    case: "a release of a repository the mirrored catalogue lists whose own \
                           entry this emulator does not hold"
                        .to_string(),
                    pod: "gallery-catalogued-mirror".to_string(),
                    image: mirrored("postgres", "latest"),
                    expected: Pull::Served(None),
                },
                Row {
                    case: "a repository the Docker Official Images catalogue does not list"
                        .to_string(),
                    pod: "gallery-unpublished-repository".to_string(),
                    image: mirrored(UNPUBLISHED_REPOSITORY, "latest"),
                    expected: Pull::Refused,
                },
                Row {
                    case: "a tag a mirrored repository publishes no release under".to_string(),
                    pod: "gallery-mirror-absent-tag".to_string(),
                    image: mirrored("busybox", "no-such-release"),
                    expected: Pull::Refused,
                },
                Row {
                    case: "an alias no registry this emulator holds answers for".to_string(),
                    pod: "gallery-foreign-alias".to_string(),
                    image: FOREIGN_ALIAS_IMAGE.to_string(),
                    expected: Pull::Undecided,
                },
            ];
            for (at, (repository, tag)) in MIRRORED_RELEASES.iter().enumerate() {
                rows.push(Row {
                    case: format!("the release {repository}:{tag} the gallery's mirror holds"),
                    pod: format!("gallery-mirror-{at}"),
                    image: mirrored(repository, tag),
                    expected: Pull::Served(None),
                });
            }

            for row in &rows {
                let Row {
                    case,
                    pod,
                    image,
                    expected,
                } = row;
                let created = k8s(
                    &runtime,
                    &endpoint,
                    case,
                    "POST",
                    "/api/v1/namespaces/default/pods",
                    Some(&json!({
                        "metadata": { "name": pod },
                        "spec": { "containers": [{ "name": "app", "image": image }] },
                    })),
                );
                assert_eq!(
                    created.status, 201,
                    "case {case:?}: the pod must be created, got {created:?}"
                );

                match expected {
                    Pull::Served(resolved) => {
                        let pulled = event_until(
                            &runtime,
                            &endpoint,
                            case,
                            pod,
                            "Pulled",
                            &format!("Successfully pulled image \"{image}\""),
                        )
                        .unwrap_or_else(|| {
                            panic!(
                                "case {case:?}: expected the pull the gallery served, got {:?}",
                                pod_events(&runtime, &endpoint, case, pod)
                            )
                        });
                        assert_eq!(
                            pulled["type"], json!("Normal"),
                            "case {case:?}: a pull that was served is normal, got {pulled}"
                        );
                        assert_eq!(
                            pulled["source"]["component"], json!("kubelet"),
                            "case {case:?}: the node's kubelet made the pull, got {pulled}"
                        );
                        assert_eq!(
                            pulled["involvedObject"]["fieldPath"],
                            json!("spec.containers{app}"),
                            "case {case:?}: the event names the container it is about, got \
                             {pulled}"
                        );
                        assert!(
                            event_until(
                                &runtime,
                                &endpoint,
                                case,
                                pod,
                                "Pulling",
                                &format!("Pulling image \"{image}\"")
                            )
                            .is_some(),
                            "case {case:?}: the kubelet records the pull it began, got {:?}",
                            pod_events(&runtime, &endpoint, case, pod)
                        );
                        // WHAT THE GALLERY RESOLVED: the container reports the manifest digest
                        // the registry that served the image holds it at.
                        let status = container_status(&runtime, &endpoint, case, pod);
                        let image_id = status["imageID"].as_str().unwrap_or_default().to_string();
                        match resolved {
                            Some(digest) => assert!(
                                image_id.ends_with(&format!("@{digest}")),
                                "case {case:?}: the container must report the digest the \
                                 registry resolved ({digest}), got {image_id:?}"
                            ),
                            None => {
                                let (_, digest) = image_id.split_once("@sha256:").unwrap_or_else(
                                    || {
                                        panic!(
                                            "case {case:?}: the container must report the \
                                             manifest digest the gallery resolved, got \
                                             {image_id:?}"
                                        )
                                    },
                                );
                                assert!(
                                    digest.len() == 64
                                        && digest.bytes().all(|byte| byte.is_ascii_hexdigit()),
                                    "case {case:?}: a manifest digest is 64 hex characters, got \
                                     {image_id:?}"
                                );
                            }
                        }
                    }
                    Pull::Refused => {
                        let failed = event_until(
                            &runtime,
                            &endpoint,
                            case,
                            pod,
                            "Failed",
                            &format!("Failed to pull image \"{image}\": "),
                        )
                        .unwrap_or_else(|| {
                            panic!(
                                "case {case:?}: expected the pull the gallery refused, got {:?}",
                                pod_events(&runtime, &endpoint, case, pod)
                            )
                        });
                        assert_eq!(
                            failed["type"], json!("Warning"),
                            "case {case:?}: a refused pull is a warning, got {failed}"
                        );
                        assert_eq!(
                            failed["source"]["component"], json!("kubelet"),
                            "case {case:?}: the node's kubelet made the pull, got {failed}"
                        );
                        assert!(
                            event_until(
                                &runtime,
                                &endpoint,
                                case,
                                pod,
                                "Failed",
                                "Error: ErrImagePull"
                            )
                            .is_some(),
                            "case {case:?}: the container is left in the pull's own error, got \
                             {:?}",
                            pod_events(&runtime, &endpoint, case, pod)
                        );
                        assert!(
                            event_until(
                                &runtime,
                                &endpoint,
                                case,
                                pod,
                                "BackOff",
                                &format!("Back-off pulling image \"{image}\"")
                            )
                            .is_some(),
                            "case {case:?}: the kubelet waits before pulling again, got {:?}",
                            pod_events(&runtime, &endpoint, case, pod)
                        );
                        // A CONTAINER WITH NO IMAGE IS NOT CREATED: it waits on the pull.
                        let status = container_status(&runtime, &endpoint, case, pod);
                        assert_eq!(
                            status["state"]["waiting"]["reason"], json!("ImagePullBackOff"),
                            "case {case:?}: the container waits on the pull, got {status}"
                        );
                        assert_eq!(
                            status["imageID"], json!(""),
                            "case {case:?}: no digest was resolved for it, got {status}"
                        );
                    }
                    Pull::Undecided => {
                        // Nothing here answers for that registry, so no pull was made — and
                        // the pod still reaches the end a pod of this emulator reaches, which
                        // is what says no pull is being waited on.
                        let concluded = read_until(
                            "the pod to reach the phase it ends in",
                            || {
                                let read = k8s(
                                    &runtime,
                                    &endpoint,
                                    case,
                                    "GET",
                                    &format!("/api/v1/namespaces/default/pods/{pod}"),
                                    None,
                                );
                                Answer {
                                    status: read.status,
                                    error_type: None,
                                    text: read.body.to_string(),
                                    body: read.body,
                                }
                            },
                            |answer| {
                                answer.body["status"]["phase"] != json!("Pending")
                                    && answer.body["status"]["phase"].is_string()
                            },
                        );
                        assert_eq!(
                            concluded.body["status"]["containerStatuses"][0]["imageID"],
                            json!(""),
                            "case {case:?}: no registry here resolved a digest for it, got {}",
                            concluded.body
                        );
                        for event in pod_events(&runtime, &endpoint, case, pod) {
                            let message = event["message"].as_str().unwrap_or_default();
                            assert!(
                                !message.starts_with("Pulling image")
                                    && !message.starts_with("Successfully pulled image")
                                    && !message.starts_with("Failed to pull image"),
                                "case {case:?}: no pull was made, so none is recorded, got \
                                 {event}"
                            );
                        }
                    }
                }
            }

            // The pull READS the gallery rather than writing it: the release is still the one
            // that registry held, under the digest it resolved, and no row created a
            // repository in it.
            let described = gallery(
                &router,
                &runtime,
                "DescribeImages",
                &json!({ "repositoryName": GALLERY_REPOSITORY }),
            );
            let details = described["imageDetails"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert_eq!(
                details.len(),
                1,
                "the pulls must leave the repository as it was, got {described}"
            );
            assert_eq!(
                details[0]["imageDigest"], json!(digest),
                "the gallery still holds the release at the digest it resolved, got {described}"
            );
            let held = gallery(&router, &runtime, "DescribeRepositories", &json!({}));
            let names: Vec<String> = held["repositories"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|repository| {
                    repository["repositoryName"].as_str().map(str::to_string)
                })
                .collect();
            assert_eq!(
                names,
                vec![GALLERY_REPOSITORY.to_string()],
                "a pull creates no repository in the gallery, got {names:?}"
            );
        })
        .expect("the suite thread spawns")
        .join()
        .expect("the suite thread completes");
}
