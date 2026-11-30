// SPDX-License-Identifier: CC0-1.0

//! The capacity a cluster gives BACK: the Amazon EC2 instances of a cluster that has stopped,
//! and the security groups they were holding, end to end over the wire.
//!
//! Every case drives the real HTTP path — `POST /` with
//! `X-Amz-Target: ElasticMapReduce.<Op>` and an `awsJson1_1` body — through the router's
//! `dispatch`, and reads the instances back out of Amazon EC2 with `DescribeInstances`.
//! Nothing reaches into either service's state struct.
//!
//! THE RULE: "all Amazon EC2 instances have been terminated" is what the end of a cluster's
//! collections means (`InstanceGroupState`), so the instances Amazon EMR launched for a
//! cluster are terminated in the service that owns them however that cluster stopped — the
//! `TerminateJobFlows` call that asked for it, and equally the shutdown a cluster that does
//! not stay up brings on itself ("the cluster runs the steps specified. After the steps
//! complete, the cluster stops", `RunJobFlow` doc). A node that is still running is still a
//! member of the security groups its launch named, which is why the teardown those groups are
//! documented to have — revoke the rules, then delete the groups — only converges for a
//! cluster whose nodes were really released; that teardown itself is
//! `all/managed_security_group_teardown.rs`.
//!
//! Amazon EC2 is mounted BESIDE Amazon EMR on one engine, exactly as the assembled router
//! mounts them.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The zone the subnet every cluster here is placed in lives in.
const ZONE: &str = "us-west-2a";

/// The roles a launch names.
const INSTANCE_PROFILE: &str = "EMR_EC2_DefaultRole";
const SERVICE_ROLE: &str = "EMR_DefaultRole";

/// The release every launch here names.
const RELEASE_LABEL: &str = "emr-7.9.0";

/// The instance type every collection here provisions.
const INSTANCE_TYPE: &str = "m5.xlarge";

/// The state Amazon EC2 reports for an instance that has been terminated
/// (`InstanceState$Name`: `pending | running | shutting-down | terminated | stopping |
/// stopped`).
const EC2_TERMINATED: &str = "terminated";

/// The `InstanceState` Amazon EMR reports for one of its own records by then ("TERMINATED —
/// The instance was terminated", `InstanceState`).
const EMR_TERMINATED: &str = "TERMINATED";

/// How long a wait for a clock-owed move looks for it before giving up, and how often it
/// looks. Deliberately far above what the condition needs — a transient cluster's whole
/// lifecycle is a handful of seconds — so a host running every test of the workspace at once
/// still reaches it. A case ends as soon as its condition holds.
const WAIT_DEADLINE: Duration = Duration::from_secs(240);
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Amazon EMR and Amazon EC2 on one engine, plus an EC2 client over the router's own
/// in-process callback.
struct Emulator {
    router: MultiServiceRouter,
    ec2: ::aws_sdk_ec2::Client,
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_emr_elasticmapreduce::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    let callback = EmbeddedEmulator::from_router(router.clone());
    let config = ::aws_sdk_ec2::Config::builder()
        .behavior_version(::aws_sdk_ec2::config::BehaviorVersion::latest())
        .region(::aws_sdk_ec2::config::Region::new(REGION.to_string()))
        .endpoint_url(format!("https://ec2.{REGION}.amazonaws.com"))
        .credentials_provider(callback.aws_credentials_provider())
        .http_client(callback.http_client())
        .retry_config(::aws_sdk_ec2::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_ec2::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_ec2::config::IdentityCache::no_cache())
        .stalled_stream_protection(::aws_sdk_ec2::config::StalledStreamProtectionConfig::disabled())
        .build();
    Emulator {
        router,
        ec2: ::aws_sdk_ec2::Client::from_conf(config),
    }
}

/// One `awsJson1_1` Amazon EMR call, which must be served.
async fn emr(router: &MultiServiceRouter, operation: &str, body: Value) -> Value {
    let request = ::http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("elasticmapreduce.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("ElasticMapReduce.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=emulator-test-key/20261109/{REGION}/\
                 elasticmapreduce/aws4_request, SignedHeaders=host, Signature=00"
            ),
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "{operation} must answer 200, got {status} with {payload}"
    );
    payload
}

/// A VPC and a subnet of it, both minted by the service that owns them.
async fn network(emulator: &Emulator) -> (String, String) {
    let vpc_id = emulator
        .ec2
        .create_vpc()
        .cidr_block("10.0.0.0/16")
        .send()
        .await
        .expect("EC2 must create the VPC")
        .vpc()
        .and_then(::aws_sdk_ec2::types::Vpc::vpc_id)
        .expect("CreateVpc reports the VPC it minted")
        .to_string();
    let subnet_id = emulator
        .ec2
        .create_subnet()
        .vpc_id(&vpc_id)
        .cidr_block("10.0.1.0/24")
        .availability_zone(ZONE)
        .send()
        .await
        .expect("EC2 must create the subnet")
        .subnet()
        .and_then(::aws_sdk_ec2::types::Subnet::subnet_id)
        .expect("CreateSubnet reports the subnet it minted")
        .to_string();
    (vpc_id, subnet_id)
}

/// One security group of `vpc_id`, as the caller that polices its own groups creates it.
async fn security_group(emulator: &Emulator, vpc_id: &str, name: &str) -> String {
    emulator
        .ec2
        .create_security_group()
        .vpc_id(vpc_id)
        .group_name(name)
        .description(format!("{name} for an Amazon EMR cluster"))
        .send()
        .await
        .expect("EC2 must create the security group")
        .group_id()
        .expect("CreateSecurityGroup reports the group it minted")
        .to_string()
}

/// The instances `ListInstances` reports for `cluster_id`, as `(Ec2InstanceId, state)`.
async fn listed_instances(emulator: &Emulator, cluster_id: &str) -> Vec<(String, String)> {
    emr(
        &emulator.router,
        "ListInstances",
        json!({ "ClusterId": cluster_id }),
    )
    .await["Instances"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|instance| {
            Some((
                instance["Ec2InstanceId"].as_str()?.to_string(),
                instance["Status"]["State"].as_str().unwrap_or_default().to_string(),
            ))
        })
        .collect()
}

/// The state Amazon EC2 reports for `ec2_instance_id`, and `None` once it holds no such
/// instance at all.
async fn ec2_state(emulator: &Emulator, ec2_instance_id: &str) -> Option<String> {
    emulator
        .ec2
        .describe_instances()
        .instance_ids(ec2_instance_id)
        .send()
        .await
        .ok()?
        .reservations()
        .iter()
        .flat_map(|reservation| reservation.instances())
        .find(|instance| instance.instance_id() == Some(ec2_instance_id))
        .and_then(|instance| instance.state())
        .and_then(|state| state.name())
        .map(|name| name.as_str().to_string())
}

/// Look until `cluster_id` has reached a terminal state, reporting the instances it holds
/// records for — which a terminated cluster keeps ("provides information for all active
/// Amazon EC2 instances and Amazon EC2 instances terminated in the last 30 days",
/// `ListInstances` doc).
async fn settled_cluster(emulator: &Emulator, case: &str, cluster_id: &str) -> Vec<String> {
    let deadline = Instant::now() + WAIT_DEADLINE;
    loop {
        let state = emr(
            &emulator.router,
            "DescribeCluster",
            json!({ "ClusterId": cluster_id }),
        )
        .await["Cluster"]["Status"]["State"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if state.starts_with("TERMINATED") {
            // The records are read AFTER the cluster has reported itself terminal, and looked
            // at again while any of them is still catching up: a reading taken BEFORE that
            // answer can only be older than it, and the move each record owes is one the
            // clock makes due rather than one this call waits a fixed time for.
            let listed = listed_instances(emulator, cluster_id).await;
            let settled = !listed.is_empty()
                && listed
                    .iter()
                    .all(|(_, instance_state)| instance_state == EMR_TERMINATED);
            if settled {
                return listed
                    .into_iter()
                    .map(|(ec2_instance_id, _)| ec2_instance_id)
                    .collect();
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the cluster must hold records for the instances it ran on and \
                 report every one of them as {EMR_TERMINATED} once it has stopped, got \
                 {listed:?}"
            );
        } else {
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the cluster must reach a terminal state, got {state:?}"
            );
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look until Amazon EC2 reports `ec2_instance_id` as terminated, which is a move the clock
/// owes once Amazon EMR has asked for it.
async fn settled_instance(emulator: &Emulator, case: &str, cluster_id: &str, ec2_instance_id: &str) {
    let deadline = Instant::now() + WAIT_DEADLINE;
    loop {
        let state = ec2_state(emulator, ec2_instance_id).await;
        if state.as_deref() == Some(EC2_TERMINATED) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: Amazon EC2 must report {ec2_instance_id} as {EC2_TERMINATED} once \
             the cluster that launched it has stopped, got {state:?}"
        );
        // Reporting the cluster is what carries the release the clock owes through to the
        // service that owns instances, so the look that waits for it also drives it.
        let _ = listed_instances(emulator, cluster_id).await;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One row of the table: how the cluster stops.
struct Case {
    label: &'static str,
    /// Whether the cluster stays up once its queue has run, so only a call stops it.
    stays_up: bool,
    /// Whether the launch queues a step for it to run first.
    with_a_step: bool,
}

/// THE RULE over the ways a cluster stops: its instances are terminated in the service that
/// owns them, and the groups they ran behind are then free of them.
///
/// The rows differ along what the rule generalises over: who stops the cluster (a
/// `TerminateJobFlows` call, or the cluster's own shutdown once its queue has run) and whether
/// there was a step in that queue at all.
#[tokio::test]
async fn a_cluster_that_has_stopped_leaves_none_of_its_instances_running() {
    let cases = [
        Case {
            label: "a transient cluster with an empty queue",
            stays_up: false,
            with_a_step: false,
        },
        Case {
            label: "a transient cluster that runs a step first",
            stays_up: false,
            with_a_step: true,
        },
        Case {
            label: "a cluster that stays up until a call stops it",
            stays_up: true,
            with_a_step: false,
        },
    ];

    for case in cases {
        let label = case.label;
        let emulator = emulator();
        let (vpc_id, subnet_id) = network(&emulator).await;
        let primary = security_group(&emulator, &vpc_id, "emr-primary").await;
        let core = security_group(&emulator, &vpc_id, "emr-core").await;
        let mut request = json!({
            "Name": label,
            "ReleaseLabel": RELEASE_LABEL,
            "JobFlowRole": INSTANCE_PROFILE,
            "ServiceRole": SERVICE_ROLE,
            "Instances": {
                "Ec2SubnetId": subnet_id,
                "InstanceCount": 2,
                "MasterInstanceType": INSTANCE_TYPE,
                "SlaveInstanceType": INSTANCE_TYPE,
                "KeepJobFlowAliveWhenNoSteps": case.stays_up,
                "EmrManagedMasterSecurityGroup": primary,
                "EmrManagedSlaveSecurityGroup": core,
            },
        });
        if case.with_a_step {
            request["Steps"] = json!([{
                "Name": "a step of the queue",
                "HadoopJarStep": {
                    "Jar": "command-runner.jar",
                    "Args": ["echo", "released"],
                },
            }]);
        }
        let cluster_id = emr(&emulator.router, "RunJobFlow", request).await["JobFlowId"]
            .as_str()
            .expect("RunJobFlow answers a JobFlowId")
            .to_string();

        // The cluster's nodes are up and behind the groups the launch named, which is what
        // their release has to take away again.
        let launched = listed_instances(&emulator, &cluster_id).await;
        assert!(
            !launched.is_empty(),
            "case {label:?}: the cluster must report the instances it was launched with, got \
             none"
        );

        if case.stays_up {
            emr(
                &emulator.router,
                "TerminateJobFlows",
                json!({ "JobFlowIds": [cluster_id.clone()] }),
            )
            .await;
        }
        let ec2_instance_ids = settled_cluster(&emulator, label, &cluster_id).await;
        for ec2_instance_id in &ec2_instance_ids {
            settled_instance(&emulator, label, &cluster_id, ec2_instance_id).await;
        }
    }
}
