// SPDX-License-Identifier: CC0-1.0

//! What a POD's own program may do with the credential EKS Pod Identity delivers to it,
//! across the services the decision spans.
//!
//! RULE under test: **a container of a pod a node started runs the program its manifest
//! names, and an AWS call that program makes is signed with the credential the
//! container's OWN delivered environment resolves — the projected service account token
//! the node's kubelet wrote at the path the pod's variables name, exchanged for a session
//! of the role the identity binds.** For EKS Pod Identity that is the association's role
//! ("the token that applications inside the pods must pass to any service API to use the
//! temporary credentials", `Credentials$sessionToken` of
//! `AssumeRoleForPodIdentity`); for IAM roles for service accounts it is the role the
//! account object's own annotation names, federated at
//! `sts:AssumeRoleWithWebIdentity`. So the service that owns the resource authorizes the
//! pod's call against the policies in force on THAT role: a read the role allows is
//! served and the pod reads the object's bytes, a read nothing in force allows is refused
//! `AccessDenied` and the program reports the refusal, and a pod of an identity neither
//! feature binds resolves no credential at all and makes no call. The identity the pod
//! reports for itself (`aws sts get-caller-identity`, "returns details about the IAM user
//! or role whose credentials are used to call the operation") is the session of that same
//! role, which is what makes a correctly scoped association distinguishable from a
//! misconfigured one from inside the pod.
//!
//! Why this suite lives beside the router: nothing about the decision belongs to one
//! service. Amazon EKS serves the cluster's Kubernetes API, admits the pod and runs its
//! containers; EKS Auth exchanges the projected token; STS records the session and
//! federates the web identity; IAM holds the roles, the provider and the policies that
//! decide the call; and the bucket and the refusal are Amazon S3's — so all of them have
//! to agree for the rule to hold. Everything asserted is read back through a real read:
//! the pod's own `log` subresource for what its program reported, and Amazon S3's own
//! `GetObject` for the object it read.
//!
//! The rows differ along what the rule generalises over: WHICH feature binds the pod's
//! identity (an association, the account's own annotation, neither), what the bound role's
//! policies say about the read (the bucket they allow, a bucket they do not, another action
//! entirely), and so which of the three answers the program reports.
//!
//! The AWS-side request harness is the test crate's own `eks_wire`; the kubeconfig reader,
//! the Kubernetes client and the role creation are the ones
//! `eks_pod_identity_credentials_are_scoped_to_the_role.rs` owns rather than a second copy
//! of them. Every wait is for a CONDITION, re-read until it holds or a generous deadline
//! passes; nothing here measures elapsed time.

use std::sync::Arc;
use std::time::{Duration, Instant};

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::eks_pod_identity_credentials_are_scoped_to_the_role::{
    create_role, kubernetes_client, provisioned_kubeconfig, served_origin, NAMESPACE,
};
use crate::eks_wire::{cluster_body, ec2, eks, iam, role_arn, send, REGION};
use crate::query_wire::{element, elements};

/// The volume EKS Pod Identity projects its token into, the domain it is mounted under
/// and the composer of that directory — the values the SERVICE publishes for the feature,
/// so the row that declares a projected volume of its own declares the one the admission
/// would otherwise write rather than restating those values.
use service_com_amazonaws_eks_awswesleyfrontend::state::kubernetes_pod_identity::{
    projected_mount_directory, POD_IDENTITY_MOUNT_DOMAIN, POD_IDENTITY_TOKEN_VOLUME,
};

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// How long a polled condition is given before a row fails, and how long is left between
/// looks. Generous on purpose: the wait ends on the CONDITION, and the deadline is only
/// there so a move that never comes fails the test instead of hanging it.
const DEADLINE: Duration = Duration::from_secs(120);
/// See [`DEADLINE`].
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(50);

/// The cluster every pod of this suite runs in.
const CLUSTER: &str = "pod-identity-inside";

/// The node group that cluster runs its pods on.
const NODEGROUP: &str = "readers";

/// The add-on that runs the agent delivering an EKS Pod Identity credential, whose
/// presence in the cluster is what makes the admission write the credential environment at
/// all.
const AGENT_ADDON: &str = "eks-pod-identity-agent";

/// The status an installed add-on and a provisioned node group both settle in.
const ACTIVE: &str = "ACTIVE";

/// The AWS-managed policy AWS documents for an Amazon EKS node role.
const WORKER_NODE_POLICY: &str = "arn:aws:iam::aws:policy/AmazonEKSWorkerNodePolicy";

/// The image every pod of this suite runs: a reference no registry this emulator holds
/// answers for, so nothing is decided about the pull and what is under test is what the
/// container's own program did.
const IMAGE: &str = "registry.example.com/pod-identity-probe:1";

/// The bucket the roles of this suite allow a read of, and the one they do not — both
/// created through Amazon S3's own API, each holding one object.
const ALLOWED_BUCKET: &str = "eks-pod-identity-allowed";
/// See [`ALLOWED_BUCKET`].
const OTHER_BUCKET: &str = "eks-pod-identity-other";

/// The key both buckets hold their object at, and what that object holds.
const KEY: &str = "payload.txt";
/// See [`KEY`].
const ALLOWED_PAYLOAD: &str = "the object the bound role may read";
/// See [`KEY`].
const OTHER_PAYLOAD: &str = "the object no role of this suite may read";

/// The XML namespace an Amazon S3 request body carries.
const S3_XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The code Amazon S3 refuses a request no policy allows with. Written out rather than read
/// off the service's constants: it is fixed by the Amazon S3 API ("AccessDenied" in its
/// published list of error codes), so a literal here is what catches a wrong wire code.
const ACCESS_DENIED: &str = "AccessDenied";

/// What the AWS CLI reports when it can locate no credential at all, which is what a pod of
/// an identity neither feature binds reports. Fixed text of the CLI.
const NO_CREDENTIAL: &str = "Unable to locate credentials";

/// What the streaming row's program writes immediately AFTER the object's bytes, with no
/// line terminator between them: a transfer onto standard output writes the payload
/// verbatim, so this marker continues the very line the payload is on.
const END_MARKER: &str = "<END>";

/// The audience a web identity token is projected for, which is the client id the account
/// registers its provider for.
const STS_AUDIENCE: &str = "sts.amazonaws.com";

/// A thumbprint of the published length (40 hexadecimal characters) for the provider
/// registration, which carries one as a client's does.
const THUMBPRINT: &str = "0000000000000000000000000000000000000000";

/// The account every generated emulator presents (`engine::emulator_account_id`).
const ACCOUNT: &str = "000000000000";

/// How the pod's own identity is BOUND, which is what decides which credential family its
/// environment resolves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bound {
    /// An EKS Pod Identity association for `(namespace, serviceAccount)` of the cluster.
    Association,
    /// The IAM role the service account OBJECT names, through the annotation Amazon EKS
    /// publishes for IAM roles for service accounts.
    Annotation,
    /// Neither: the pod runs as an account nothing binds.
    Nothing,
}

/// What the pod's program is expected to report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reports {
    /// The read was served, and the bytes the program read back.
    Read(&'static str),
    /// The read was refused by the object store.
    Denied,
    /// No credential was resolved at all, so no call was made.
    NoCredential,
}

/// WHERE the pod's program puts the object it read, which is what decides whether the
/// transfer writes bytes or a line of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Destination {
    /// A file of the container's own tree, read back out of it afterwards.
    File,
    /// The command's own standard output, which a transfer writes the object's bytes to
    /// verbatim — so the marker written after it continues on the same line.
    Stream,
}

/// One row: how the pod's identity is bound, what the bound role's policy allows, which
/// bucket the pod's program reads, and what it then reports.
struct Row {
    case: &'static str,
    /// The service account the pod runs as, and the stem of its role and pod names.
    name: &'static str,
    bound: Bound,
    /// The action the bound role's inline policy allows, and `None` for a row whose role
    /// carries no policy at all. Applied to every resource.
    allows: Option<&'static str>,
    /// The bucket the pod's program reads an object out of.
    bucket: &'static str,
    /// Where that program puts what it read.
    destination: Destination,
    /// The `expirationSeconds` the pod's OWN projected token volume asks for, and `None`
    /// for a pod that declares no volume of its own and is left with the one the
    /// admission writes. A window the API server would not issue a token for is projected
    /// for the window it WOULD, so such a pod still resolves its credential.
    window: Option<u64>,
    expected: Reports,
}

/// The rows, in the order they are driven.
const ROWS: &[Row] = &[
    Row {
        case: "an association's role that allows the read, on the bucket it allows",
        name: "allowed",
        bound: Bound::Association,
        allows: Some("s3:GetObject"),
        bucket: ALLOWED_BUCKET,
        destination: Destination::File,
        window: None,
        expected: Reports::Read(ALLOWED_PAYLOAD),
    },
    Row {
        case: "the same read carried onto the command's own standard output",
        name: "streamed",
        bound: Bound::Association,
        allows: Some("s3:GetObject"),
        bucket: ALLOWED_BUCKET,
        destination: Destination::Stream,
        window: None,
        expected: Reports::Read(ALLOWED_PAYLOAD),
    },
    Row {
        // The window a source asks for is the API server's to issue, so one past what it
        // issues a service account token for is projected for the window it would — the
        // pod still resolves its credential rather than carrying a volume nothing filled.
        case: "a pod whose own projected volume asks for a window the API server would not \
               issue",
        name: "hugewindow",
        bound: Bound::Association,
        allows: Some("s3:GetObject"),
        bucket: ALLOWED_BUCKET,
        destination: Destination::File,
        window: Some(u64::MAX),
        expected: Reports::Read(ALLOWED_PAYLOAD),
    },
    Row {
        case: "a pod whose own projected volume asks for a window under the API server's \
               floor",
        name: "tinywindow",
        bound: Bound::Association,
        allows: Some("s3:GetObject"),
        bucket: ALLOWED_BUCKET,
        destination: Destination::File,
        window: Some(1),
        expected: Reports::Read(ALLOWED_PAYLOAD),
    },
    Row {
        case: "the same association's role, on a bucket its policy does not name",
        name: "unallowed",
        bound: Bound::Association,
        // The grant names only the allowed bucket's objects, which is what makes the other
        // bucket's read one nothing in force allows.
        allows: Some("s3:GetObject"),
        bucket: OTHER_BUCKET,
        destination: Destination::File,
        window: None,
        expected: Reports::Denied,
    },
    Row {
        case: "an association's role whose policy allows another action entirely",
        name: "otheraction",
        bound: Bound::Association,
        allows: Some("s3:PutObject"),
        bucket: ALLOWED_BUCKET,
        destination: Destination::File,
        window: None,
        expected: Reports::Denied,
    },
    Row {
        case: "an association's role carrying no identity-based policy at all",
        name: "nopolicy",
        bound: Bound::Association,
        allows: None,
        bucket: ALLOWED_BUCKET,
        destination: Destination::File,
        window: None,
        expected: Reports::Denied,
    },
    Row {
        case: "the role the service account's own annotation names, federated as a web \
               identity",
        name: "annotated",
        bound: Bound::Annotation,
        allows: Some("s3:GetObject"),
        bucket: ALLOWED_BUCKET,
        destination: Destination::File,
        window: None,
        expected: Reports::Read(ALLOWED_PAYLOAD),
    },
    Row {
        case: "an account no association binds and no annotation names",
        name: "unbound",
        bound: Bound::Nothing,
        allows: None,
        bucket: ALLOWED_BUCKET,
        destination: Destination::File,
        window: None,
        expected: Reports::NoCredential,
    },
];

/// One answer from a cluster's published Kubernetes API address: the status and the body as
/// TEXT, since the one read this suite makes of an object is answered for its status and a
/// pod's `log` subresource answers plain text.
#[derive(Debug)]
struct ApiAnswer {
    status: u16,
    text: String,
}

/// One request to that address, the way a kubeconfig-built client makes it: one HTTPS
/// exchange on the port the cluster published, trusting nothing but the certificate
/// authority it published beside it, and presenting the ACCOUNT's own credential as the
/// bearer token a kubeconfig's credential plugin builds.
fn k8s(
    client: &reqwest::blocking::Client,
    origin: &str,
    what: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> ApiAnswer {
    let url = format!("{origin}{path}");
    let request = match method {
        "POST" => client.post(url),
        _ => client.get(url),
    };
    let response = request
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "Bearer {}",
                crate::eks_wire::account_kubernetes_bearer_token()
            ),
        )
        .body(body.map(Value::to_string).unwrap_or_default())
        .send()
        .unwrap_or_else(|error| {
            panic!("{what}: {method} {path} must reach the published endpoint: {error}")
        });
    ApiAnswer {
        status: response.status().as_u16(),
        text: response.text().unwrap_or_default(),
    }
}

/// One raw request to the emulator's Amazon S3 front door: path-style, so the bucket and
/// the key live in the URI and the body is the payload.
fn s3(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    method: &str,
    path: &str,
    body: &str,
) -> (u16, String) {
    let answered = send(
        router,
        runtime,
        "s3",
        method,
        path,
        "application/xml",
        body.to_string(),
    );
    (answered.status, answered.text)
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

/// Create the node role the cluster's node group runs under, and answer its ARN.
fn node_role(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime, name: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "ec2.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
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

/// Poll `read` until `holds` answers true, and answer the last read; panic naming `what`
/// when the deadline passes first.
fn read_until<T: std::fmt::Debug>(
    what: &str,
    mut read: impl FnMut() -> T,
    holds: impl Fn(&T) -> bool,
) -> T {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let last = read();
        if holds(&last) {
            return last;
        }
        assert!(
            Instant::now() < deadline,
            "expected {what}; the last read answered {last:?}"
        );
        std::thread::sleep(LOOK_AGAIN_AFTER);
    }
}

/// Attach an inline policy to `role_name` allowing `action` on every resource of the bucket
/// this suite's roles may read, through IAM's own `PutRolePolicy`.
fn grant(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    role_name: &str,
    action: &str,
) {
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": action,
            // Only the allowed bucket's objects: that is what makes a read of the other
            // bucket one nothing in force allows.
            "Resource": format!("arn:aws:s3:::{ALLOWED_BUCKET}/*"),
        }],
    })
    .to_string();
    let attached = iam(
        router,
        runtime,
        "PutRolePolicy",
        &[
            ("RoleName", role_name),
            ("PolicyName", "pod-read-scope"),
            ("PolicyDocument", &document),
        ],
    );
    assert_eq!(
        attached.status, 200,
        "case {case:?}: PutRolePolicy on {role_name:?} expected 200, got {attached:?}"
    );
}

/// The subject a projected token of `service_account` stands for, which is the username
/// Kubernetes authenticates that account as.
fn service_account_subject(service_account: &str) -> String {
    format!("system:serviceaccount:{NAMESPACE}:{service_account}")
}

/// The trust policy a role federating the cluster's own OpenID Connect provider carries:
/// the web identity exchange for that provider, conditioned on the subject and the audience
/// the pod's projected token carries.
fn web_identity_trust(provider_arn: &str, provider: &str, service_account: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Federated": provider_arn },
            "Action": ["sts:AssumeRoleWithWebIdentity"],
            "Condition": { "StringEquals": {
                format!("{provider}:sub"): service_account_subject(service_account),
                format!("{provider}:aud"): STS_AUDIENCE,
            } },
        }],
    })
    .to_string()
}

/// The program every pod of this suite runs: it reports WHICH identity its calls are made
/// as, then reads one object out of a bucket and reports which way that read went, which is
/// the shape a client's probe of a pod's own credential takes.
///
/// The STREAM form carries the object onto the command's own standard output between a
/// prefix and [`END_MARKER`], neither of which ends a line: a transfer onto standard output
/// writes the payload verbatim, so the pod reports all three on ONE line exactly when
/// nothing was added after the payload's last byte.
fn probe_program(bucket: &str, destination: Destination) -> String {
    match destination {
        Destination::File => format!(
            "echo \"WHO=$(aws sts get-caller-identity --query Arn --output text)\"; \
             if aws s3 cp s3://{bucket}/{KEY} /tmp/in.txt; then echo \"RESULT=ALLOWED\"; \
             echo \"READ=$(cat /tmp/in.txt)\"; else echo \"RESULT=DENIED\"; fi"
        ),
        Destination::Stream => format!(
            "echo \"WHO=$(aws sts get-caller-identity --query Arn --output text)\"; \
             printf 'READ='; if aws s3 cp s3://{bucket}/{KEY} -; then \
             printf '{END_MARKER}\\nRESULT=ALLOWED\\n'; else \
             printf '{END_MARKER}\\nRESULT=DENIED\\n'; fi"
        ),
    }
}

/// The value a line `NAME=<value>` of the pod's log carries, and `None` when no line names
/// it.
fn reported(log: &str, name: &str) -> Option<String> {
    log.lines()
        .find_map(|line| line.strip_prefix(&format!("{name}=")))
        .map(str::to_string)
}

/// RULE: an AWS call a pod's program makes is signed with the credential the container's
/// own delivered environment resolves — a session of the role the pod's identity binds — so
/// the owning service decides it on the policies in force on THAT role, and a pod of an
/// identity neither feature binds resolves no credential at all.
#[test]
fn a_pods_program_calls_aws_as_the_role_its_identity_binds() {
    std::thread::Builder::new()
        .name("eks-pod-identity-inside".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            // The cluster's Kubernetes API answers on a listener of the emulator's own and
            // a pod's program is performed off the request worker, so the runtime carries
            // the IO driver that socket is opened on and more than one worker.
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_stack_size(BOOT_STACK_SIZE)
                .enable_all()
                .build()
                .expect("a runtime with the IO driver");

            // The objects the pods read, in the buckets the object store holds, written
            // through Amazon S3's own API as the account.
            for (bucket, payload) in [
                (ALLOWED_BUCKET, ALLOWED_PAYLOAD),
                (OTHER_BUCKET, OTHER_PAYLOAD),
            ] {
                let configuration = format!(
                    "<CreateBucketConfiguration xmlns=\"{S3_XMLNS}\">\
                     <LocationConstraint>{REGION}</LocationConstraint>\
                     </CreateBucketConfiguration>"
                );
                let (status, body) =
                    s3(&router, &runtime, "PUT", &format!("/{bucket}"), &configuration);
                assert_eq!(
                    status, 200,
                    "setup: the bucket {bucket:?} must be created, got {status} with {body}"
                );
                let (status, body) =
                    s3(&router, &runtime, "PUT", &format!("/{bucket}/{KEY}"), payload);
                assert_eq!(
                    status, 200,
                    "setup: the object of {bucket:?} must be written, got {status} with {body}"
                );
            }

            let subnets = default_subnets(&router, &runtime);
            let node = node_role(&router, &runtime, "eksPodIdentityInsideNodeRole");
            let created = eks(
                &router,
                &runtime,
                "POST",
                "/clusters",
                Some(cluster_body(CLUSTER, &subnets)),
            );
            assert_eq!(
                created.status, 200,
                "setup: the cluster must be created, got {created:?} ({})",
                created.message()
            );
            let config = provisioned_kubeconfig(&router, &runtime, CLUSTER);
            let origin = served_origin(&config);
            let client = kubernetes_client(&config);

            // A pod runs on a NODE, so the cluster is given one; and the credential
            // environment is written only for a cluster running the agent that serves it,
            // so the add-on is installed and waited for.
            let nodegroup = eks(
                &router,
                &runtime,
                "POST",
                &format!("/clusters/{CLUSTER}/node-groups"),
                Some(json!({
                    "nodegroupName": NODEGROUP,
                    "nodeRole": node,
                    "subnets": subnets,
                    "scalingConfig": { "minSize": 1, "maxSize": 1, "desiredSize": 1 },
                })),
            );
            assert_eq!(
                nodegroup.status, 200,
                "setup: the node group must be created, got {nodegroup:?} ({})",
                nodegroup.message()
            );
            read_until(
                "the node group to reach ACTIVE",
                || {
                    eks(
                        &router,
                        &runtime,
                        "GET",
                        &format!("/clusters/{CLUSTER}/node-groups/{NODEGROUP}"),
                        None,
                    )
                },
                |answer| answer.body["nodegroup"]["status"] == json!(ACTIVE),
            );
            let installed = eks(
                &router,
                &runtime,
                "POST",
                &format!("/clusters/{CLUSTER}/addons"),
                Some(json!({ "addonName": AGENT_ADDON })),
            );
            assert_eq!(
                installed.status, 200,
                "setup: the agent add-on must install, got {installed:?} ({})",
                installed.message()
            );
            read_until(
                "the agent add-on to reach ACTIVE",
                || {
                    eks(
                        &router,
                        &runtime,
                        "GET",
                        &format!("/clusters/{CLUSTER}/addons/{AGENT_ADDON}"),
                        None,
                    )
                },
                |answer| answer.body["addon"]["status"] == json!(ACTIVE),
            );

            // The provider the account registers for the issuer THIS cluster announces,
            // which is what a role federating a pod's web identity names.
            let described = eks(
                &router,
                &runtime,
                "GET",
                &format!("/clusters/{CLUSTER}"),
                None,
            );
            let issuer = described.body["cluster"]["identity"]["oidc"]["issuer"]
                .as_str()
                .filter(|issuer| issuer.starts_with("https://"))
                .unwrap_or_else(|| {
                    panic!("setup: the cluster must announce an OIDC issuer, got {described:?}")
                })
                .to_string();
            let registered = iam(
                &router,
                &runtime,
                "CreateOpenIDConnectProvider",
                &[
                    ("Url", &issuer),
                    ("ClientIDList.member.1", STS_AUDIENCE),
                    ("ThumbprintList.member.1", THUMBPRINT),
                ],
            );
            assert_eq!(
                registered.status, 200,
                "setup: the provider must be registered, got {registered:?}"
            );
            let provider_arn = element(&registered.text, "OpenIDConnectProviderArn");
            let provider = issuer
                .strip_prefix("https://")
                .expect("the issuer is an https URL")
                .to_string();

            // Everything each row needs, then its pod — created in one pass, so the pods
            // run beside one another and no row waits for the one before it.
            for row in ROWS {
                let role_name = format!("podread-{}", row.name);
                match row.bound {
                    Bound::Association => {
                        create_role(&router, &runtime, row.case, &role_name, None);
                    }
                    Bound::Annotation => {
                        let trust = web_identity_trust(&provider_arn, &provider, row.name);
                        let created = iam(
                            &router,
                            &runtime,
                            "CreateRole",
                            &[
                                ("RoleName", role_name.as_str()),
                                ("AssumeRolePolicyDocument", trust.as_str()),
                            ],
                        );
                        assert_eq!(
                            created.status, 200,
                            "case {:?}: CreateRole {role_name} expected 200, got {created:?}",
                            row.case
                        );
                    }
                    Bound::Nothing => {}
                }
                if let Some(action) = row.allows {
                    grant(&router, &runtime, row.case, &role_name, action);
                }
                // The account object the pod runs as, carrying the annotation for a row
                // whose role the ACCOUNT names.
                let mut metadata = json!({ "name": row.name });
                if row.bound == Bound::Annotation {
                    metadata["annotations"] = json!({
                        "eks.amazonaws.com/role-arn": role_arn(&role_name),
                    });
                }
                let account = k8s(
                    &client,
                    &origin,
                    row.case,
                    "POST",
                    &format!("/api/v1/namespaces/{NAMESPACE}/serviceaccounts"),
                    Some(&json!({ "metadata": metadata })),
                );
                assert_eq!(
                    account.status, 201,
                    "case {:?}: the service account must be created, got {account:?}",
                    row.case
                );
                if row.bound == Bound::Association {
                    let association = eks(
                        &router,
                        &runtime,
                        "POST",
                        &format!("/clusters/{CLUSTER}/pod-identity-associations"),
                        Some(json!({
                            "namespace": NAMESPACE,
                            "serviceAccount": row.name,
                            "roleArn": role_arn(&role_name),
                        })),
                    );
                    assert_eq!(
                        association.status, 200,
                        "case {:?}: the association must be created, got {association:?} ({})",
                        row.case,
                        association.message()
                    );
                }
                let mut container = json!({
                    "name": "probe",
                    "image": IMAGE,
                    "command": ["sh", "-c", probe_program(row.bucket, row.destination)],
                });
                let mut spec = json!({
                    "restartPolicy": "Never",
                    "serviceAccountName": row.name,
                });
                // A pod may declare the projected token volume ITSELF — a webhook adds
                // what is missing rather than replacing what the client sent — which is
                // where a client states the window it wants the token issued for.
                if let Some(window) = row.window {
                    let directory = projected_mount_directory(POD_IDENTITY_MOUNT_DOMAIN);
                    container["volumeMounts"] = json!([{
                        "name": POD_IDENTITY_TOKEN_VOLUME,
                        "mountPath": directory,
                        "readOnly": true,
                    }]);
                    spec["volumes"] = json!([{
                        "name": POD_IDENTITY_TOKEN_VOLUME,
                        "projected": { "sources": [{ "serviceAccountToken": {
                            "audience": POD_IDENTITY_MOUNT_DOMAIN,
                            "expirationSeconds": window,
                            "path": POD_IDENTITY_TOKEN_VOLUME,
                        } }] },
                    }]);
                }
                spec["containers"] = json!([container]);
                let pod = k8s(
                    &client,
                    &origin,
                    row.case,
                    "POST",
                    &format!("/api/v1/namespaces/{NAMESPACE}/pods"),
                    Some(&json!({ "metadata": { "name": row.name }, "spec": spec })),
                );
                assert_eq!(
                    pod.status, 201,
                    "case {:?}: the pod must be created, got {pod:?}",
                    row.case
                );
            }

            for row in ROWS {
                // The node keeps a log file for every container it starts, so the pod's own
                // `log` subresource is what the program reported — polled until it holds
                // the line the program ends with.
                let log = read_until(
                    &format!("the pod {:?} to report what its program did", row.name),
                    || {
                        k8s(
                            &client,
                            &origin,
                            row.case,
                            "GET",
                            &format!("/api/v1/namespaces/{NAMESPACE}/pods/{}/log", row.name),
                            None,
                        )
                    },
                    |answer| {
                        answer.status == 200
                            && (answer.text.contains("RESULT=")
                                || answer.text.contains(NO_CREDENTIAL))
                    },
                )
                .text;
                let who = reported(&log, "WHO");
                match row.expected {
                    Reports::Read(payload) => {
                        assert_eq!(
                            reported(&log, "RESULT").as_deref(),
                            Some("ALLOWED"),
                            "case {:?}: a read the bound role allows must be served, got {log:?}",
                            row.case
                        );
                        // What the pod read: the object's own bytes, and for the streaming
                        // form the marker written straight after them — on the same line
                        // exactly when the transfer added nothing after the payload.
                        let expected_read = match row.destination {
                            Destination::File => payload.to_string(),
                            Destination::Stream => format!("{payload}{END_MARKER}"),
                        };
                        assert_eq!(
                            reported(&log, "READ").as_deref(),
                            Some(expected_read.as_str()),
                            "case {:?}: the pod must read the object's own bytes and nothing \
                             after them, expected {expected_read:?}, got {log:?}",
                            row.case
                        );
                        // The identity the pod reports for itself is a SESSION of the role
                        // its own identity binds, which is what scopes every call it makes.
                        let expected =
                            format!("arn:aws:sts::{ACCOUNT}:assumed-role/podread-{}/", row.name);
                        let who = who.unwrap_or_default();
                        assert!(
                            who.starts_with(&expected),
                            "case {:?}: expected the pod to report a session of \
                             {expected:?}, got {who:?} in {log:?}",
                            row.case
                        );
                    }
                    Reports::Denied => {
                        assert_eq!(
                            reported(&log, "RESULT").as_deref(),
                            Some("DENIED"),
                            "case {:?}: a read nothing in force allows must be refused, got \
                             {log:?}",
                            row.case
                        );
                        assert!(
                            log.contains(ACCESS_DENIED),
                            "case {:?}: the program must report the object store's own \
                             refusal code {ACCESS_DENIED}, got {log:?}",
                            row.case
                        );
                        // The container's log file carries BOTH of the program's
                        // descriptors in the order it wrote them, so the refusal the
                        // transfer reported stands where the program reported it — before
                        // the line the program wrote after branching on it, not after
                        // everything else.
                        let refusal = log
                            .find(ACCESS_DENIED)
                            .unwrap_or_else(|| panic!("the refusal is in {log:?}"));
                        let branched = log
                            .find("RESULT=DENIED")
                            .unwrap_or_else(|| panic!("the branch is in {log:?}"));
                        assert!(
                            refusal < branched,
                            "case {:?}: the refusal must stand where the program reported \
                             it, before the line it wrote after branching on it, got {log:?}",
                            row.case
                        );
                        // A credential WAS resolved for these rows: the refusal is the
                        // object store's, not the absence of one.
                        let who = who.unwrap_or_default();
                        assert!(
                            who.starts_with(&format!("arn:aws:sts::{ACCOUNT}:assumed-role/")),
                            "case {:?}: the pod must still report the session its identity \
                             binds, got {who:?} in {log:?}",
                            row.case
                        );
                    }
                    Reports::NoCredential => {
                        assert!(
                            log.contains(NO_CREDENTIAL),
                            "case {:?}: a pod of an identity nothing binds must report that \
                             no credential was located, got {log:?}",
                            row.case
                        );
                        assert_eq!(
                            who.as_deref(),
                            Some(""),
                            "case {:?}: a pod that resolves no credential reports no \
                             identity, got {log:?}",
                            row.case
                        );
                    }
                }
            }

            // The object the allowed rows read is the one Amazon S3 holds, read back
            // through its own `GetObject`: what the pod read is the object the account
            // wrote, not a value the pod's own program made up.
            let (status, held) = s3(
                &router,
                &runtime,
                "GET",
                &format!("/{ALLOWED_BUCKET}/{KEY}"),
                "",
            );
            assert_eq!(
                status, 200,
                "the object store must still hold the object, got {status} with {held}"
            );
            assert_eq!(
                held, ALLOWED_PAYLOAD,
                "the object the pods read must be the one the account wrote, got {held:?}"
            );
        })
        .expect("spawn the eks pod-identity-inside thread")
        .join()
        .expect("the eks pod-identity-inside thread");
}
