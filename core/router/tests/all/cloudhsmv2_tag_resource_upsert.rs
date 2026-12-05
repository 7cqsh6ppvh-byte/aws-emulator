// SPDX-License-Identifier: CC0-1.0

//! `TagResource` on AWS CloudHSM V2, driven on the ASSEMBLED emulator and across the two
//! services one such call needs.
//!
//! The rule: a tagging call takes each tag of the request and, keyed by the tag's KEY,
//! either replaces the value the named resource already holds for that key or adds the
//! pair, leaving every other tag of the resource as it was, and a following read of that
//! resource — `ListTags` or `DescribeClusters` — reports exactly those tags.
//!
//! It is here, with the cross-service suites, because the resource a case tags spans TWO
//! services: a CloudHSM cluster exists only in a subnet the ACCOUNT has, and a subnet is
//! Amazon EC2's resource, so the cluster is placed in a subnet EC2 itself minted on the
//! same engine rather than in an identifier this suite made up. The rule's own table —
//! every character class the modelled tag pattern allows, the modelled length maxima, the
//! tag ceiling and every refusal — is the owning crate's
//! (`services/service-com-amazonaws-cloudhsmv2-baldrapiservice/tests/all/cluster_lifecycle.rs`);
//! what this suite adds is that the same rule holds through the whole router.
//!
//! Assembling the router costs stack, so it runs on an explicitly sized thread for the same
//! reason `cloudhsm_signing_name_routing.rs` does.

use std::collections::BTreeMap;
use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// Keep this at or above the size the router suites that assemble the whole emulator use.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The region every request here is signed for, and the region the subnet below is in:
/// CloudHSM V2 names a cluster's Availability Zones from the request's credential scope.
const REGION: &str = "us-east-1";

/// A SigV4 credential scope naming CloudHSM's signing name in [`REGION`].
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/cloudhsm/aws4_request, \
     SignedHeaders=host, Signature=0123456789abcdef";

/// The endpoint host CloudHSM V2's own traffic carries.
const HOST: &str = "cloudhsmv2.us-east-1.amazonaws.com";

/// The service CloudHSM V2 names itself by in `X-Amz-Target`.
const SERVICE: &str = "BaldrApiService";

/// The EC2 API version an ec2Query body names.
const EC2_API_VERSION: &str = "2016-11-15";

/// The modelled error answering a request that names a resource the account does not hold.
const NOT_FOUND: &str = "CloudHsmResourceNotFoundException";

/// A cluster identifier inside the modelled `ResourceId` pattern
/// (`^(?:cluster|backup)-[2-7a-zA-Z]{11,16}$`) that no account holds.
const UNHELD_CLUSTER: &str = "cluster-aaaaaaaaaaa2";

/// Call one CloudHSM V2 operation over the awsJson wire, answering the status and the
/// decoded body.
async fn cloudhsm(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{HOST}/"))
        .header("host", HOST)
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{SERVICE}.{operation}"))
        .header("authorization", AUTHORIZATION)
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("the input is JSON"),
        ))
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let decoded: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, decoded)
}

/// [`cloudhsm`] where the call must succeed, answered with its body.
async fn ok(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, response) = cloudhsm(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected {operation} to answer 200, got {status} {response}"
    );
    response
}

/// One subnet of the account, as EC2 itself mints it: a VPC of this suite's own and one
/// subnet in it, in a zone of [`REGION`].
async fn ec2_subnet(router: &MultiServiceRouter) -> String {
    let vpc = element(
        &ec2(router, "CreateVpc", &[("CidrBlock", "10.91.0.0/16")]).await,
        "vpcId",
    );
    let zone = format!("{REGION}a");
    element(
        &ec2(
            router,
            "CreateSubnet",
            &[
                ("VpcId", vpc.as_str()),
                ("CidrBlock", "10.91.1.0/24"),
                ("AvailabilityZone", zone.as_str()),
            ],
        )
        .await,
        "subnetId",
    )
}

/// One ec2Query action that must succeed, answered with its XML body.
async fn ec2(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> String {
    let mut body = format!("Action={action}&Version={EC2_API_VERSION}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", "ec2.us-east-1.amazonaws.com")
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 \
             Credential=AKIDEXAMPLE/20260101/us-east-1/ec2/aws4_request, \
             SignedHeaders=host, Signature=0123456789abcdef",
        )
        .body(bytes::Bytes::from(body))
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body().as_ref()).to_string();
    assert_eq!(
        status, 200,
        "setup: EC2 {action} must succeed, got {status} with {text}"
    );
    text
}

/// A reported `TagList` as a key -> value map, so an assertion reads either reader's answer.
fn pairs(reported: &[Value]) -> BTreeMap<String, String> {
    reported
        .iter()
        .map(|tag| {
            (
                tag["Key"].as_str().unwrap_or_default().to_string(),
                tag["Value"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// `tags` as the map the assertions below compare against.
fn expected(tags: &[(&str, &str)]) -> BTreeMap<String, String> {
    tags.iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// The tags both readers of the cluster's state report, which must be the same map.
async fn tags_of(
    router: &MultiServiceRouter,
    case: &str,
    cluster_id: &str,
) -> BTreeMap<String, String> {
    let listed = ok(
        router,
        case,
        "ListTags",
        &json!({ "ResourceId": cluster_id }),
    )
    .await;
    let listed = pairs(
        listed["TagList"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected the required TagList, got {listed}")),
    );

    let described = ok(
        router,
        case,
        "DescribeClusters",
        &json!({ "Filters": { "clusterIds": [cluster_id] } }),
    )
    .await;
    let reported = described["Clusters"][0]["TagList"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let projected = pairs(&reported);
    assert_eq!(
        listed, projected,
        "case {case:?}: ListTags and DescribeClusters must report one state, got {listed:?} \
         and {projected:?}"
    );
    listed
}

#[test]
fn cloudhsmv2_tags_written_through_the_router_are_the_ones_its_readers_report() {
    std::thread::Builder::new()
        .name("cloudhsmv2-tag-resource".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("build a current-thread runtime");
            runtime.block_on(async {
                let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
                let mut router = build_router(engine);
                // Signature verification belongs to the emulator, not to these cases.
                router.set_request_authentication(false);

                // The subnet the cluster is placed in, minted by EC2 itself on this same
                // engine — the only kind of identifier CloudHSM V2 can resolve.
                let subnet = ec2_subnet(&router).await;

                let case = "a cluster of the account, created untagged";
                let created = ok(
                    &router,
                    case,
                    "CreateCluster",
                    &json!({ "HsmType": "hsm2m.medium", "SubnetIds": [subnet] }),
                )
                .await;
                let cluster_id = created["Cluster"]["ClusterId"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: no cluster id in {created}"))
                    .to_string();
                let carried = tags_of(&router, case, &cluster_id).await;
                assert!(
                    carried.is_empty(),
                    "case {case:?}: expected no tags on an untagged cluster, got {carried:?}"
                );

                // Two keys the cluster does not carry: both are added.
                let case = "two tags added at once";
                ok(
                    &router,
                    case,
                    "TagResource",
                    &json!({
                        "ResourceId": cluster_id,
                        "TagList": [
                            { "Key": "Team", "Value": "crypto" },
                            { "Key": "Env", "Value": "dev" },
                        ],
                    }),
                )
                .await;
                let carried = tags_of(&router, case, &cluster_id).await;
                assert_eq!(
                    carried,
                    expected(&[("Env", "dev"), ("Team", "crypto")]),
                    "case {case:?}: got {carried:?}"
                );

                // One key it carries and one it does not: the first is overwritten where it
                // is, the second added, and the untouched tag stays as it was.
                let case = "one key overwritten and one added";
                ok(
                    &router,
                    case,
                    "TagResource",
                    &json!({
                        "ResourceId": cluster_id,
                        "TagList": [
                            { "Key": "Env", "Value": "prod" },
                            { "Key": "Owner", "Value": "security" },
                        ],
                    }),
                )
                .await;
                let carried = tags_of(&router, case, &cluster_id).await;
                assert_eq!(
                    carried,
                    expected(&[
                        ("Env", "prod"),
                        ("Owner", "security"),
                        ("Team", "crypto"),
                    ]),
                    "case {case:?}: got {carried:?}"
                );

                // An identifier the account holds no resource for is refused as a missing
                // resource, in the one sentence CloudHSM refuses an identifier it cannot
                // resolve with.
                let case = "an identifier the account holds no cluster for";
                let (status, response) = cloudhsm(
                    &router,
                    "TagResource",
                    &json!({
                        "ResourceId": UNHELD_CLUSTER,
                        "TagList": [{ "Key": "Team", "Value": "crypto" }],
                    }),
                )
                .await;
                let code = response
                    .get("__type")
                    .and_then(Value::as_str)
                    .unwrap_or("<no __type>");
                assert_eq!(
                    (status, code.contains(NOT_FOUND)),
                    (400, true),
                    "case {case:?}: expected 400 {NOT_FOUND}, got {status} {response}"
                );
                assert_eq!(
                    response["Message"].as_str().unwrap_or_default(),
                    format!("The resource '{UNHELD_CLUSTER}' was not found."),
                    "case {case:?}: got {response}"
                );
            });
        })
        .expect("spawn the tagging-check thread")
        .join()
        .expect("the tagging check must pass");
}
