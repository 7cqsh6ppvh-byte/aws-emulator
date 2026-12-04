// SPDX-License-Identifier: CC0-1.0

//! The OIDC issuer URL a CloudFormation stack's `AWS::EKS::Cluster` publishes, and what
//! happens to it when the stack CHANGES that cluster in place.
//!
//! RULE under test: **a URL this emulator publishes for a caller to FETCH names an address
//! this emulator is served at** — so a cluster's `Cluster$identity.oidc.issuer`, which a
//! relying party dials for `<issuer>/.well-known/openid-configuration` and the key set that
//! document points at, carries the host and port this process answers on and never a host
//! only AWS answers on — **and it keeps that value for the resource's whole life**, because
//! the issuer is minted once, when the cluster is created, and a change applied to the
//! cluster IN PLACE neither re-mints nor invalidates it.
//!
//! Two crates have to agree for that to hold, which is why the suite lives here: the cluster
//! is created and changed by CloudFormation's own in-process calls — whose requests address
//! Amazon EKS's regional host, so the address the cluster publishes is the one this PROCESS
//! is served at rather than the one a request reached — and Amazon EKS is what publishes the
//! issuer and then serves the documents under it, anonymously.
//!
//! The rows differ along what the rule generalises over:
//!
//! * the address this emulator is served at (a loopback literal with a port, a loopback NAME
//!   on another port, a bracketed IPv6 literal), which is what the published issuer has to
//!   name;
//! * the KIND of in-place change the second revision of the template declares — a tag value,
//!   the endpoint access of the VPC configuration, the access configuration's authentication
//!   mode, and the upgrade policy beside the zonal shift switch — each of which the stack has
//!   to carry to Amazon EKS while the cluster keeps its identity.
//!
//! The documents are fetched with NO `Authorization` header at all, by the whole issuer URL
//! the stack published, because that is how a relying party following an issuer fetches them.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::{EndpointUrl, MultiServiceRouter};

/// The Region every request here is signed for.
const REGION: &str = "us-west-2";

/// How long one poll waits before reading the stack again, and how many times: a cluster's
/// activation and the completion of a change Amazon EKS accepted are both owed from an
/// instant no fixed sleep can name, so the suite polls for the condition rather than
/// sleeping once. The budget is generous — a deployment makes several in-process calls per
/// pass — and only the CONDITION decides when a wait ends.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const POLLS: usize = 400;

/// The `StackStatus` a completed create and a completed update report.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";

/// The `Cluster$status` a cluster is usable in.
const CLUSTER_ACTIVE: &str = "ACTIVE";

/// The logical ids the template below declares its resources under.
const VPC_ID: &str = "Net";
const SUBNET_IDS: [&str; 2] = ["SubnetA", "SubnetB"];
const CLUSTER_ID: &str = "Cluster";

/// The Availability Zones the two subnets are created in: a control plane is placed across
/// the zones of the subnets it names, and "you must specify at least two subnets that are in
/// different Availability Zones".
const ZONES: [&str; 2] = ["us-west-2a", "us-west-2b"];

/// The path under a cluster's issuer its provider metadata is published at, and the member of
/// that document which names where its key set is.
const DISCOVERY_PATH: &str = "/.well-known/openid-configuration";

/// The three services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them, with the base URL this emulator is SERVED at — the
/// address an in-process call of another service publishes, which is the whole point of the
/// rows. Request authentication is off, as in every other suite here.
fn build_router(served_base: &str) -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.set_url_base(
        EndpointUrl::parse(served_base)
            .unwrap_or_else(|| panic!("{served_base} must be a usable served base")),
    );
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_eks_awswesleyfrontend::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        engine,
    ));
    router
}

/// One answer, as this suite reads it: the status, the body as text and as JSON.
struct Answer {
    status: u16,
    text: String,
    body: Value,
}

/// Drive one request at `signing_name`'s wire, signed for this suite's Region.
async fn send(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    uri: &str,
    content_type: &str,
    body: String,
) -> Answer {
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
                 SignedHeaders=host, Signature=0000"
            ),
        )
        .header("content-type", content_type)
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    let body = serde_json::from_str(&text).unwrap_or(Value::Null);
    Answer { status, text, body }
}

/// Call one CloudFormation operation over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> Answer {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&crate::query_wire::form_encode(key));
        body.push('=');
        body.push_str(&crate::query_wire::form_encode(value));
    }
    send(
        router,
        "cloudformation",
        "POST",
        "/",
        "application/x-www-form-urlencoded",
        body,
    )
    .await
}

/// `DescribeCluster` for one cluster, read the way a client reads it.
async fn describe_cluster(router: &MultiServiceRouter, name: &str) -> Answer {
    send(
        router,
        "eks",
        "GET",
        &format!("/clusters/{}", crate::query_wire::path_encode(name)),
        "application/json",
        String::new(),
    )
    .await
}

/// GET `target` with no credential of any kind — no `Authorization` header, no
/// `X-Amz-Target`, no service-naming host — which is exactly how a relying party that
/// followed a cluster's published issuer fetches one of its documents.
async fn fetch(router: &MultiServiceRouter, case: &str, target: &str) -> Answer {
    let request = http::Request::builder()
        .method("GET")
        .uri(target)
        .body(Bytes::new())
        .unwrap_or_else(|error| {
            panic!("case {case:?}: {target} must be a request target: {error}")
        });
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    let body = serde_json::from_str(&text).unwrap_or(Value::Null);
    Answer { status, text, body }
}

/// Deploy `template` as `stack` through `action`, failing the case with the answer when the
/// call itself is refused.
async fn deploy(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    stack: &str,
    template: &str,
) {
    let answer = cloudformation(
        router,
        action,
        &[("StackName", stack), ("TemplateBody", template)],
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {} with body {}",
        answer.status, answer.text
    );
}

/// Poll `stack` until it first reports `wanted`, and answer the last status it reported with
/// the body that status was read from.
async fn wait_for_stack(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    wanted: &str,
) -> (String, String) {
    for _ in 0..POLLS {
        let answer = cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks, got {} with body {}",
            answer.status, answer.text
        );
        let status = crate::query_wire::opt_element(&answer.text, "StackStatus").unwrap_or_default();
        if status == wanted {
            return (status, answer.text);
        }
        if status.ends_with("_FAILED") || status.ends_with("ROLLBACK_COMPLETE") {
            return (status, answer.text);
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    let answer = cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
    (
        crate::query_wire::opt_element(&answer.text, "StackStatus").unwrap_or_default(),
        answer.text,
    )
}

/// Every resource event the stack reports, as the `logical id: status (reason)` lines a
/// client reads a failed deployment by — quoted in an assertion so a failure says WHICH
/// resource refused the change and why.
async fn stack_events(router: &MultiServiceRouter, stack: &str) -> String {
    let answer = cloudformation(router, "DescribeStackEvents", &[("StackName", stack)]).await;
    answer.text
}

/// The network half of the template: the VPC and the two subnets the cluster is placed in,
/// each created in EC2 by the stack itself, so the cluster's `SubnetIds` are ids EC2 assigned
/// rather than values the template invented.
fn network_resources() -> Map<String, Value> {
    let mut resources = Map::new();
    resources.insert(
        VPC_ID.to_string(),
        json!({ "Type": "AWS::EC2::VPC", "Properties": { "CidrBlock": "10.92.0.0/16" } }),
    );
    for (index, subnet) in SUBNET_IDS.iter().enumerate() {
        resources.insert(
            (*subnet).to_string(),
            json!({
                "Type": "AWS::EC2::Subnet",
                "Properties": {
                    "VpcId": { "Ref": VPC_ID },
                    "CidrBlock": format!("10.92.{}.0/24", index + 1),
                    "AvailabilityZone": ZONES[index]
                }
            }),
        );
    }
    resources
}

/// The cluster's `Properties` as the FIRST revision of the template declares them: a PRIVATE
/// cluster — its Kubernetes API server endpoint reachable from the VPC only — placed in the
/// stack's own subnets, with one tag.
fn first_revision_properties(cluster_name: &str) -> Map<String, Value> {
    let mut properties = Map::new();
    properties.insert("Name".to_string(), json!(cluster_name));
    properties.insert(
        "RoleArn".to_string(),
        json!(format!(
            "arn:aws:iam::{}:role/eksClusterRole",
            engine::emulator_account_id()
        )),
    );
    properties.insert(
        "ResourcesVpcConfig".to_string(),
        json!({
            "SubnetIds": [{ "Ref": SUBNET_IDS[0] }, { "Ref": SUBNET_IDS[1] }],
            "EndpointPublicAccess": false,
            "EndpointPrivateAccess": true
        }),
    );
    properties.insert(
        "UpgradePolicy".to_string(),
        json!({ "SupportType": "STANDARD" }),
    );
    properties.insert(
        "Tags".to_string(),
        json!([{ "Key": "step", "Value": "v1" }]),
    );
    properties
}

/// The template a revision deploys: the network, the cluster with `properties`, and the
/// stack outputs that hand the cluster's identity and its published issuer on — each an
/// `Fn::GetAtt` of a value only Amazon EKS can produce.
fn template(properties: &Map<String, Value>) -> String {
    let mut resources = network_resources();
    resources.insert(
        CLUSTER_ID.to_string(),
        json!({
            "Type": "AWS::EKS::Cluster",
            "Properties": Value::Object(properties.clone())
        }),
    );
    json!({
        "Resources": Value::Object(resources),
        "Outputs": {
            "ClusterName": { "Value": { "Ref": CLUSTER_ID } },
            "ClusterArn": { "Value": { "Fn::GetAtt": [CLUSTER_ID, "Arn"] } },
            "OidcIssuer": {
                "Value": { "Fn::GetAtt": [CLUSTER_ID, "OpenIdConnectIssuerUrl"] }
            }
        }
    })
    .to_string()
}

/// The issuer the stack published for its cluster, checked against the one Amazon EKS reports
/// for that cluster: the stack publishes what that service minted and nothing of its own.
async fn published_issuer(router: &MultiServiceRouter, case: &str, body: &str) -> (String, Value) {
    let outputs = crate::query_wire::outputs_of(body);
    let name = outputs
        .get("ClusterName")
        .unwrap_or_else(|| panic!("case {case:?}: no ClusterName output in {body}"))
        .clone();
    let issuer = outputs
        .get("OidcIssuer")
        .unwrap_or_else(|| panic!("case {case:?}: no OidcIssuer output in {body}"))
        .clone();
    let read = describe_cluster(router, &name).await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: expected the cluster to be readable, got {} with body {}",
        read.status, read.text
    );
    let cluster = read.body["cluster"].clone();
    assert_eq!(
        cluster["identity"]["oidc"]["issuer"],
        json!(issuer),
        "case {case:?}: expected the stack to publish the issuer Amazon EKS reports, got {}",
        read.text
    );
    (issuer, cluster)
}

/// Hold the published issuer to the rule: it names the address this emulator is SERVED at,
/// under the `/id/<32 hex characters>` path Amazon EKS publishes a cluster's issuer at, and
/// it is not a host only AWS answers on.
fn assert_issuer_is_served_here(case: &str, issuer: &str, served_base: &str) {
    let prefix = format!("{served_base}/id/");
    assert!(
        issuer.starts_with(&prefix),
        "case {case:?}: expected the issuer published under {prefix}…, got {issuer:?}"
    );
    let resource_id = &issuer[prefix.len()..];
    assert!(
        resource_id.len() == 32 && resource_id.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "case {case:?}: expected the issuer's last segment to be the cluster's 32-hex \
         resource id, got {resource_id:?}"
    );
    assert!(
        !issuer.contains("amazonaws.com"),
        "case {case:?}: the issuer must not name a host only AWS answers on, got {issuer:?}"
    );
}

/// Follow the published issuer the way a relying party does: fetch its discovery document by
/// the whole URL the stack published, then the key set that document points at.
async fn assert_the_issuer_serves_its_provider(
    router: &MultiServiceRouter,
    case: &str,
    issuer: &str,
) {
    let discovery = fetch(router, case, &format!("{issuer}{DISCOVERY_PATH}")).await;
    assert_eq!(
        discovery.status, 200,
        "case {case:?}: expected {issuer}{DISCOVERY_PATH} to serve the provider metadata, \
         got {} with body {}",
        discovery.status, discovery.text
    );
    assert_eq!(
        discovery.body["issuer"],
        json!(issuer),
        "case {case:?}: expected the document to name the issuer it was served for, got {}",
        discovery.text
    );
    let jwks_uri = discovery.body["jwks_uri"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a jwks_uri in the document, got {}",
                discovery.text
            )
        })
        .to_string();
    assert!(
        jwks_uri.starts_with(issuer),
        "case {case:?}: expected the key set under the issuer {issuer}, got {jwks_uri:?}"
    );
    let key_set = fetch(router, case, &jwks_uri).await;
    assert_eq!(
        key_set.status, 200,
        "case {case:?}: expected {jwks_uri} to serve the key set, got {} with body {}",
        key_set.status, key_set.text
    );
    assert!(
        key_set.body["keys"]
            .as_array()
            .is_some_and(|keys| !keys.is_empty()),
        "case {case:?}: expected the key set to publish the key its tokens are signed with, \
         got {}",
        key_set.text
    );
}

/// RULE: the issuer a stack's cluster publishes names the address this emulator is served
/// at, and that address really serves the provider's two documents.
///
/// The rows are the addresses this emulator can be served at; the cluster is created by the
/// stack's own in-process call, which addresses Amazon EKS's regional host, so what the
/// cluster publishes can only come from the address this PROCESS answers on.
#[tokio::test]
async fn a_stack_declared_cluster_publishes_an_issuer_this_emulator_serves() {
    for (index, served_base) in [
        "https://127.0.0.1:9297",
        "https://localhost:8443",
        "https://[::1]:9297",
    ]
    .into_iter()
    .enumerate()
    {
        let case = served_base;
        let router = build_router(served_base);
        let stack = format!("eks-issuer-{index}");
        let cluster_name = format!("stack-issuer-cluster-{index}");
        deploy(
            &router,
            case,
            "CreateStack",
            &stack,
            &template(&first_revision_properties(&cluster_name)),
        )
        .await;
        let (status, body) = wait_for_stack(&router, case, &stack, CREATE_COMPLETE).await;
        assert_eq!(
            status, CREATE_COMPLETE,
            "case {case:?}: expected the stack to complete, got {body} with events {}",
            stack_events(&router, &stack).await
        );

        let (issuer, cluster) = published_issuer(&router, case, &body).await;
        assert_eq!(
            cluster["status"],
            json!(CLUSTER_ACTIVE),
            "case {case:?}: expected the cluster {CLUSTER_ACTIVE} once the stack completed, \
             got {cluster}"
        );
        assert_issuer_is_served_here(case, &issuer, served_base);
        assert_the_issuer_serves_its_provider(&router, case, &issuer).await;
    }
}

/// One row of the in-place table: the change the next revision of the template declares, and
/// what Amazon EKS must then report for the cluster.
struct Change {
    case: &'static str,
    /// The patch this revision applies to the cluster's declared properties.
    patch: fn(&mut Map<String, Value>),
    /// What `DescribeCluster` must answer once the deployment completes, as JSON pointers
    /// into the cluster document with the value each must carry.
    reported: &'static [(&'static str, &'static str)],
}

/// The in-place changes, one per kind of property `UpdateClusterConfig` takes a member for:
/// a tag value (which is the tagging API rather than that call), the endpoint access of the
/// VPC configuration, the access configuration's authentication mode — moved along the ladder
/// Amazon EKS admits — the upgrade policy beside the zonal shift switch, which is one
/// deployment changing two of them at once, and the control plane log types both enabled and
/// taken away again, which is the one property whose REMOVAL has a documented default to go
/// back to.
const CHANGES: &[Change] = &[
    Change {
        case: "a changed tag value",
        patch: |properties| {
            properties.insert(
                "Tags".to_string(),
                json!([{ "Key": "step", "Value": "v2" }]),
            );
        },
        reported: &[("/tags/step", "v2")],
    },
    Change {
        case: "the public endpoint opened to one CIDR block",
        patch: |properties| {
            properties.insert(
                "ResourcesVpcConfig".to_string(),
                json!({
                    "SubnetIds": [{ "Ref": SUBNET_IDS[0] }, { "Ref": SUBNET_IDS[1] }],
                    "EndpointPublicAccess": true,
                    "EndpointPrivateAccess": true,
                    "PublicAccessCidrs": ["10.92.0.0/16"]
                }),
            );
        },
        reported: &[
            ("/resourcesVpcConfig/endpointPublicAccess", "true"),
            ("/resourcesVpcConfig/publicAccessCidrs/0", "10.92.0.0/16"),
        ],
    },
    Change {
        case: "the authentication mode moved up the ladder",
        patch: |properties| {
            properties.insert(
                "AccessConfig".to_string(),
                json!({ "AuthenticationMode": "API_AND_CONFIG_MAP" }),
            );
        },
        reported: &[("/accessConfig/authenticationMode", "API_AND_CONFIG_MAP")],
    },
    Change {
        case: "the upgrade policy and the zonal shift switch together",
        patch: |properties| {
            properties.insert(
                "UpgradePolicy".to_string(),
                json!({ "SupportType": "EXTENDED" }),
            );
            properties.insert("ZonalShiftConfig".to_string(), json!({ "Enabled": true }));
        },
        reported: &[
            ("/upgradePolicy/supportType", "EXTENDED"),
            ("/zonalShiftConfig/enabled", "true"),
        ],
    },
    Change {
        case: "two control plane log types enabled",
        patch: |properties| {
            properties.insert(
                "Logging".to_string(),
                json!({
                    "ClusterLogging": {
                        "EnabledTypes": [{ "Type": "api" }, { "Type": "audit" }]
                    }
                }),
            );
        },
        // A cluster reports the state of EVERY log type, the enabled group first, each type
        // once and in the order the model declares them — so the enabled group is the one
        // the revision named.
        reported: &[
            ("/logging/clusterLogging/0/enabled", "true"),
            ("/logging/clusterLogging/0/types/0", "api"),
            ("/logging/clusterLogging/0/types/1", "audit"),
        ],
    },
    Change {
        case: "the logging property removed again",
        patch: |properties| {
            properties.remove("Logging");
        },
        // "By default, cluster control plane logs aren't exported": a revision that enables
        // none leaves every type in the DISABLED group, and a type is reported once — so
        // finding `api` there is finding that nothing is enabled.
        reported: &[
            ("/logging/clusterLogging/0/enabled", "false"),
            ("/logging/clusterLogging/0/types/0", "api"),
        ],
    },
];

/// RULE: a changed declaration of a cluster the stack already has is applied to that cluster
/// IN PLACE — so the stack completes, the cluster keeps its identity, and the issuer it
/// published goes on naming this emulator and serving the provider's documents.
///
/// Each row is deployed as the next revision of ONE stack, cumulatively, so every row runs
/// against a cluster that has already taken the changes before it — which is what a client
/// redeploying a template does.
#[tokio::test]
async fn an_in_place_cluster_change_keeps_the_published_issuer_serving() {
    let served_base = "https://127.0.0.1:9297";
    let router = build_router(served_base);
    let stack = "eks-issuer-in-place";
    let cluster_name = "stack-issuer-cluster-in-place";
    let mut properties = first_revision_properties(cluster_name);

    deploy(
        &router,
        "the first revision",
        "CreateStack",
        stack,
        &template(&properties),
    )
    .await;
    let (status, body) = wait_for_stack(&router, "the first revision", stack, CREATE_COMPLETE).await;
    assert_eq!(
        status, CREATE_COMPLETE,
        "case \"the first revision\": expected the stack to complete, got {body} with events {}",
        stack_events(&router, stack).await
    );
    let (issuer, created) = published_issuer(&router, "the first revision", &body).await;
    assert_issuer_is_served_here("the first revision", &issuer, served_base);
    let arn = created["arn"].clone();
    let created_at = created["createdAt"].clone();
    let endpoint = created["endpoint"].clone();

    for change in CHANGES {
        let case = change.case;
        (change.patch)(&mut properties);
        deploy(&router, case, "UpdateStack", stack, &template(&properties)).await;
        let (status, body) = wait_for_stack(&router, case, stack, UPDATE_COMPLETE).await;
        assert_eq!(
            status, UPDATE_COMPLETE,
            "case {case:?}: expected the stack update to complete, got {body} with events {}",
            stack_events(&router, stack).await
        );

        // The change reached Amazon EKS: the cluster reports what the revision declared.
        let (updated_issuer, cluster) = published_issuer(&router, case, &body).await;
        for (pointer, expected) in change.reported {
            let actual = cluster.pointer(pointer).cloned().unwrap_or(Value::Null);
            let expected: Value = serde_json::from_str(expected)
                .unwrap_or_else(|_| Value::String((*expected).to_string()));
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {pointer} to report {expected}, got {actual} in \
                 {cluster}"
            );
        }

        // ...and the cluster is the SAME cluster: the change was applied in place, so
        // nothing a client read out of the stack before it has been invalidated.
        assert_eq!(
            cluster["arn"], arn,
            "case {case:?}: expected the cluster to keep its ARN, got {cluster}"
        );
        assert_eq!(
            cluster["createdAt"], created_at,
            "case {case:?}: expected the cluster to keep its creation instant, got {cluster}"
        );
        assert_eq!(
            cluster["endpoint"], endpoint,
            "case {case:?}: expected the cluster to keep its API server endpoint, got {cluster}"
        );
        assert_eq!(
            updated_issuer, issuer,
            "case {case:?}: expected the cluster to keep the issuer it published, got \
             {updated_issuer:?}"
        );
        assert_eq!(
            cluster["status"],
            json!(CLUSTER_ACTIVE),
            "case {case:?}: expected the cluster {CLUSTER_ACTIVE} once the update completed, \
             got {cluster}"
        );

        // ...and the published issuer is still an address this emulator serves the provider's
        // documents at, which is what a relying party set up before the change follows.
        assert_issuer_is_served_here(case, &issuer, served_base);
        assert_the_issuer_serves_its_provider(&router, case, &issuer).await;

        // The tags CloudFormation gives the resource survive every row: a reconciliation that
        // only ADDED what the revision declared would leave the stack's own provenance tags
        // behind, and one that replaced the whole set would drop them.
        assert_eq!(
            cluster.pointer("/tags/aws:cloudformation:stack-name"),
            Some(&json!(stack)),
            "case {case:?}: expected the propagated stack-name tag to survive, got {cluster}"
        );
    }
}
