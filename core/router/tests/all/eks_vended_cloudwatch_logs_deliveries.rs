// SPDX-License-Identifier: CC0-1.0

//! Two axes of what an Amazon EKS cluster DELIVERS into CloudWatch Logs that the suites beside
//! this one do not reach: the control-plane log group a cluster whose CREATE carried no enabled
//! log type owes once an update enables one, and the Container Insights agent's grant read as a
//! set of CloudWatch Logs PERMISSIONS rather than as the name of one managed policy.
//!
//! The two rules under test, each one level more general than the request a recording carries:
//!
//! * **Control plane logging.** `LogSetup$enabled` is "If a log type is enabled, that log type
//!   exports its control plane logs to CloudWatch Logs. If a log type isn't enabled, that log
//!   type doesn't export its control plane logs", and `UpdateClusterConfig` enables or disables
//!   that export through an asynchronous `Update` whose `DescribeUpdate` status reaches
//!   `Successful`. So while a cluster enables NO type nothing of it exists in CloudWatch Logs,
//!   and once an update that enables one reports `Successful` the cluster's own log group is
//!   served and the enabled type has a stream in it named after the control-plane component
//!   whose logs it carries. The rows here differ along the shape of the configuration the
//!   CREATE carried — which is the axis `eks_disabled_logging_then_enabled_reaches_cloudwatch_logs.rs`
//!   (always all-disabled) and `eks_control_plane_logging_changed_again.rs` (always an update
//!   over an earlier update) hold fixed: no `logging` member at all, and a configuration that
//!   disables only SOME of the declared types — beside the control row whose update enables
//!   nothing.
//! * **Container Insights.** The CloudWatch agent the `amazon-cloudwatch-observability` add-on
//!   runs writes AS the IAM role the account put in force on its published Kubernetes service
//!   account, so the delivery follows the CloudWatch Logs writes that role is PERMITTED — all of
//!   `logs:CreateLogGroup`, `logs:CreateLogStream` and `logs:PutLogEvents`, however the grant is
//!   written and whichever published build of the add-on is installed. The rows here differ
//!   along where the grant comes from (a CUSTOMER-managed policy of the account, not only the
//!   managed policy Amazon Web Services publishes) and along how complete it is (all three
//!   writes against only one of them), and every row installs an EXPLICITLY named published v5
//!   build chosen out of `DescribeAddonVersions` rather than the default build — the axes
//!   `eks_container_insights_performance_delivery.rs` holds fixed.
//!
//! The harness is that suite's, exported from it rather than copied: the CloudWatch Logs driver,
//! the poll helpers, the role and cluster builders and the EMF assertions all come from
//! `eks_container_insights_performance_delivery`, so the two suites cannot drift in what they
//! mean by a delivery. Only the rows and the readers these axes need live here.
//!
//! Assembling the whole router costs stack (see `boot_serve.rs`), so it is built — and the
//! requests driven — on a sized thread.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::eks_container_insights_performance_delivery::{
    assert_emf_about, attach_policy, bind_agent_role, cluster_with_a_node, created_role,
    default_subnets, delivered_messages, describe_addon, logs, performance_messages, read_until,
    published_agent_service_account, ABSENCE_LOOKS, AGENT_POLICY, AGENT_SERVICE_ACCOUNT,
    BOOT_STACK_SIZE, OBSERVABILITY_ADDON, POLLS, POLL_INTERVAL, WORKER_NODE_POLICY,
};
use crate::eks_wire::{cluster_body, eks, Answer};
use crate::query_wire::element;

/// The five members of the model's `LogType` enum, in the order it declares them — the types a
/// `logging` configuration turns on and off independently.
const LOG_TYPES: &[&str] = &[
    "api",
    "audit",
    "authenticator",
    "controllerManager",
    "scheduler",
];

/// The add-on that runs the EKS Pod Identity agent, which a client installs before it binds a
/// role to a workload's service account.
const POD_IDENTITY_ADDON: &str = "eks-pod-identity-agent";

/// The three CloudWatch Logs writes ONE delivery makes, as the IAM actions they are authorized
/// as: the agent creates the cluster's group and its own stream in it, and then writes the
/// records. A grant short of any of them is short of the delivery.
const AGENT_WRITES: &[&str] = &[
    "logs:CreateLogGroup",
    "logs:CreateLogStream",
    "logs:PutLogEvents",
];

/// The log group one cluster's control plane logs are exported to.
fn cluster_log_group(cluster: &str) -> String {
    format!("/aws/eks/{cluster}/cluster")
}

/// Read one cluster back — the call a client polls, and the one that makes any export its stored
/// configuration still owes.
fn describe_cluster(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    cluster: &str,
) -> Answer {
    eks(router, runtime, "GET", &format!("/clusters/{cluster}"), None)
}

/// Create the cluster `name`, carrying `logging` when a row has one, and wait for it to report
/// ACTIVE — an update may only be started on an active cluster.
fn active_cluster(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    name: &str,
    subnets: &[String],
    logging: Option<&Value>,
) {
    let mut body = cluster_body(name, subnets);
    if let Some(logging) = logging {
        body["logging"] = logging.clone();
    }
    let created = eks(router, runtime, "POST", "/clusters", Some(body));
    assert_eq!(
        created.status, 200,
        "setup: the cluster {name:?} must be created, got {created:?} ({})",
        created.message()
    );
    read_until(
        "the cluster to reach ACTIVE",
        || describe_cluster(router, runtime, name),
        |answer| answer.body["cluster"]["status"] == json!("ACTIVE"),
    );
}

/// Whether CloudWatch Logs serves `group`, found the way a client finds it: `DescribeLogGroups`
/// on that name as a prefix.
fn holds_log_group(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    group: &str,
) -> bool {
    let answer = logs(
        router,
        runtime,
        "DescribeLogGroups",
        &json!({ "logGroupNamePrefix": group }),
    );
    if answer.status != 200 {
        return false;
    }
    answer.body["logGroups"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .any(|held| held["logGroupName"] == json!(group))
}

/// The streams `group` holds whose names begin with `prefix`, as a client reads them.
fn streams_under(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    group: &str,
    prefix: &str,
) -> Vec<String> {
    let answer = logs(
        router,
        runtime,
        "DescribeLogStreams",
        &json!({ "logGroupName": group, "logStreamNamePrefix": prefix }),
    );
    if answer.status != 200 {
        return Vec::new();
    }
    answer.body["logStreams"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|held| held["logStreamName"].as_str().map(str::to_string))
        .collect()
}

/// One `LogSetup` entry as a request writes it.
fn setup(types: &[&str], enabled: bool) -> Value {
    json!({ "types": types, "enabled": enabled })
}

/// One `logging` member built out of its entries.
fn logging(entries: Vec<Value>) -> Value {
    json!({ "clusterLogging": entries })
}

/// One row of the control plane logging table.
struct LoggingRow {
    case: &'static str,
    cluster: &'static str,
    /// The `logging` member the CREATE carries, or `None` for a create with no such member.
    created: Option<Value>,
    /// The log type the later update enables and the control plane component whose name its
    /// stream carries, or `None` for the control row whose update enables nothing.
    enable: Option<(&'static str, &'static str)>,
}

/// The table. Every type named is a member of `LogType`; the component each type's streams are
/// named after is the one the Amazon EKS control plane logging documentation publishes for it.
fn logging_rows() -> Vec<LoggingRow> {
    vec![
        LoggingRow {
            case: "a cluster created with no logging member, then api enabled",
            cluster: "vended-logs-absent-api",
            created: None,
            enable: Some(("api", "kube-apiserver")),
        },
        LoggingRow {
            case: "two types disabled at create, then a type the issue did not cite enabled",
            cluster: "vended-logs-twooff-scheduler",
            created: Some(logging(vec![setup(&["api", "audit"], false)])),
            enable: Some(("scheduler", "kube-scheduler")),
        },
        LoggingRow {
            case: "every declared type disabled, then an update that enables nothing",
            cluster: "vended-logs-alloff-none",
            created: Some(logging(vec![setup(LOG_TYPES, false)])),
            enable: None,
        },
    ]
}

/// Hold for [`ABSENCE_LOOKS`] looks that CloudWatch Logs serves no `group`, reading the cluster
/// between looks — the call that would make an export its configuration owed, so the absence is
/// given every chance the positive rows need.
fn assert_group_absent(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    cluster: &str,
    group: &str,
    case: &str,
    why: &str,
) {
    for _ in 0..ABSENCE_LOOKS {
        assert!(
            !holds_log_group(router, runtime, group),
            "case {case:?}: {why}, so {group:?} must not exist"
        );
        describe_cluster(router, runtime, cluster);
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Start the update this row asks for and answer its `updateId`.
fn start_logging_update(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    row: &LoggingRow,
) -> String {
    let enabled = match row.enable {
        Some((log_type, _)) => setup(&[log_type], true),
        None => setup(&[], true),
    };
    let answer = eks(
        router,
        runtime,
        "POST",
        &format!("/clusters/{}/update-config", row.cluster),
        Some(json!({ "logging": logging(vec![enabled]) })),
    );
    assert_eq!(
        answer.status, 200,
        "case {:?}: the logging update must be accepted, got {answer:?} ({})",
        row.case,
        answer.message()
    );
    assert_eq!(
        answer.body["update"]["type"],
        json!("LoggingUpdate"),
        "case {:?}: a logging change is a LoggingUpdate, got {}",
        row.case,
        answer.body["update"]
    );
    answer.body["update"]["id"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: the update must carry an id, got {}",
                row.case, answer.body["update"]
            )
        })
        .to_string()
}

// ---------------------------------------------------------------------------
// RULE: while a cluster enables no control plane log type nothing of it exists in
// CloudWatch Logs; once an update that enables one reports Successful, the cluster's
// own group is served and that type has a stream named after its component.
// ---------------------------------------------------------------------------

#[test]
fn enabling_a_log_type_on_a_cluster_created_without_one_serves_its_group_and_stream() {
    std::thread::Builder::new()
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

            let subnets = default_subnets(&router, &runtime);

            for row in logging_rows() {
                let case = row.case;
                let cluster = row.cluster;
                let group = cluster_log_group(cluster);
                active_cluster(&router, &runtime, cluster, &subnets, row.created.as_ref());

                assert_group_absent(
                    &router,
                    &runtime,
                    cluster,
                    &group,
                    case,
                    "the created cluster enables no control plane log type",
                );

                let update_id = start_logging_update(&router, &runtime, &row);
                let settled = read_until(
                    "the logging update to reach a terminal status",
                    || {
                        eks(
                            &router,
                            &runtime,
                            "GET",
                            &format!("/clusters/{cluster}/updates/{update_id}"),
                            None,
                        )
                    },
                    |answer| {
                        answer.body["update"]["status"].is_string()
                            && answer.body["update"]["status"] != json!("InProgress")
                    },
                );
                assert_eq!(
                    settled.body["update"]["status"],
                    json!("Successful"),
                    "case {case:?}: the logging update must succeed, got {}",
                    settled.body["update"]
                );

                let Some((log_type, component)) = row.enable else {
                    // THE CONTROL: an update that enables no type exports nothing, so the
                    // group is still absent — which is what makes an enabling update
                    // observably different from any other.
                    assert_group_absent(
                        &router,
                        &runtime,
                        cluster,
                        &group,
                        case,
                        "the settled update enables no log type",
                    );
                    continue;
                };

                let mut found = false;
                for _ in 0..POLLS {
                    if holds_log_group(&router, &runtime, &group) {
                        found = true;
                        break;
                    }
                    describe_cluster(&router, &runtime, cluster);
                    std::thread::sleep(POLL_INTERVAL);
                }
                assert!(
                    found,
                    "case {case:?}: enabling {log_type:?} must serve {group:?}, which \
                     DescribeLogGroups never listed"
                );

                // One stream for the enabled type, named after the control plane component
                // whose logs it carries. The suffix is the service's own, so the assertion is
                // on the component and on the suffix being hex — which is what tells
                // `kube-apiserver-<id>` from `kube-apiserver-audit-<id>`.
                let prefix = format!("{component}-");
                let mut named: Vec<String> = Vec::new();
                for _ in 0..POLLS {
                    named = streams_under(&router, &runtime, &group, &prefix);
                    if !named.is_empty() {
                        break;
                    }
                    describe_cluster(&router, &runtime, cluster);
                    std::thread::sleep(POLL_INTERVAL);
                }
                assert!(
                    !named.is_empty(),
                    "case {case:?}: enabling {log_type:?} must open a stream named {prefix:?} \
                     plus a suffix in {group:?}, got none"
                );
                for stream in &named {
                    let suffix = stream.strip_prefix(&prefix).unwrap_or_default();
                    assert!(
                        !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_hexdigit()),
                        "case {case:?}: the stream of {log_type:?} must be {prefix:?} plus the \
                         cluster's own hex suffix, got {stream:?}"
                    );
                }
            }
        })
        .expect("a sized thread")
        .join()
        .expect("the suite to run");
}

// ---------------------------------------------------------------------------
// RULE: the Container Insights agent delivers as the role bound to its published
// service account, so the delivery follows the CloudWatch Logs writes that role is
// permitted — however the grant is written, and whichever published build is installed.
// ---------------------------------------------------------------------------

/// Create a CUSTOMER-MANAGED policy of this account allowing `actions`, and answer its ARN — a
/// grant the account wrote itself rather than an entry of AWS's own catalog.
fn created_customer_policy(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    name: &str,
    actions: &[&str],
) -> String {
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": actions, "Resource": "*" }]
    })
    .to_string();
    let created = crate::eks_wire::iam(
        router,
        runtime,
        "CreatePolicy",
        &[("PolicyName", name), ("PolicyDocument", &document)],
    );
    assert_eq!(
        created.status, 200,
        "setup: the policy {name:?} must be created, got {created:?}"
    );
    let arn = element(&created.text, "Arn");
    assert!(
        arn.starts_with("arn:"),
        "setup: CreatePolicy must report the policy's ARN, got {arn:?}"
    );
    arn
}

/// Install `addon` on `cluster` — at `version` when one is named — and wait for it to report
/// ACTIVE, then require it to report back the version it was installed at.
fn active_addon(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    cluster: &str,
    addon: &str,
    version: Option<&str>,
) {
    let mut body = json!({ "addonName": addon });
    if let Some(version) = version {
        body["addonVersion"] = json!(version);
    }
    let created = eks(
        router,
        runtime,
        "POST",
        &format!("/clusters/{cluster}/addons"),
        Some(body),
    );
    assert_eq!(
        created.status, 200,
        "setup: {addon:?} must be installed on {cluster:?}, got {created:?} ({})",
        created.message()
    );
    let settled = read_until(
        "the add-on to reach ACTIVE",
        || {
            eks(
                router,
                runtime,
                "GET",
                &format!("/clusters/{cluster}/addons/{addon}"),
                None,
            )
        },
        |answer| answer.body["addon"]["status"] == json!("ACTIVE"),
    );
    if let Some(version) = version {
        assert_eq!(
            settled.body["addon"]["addonVersion"],
            json!(version),
            "setup: the add-on must report the version it was installed at, got {}",
            settled.body["addon"]
        );
    }
}

/// The Kubernetes version the cluster `name` reports, which is what the add-on catalog is read
/// for.
fn cluster_version(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    name: &str,
) -> String {
    let answer = describe_cluster(router, runtime, name);
    answer.body["cluster"]["version"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: the cluster must report its version, got {answer:?}"))
        .to_string()
}

/// The versions `DescribeAddonVersions` publishes for `addon` on the Kubernetes release
/// `release`, in the order reported.
fn published_versions(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    addon: &str,
    release: &str,
) -> Vec<String> {
    let answer = eks(
        router,
        runtime,
        "GET",
        &format!("/addons/supported-versions?addonName={addon}&kubernetesVersion={release}"),
        None,
    );
    assert_eq!(
        answer.status, 200,
        "setup: DescribeAddonVersions must be served, got {answer:?}"
    );
    let published = answer.body["addons"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|entry| entry["addonName"] == json!(addon))
        .unwrap_or_else(|| {
            panic!(
                "setup: the catalog must publish {addon:?}, got {}",
                answer.text
            )
        });
    published["addonVersions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|build| build["addonVersion"].as_str().map(str::to_string))
        .collect()
}

/// A published version as the numbers it orders by, so `v5.10.0` sorts above `v5.2.0`.
fn version_order(version: &str) -> Vec<u64> {
    version
        .trim_start_matches('v')
        .split(['.', '-'])
        .map(|part| part.parse::<u64>().unwrap_or(0))
        .collect()
}

/// The HIGHEST version of `versions` whose major line is `major` — the pick a client makes when
/// it installs a named line of an add-on rather than the default build.
fn highest_of_line(versions: &[String], major: u32) -> Option<String> {
    let wanted = format!("v{major}.");
    let mut matching: Vec<&String> = versions
        .iter()
        .filter(|version| version.starts_with(&wanted))
        .collect();
    matching.sort_by_key(|version| version_order(version.as_str()));
    matching.pop().map(ToString::to_string)
}

/// Where a row's agent role gets its grant from, and how complete that grant is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grant {
    /// A customer-managed policy of the account allowing all three writes.
    CustomerManagedWrites,
    /// A customer-managed policy of the account allowing only the put — not enough for the
    /// delivery the agent makes — and nothing attached afterwards.
    CustomerManagedPutOnly,
    /// A customer-managed policy allowing only the put, then the managed policy Amazon Web
    /// Services publishes for a CloudWatch agent attached to the SAME role.
    PutOnlyThenManaged,
}

/// One row of the Container Insights table.
struct InsightsRow {
    case: &'static str,
    cluster: &'static str,
    node_role: &'static str,
    agent_role: &'static str,
    policy_name: &'static str,
    grant: Grant,
}

const INSIGHTS_ROWS: &[InsightsRow] = &[
    InsightsRow {
        case: "a bound role granted the three writes by a customer-managed policy",
        cluster: "vended-insights-customer",
        node_role: "vendedInsightsCustomerNodeRole",
        agent_role: "vendedInsightsCustomerAgentRole",
        policy_name: "vendedInsightsAgentWrites",
        grant: Grant::CustomerManagedWrites,
    },
    InsightsRow {
        case: "a bound role granted only logs:PutLogEvents",
        cluster: "vended-insights-partial",
        node_role: "vendedInsightsPartialNodeRole",
        agent_role: "vendedInsightsPartialAgentRole",
        policy_name: "vendedInsightsAgentPutOnly",
        grant: Grant::CustomerManagedPutOnly,
    },
    InsightsRow {
        case: "a bound role short of two writes, then given the managed agent policy",
        cluster: "vended-insights-completed",
        node_role: "vendedInsightsCompletedNodeRole",
        agent_role: "vendedInsightsCompletedAgentRole",
        policy_name: "vendedInsightsCompletedPutOnly",
        grant: Grant::PutOnlyThenManaged,
    },
];

#[test]
fn a_version_pinned_insights_agent_delivers_on_the_writes_its_role_is_permitted() {
    std::thread::Builder::new()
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

            let subnets = default_subnets(&router, &runtime);

            for row in INSIGHTS_ROWS {
                let case = row.case;
                let cluster = row.cluster;
                let node_role = created_role(
                    &router,
                    &runtime,
                    row.node_role,
                    "ec2.amazonaws.com",
                    &[WORKER_NODE_POLICY],
                );
                // The grant the row starts the agent's role with: a policy the ACCOUNT wrote,
                // whose statements are what the delivery is held to.
                let actions: &[&str] = match row.grant {
                    Grant::CustomerManagedWrites => AGENT_WRITES,
                    Grant::CustomerManagedPutOnly | Grant::PutOnlyThenManaged => {
                        &["logs:PutLogEvents"]
                    }
                };
                let policy =
                    created_customer_policy(&router, &runtime, row.policy_name, actions);
                let agent_role = created_role(
                    &router,
                    &runtime,
                    row.agent_role,
                    "pods.eks.amazonaws.com",
                    &[policy.as_str()],
                );

                cluster_with_a_node(&router, &runtime, cluster, &node_role, &subnets);
                // The EKS Pod Identity agent a client installs before it binds a role.
                active_addon(&router, &runtime, cluster, POD_IDENTITY_ADDON, None);
                bind_agent_role(&router, &runtime, cluster, &agent_role);

                // The version pick a client makes: the highest published build of the agent's
                // current major line for THIS cluster's Kubernetes version.
                let release = cluster_version(&router, &runtime, cluster);
                let versions =
                    published_versions(&router, &runtime, OBSERVABILITY_ADDON, &release);
                let pinned = highest_of_line(&versions, 5).unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: the catalog must publish a v5 build of \
                         {OBSERVABILITY_ADDON} for {release}, got {versions:?}"
                    )
                });
                active_addon(
                    &router,
                    &runtime,
                    cluster,
                    OBSERVABILITY_ADDON,
                    Some(&pinned),
                );
                // The pair the rows bind a role to is the pair this add-on PUBLISHES.
                let published = published_agent_service_account(&router, &runtime, cluster);
                assert_eq!(
                    published, AGENT_SERVICE_ACCOUNT,
                    "case {case:?}: the add-on's published service account must be the one \
                     this suite binds, got {published:?}"
                );

                if row.grant == Grant::CustomerManagedWrites {
                    // A grant the account wrote itself is a grant: the delivery follows the
                    // permissions, not the name of any one policy.
                    let delivered = delivered_messages(&router, &runtime, cluster, POLLS);
                    assert_emf_about(case, cluster, &delivered);
                    continue;
                }

                // A role permitted only SOME of the delivery's writes delivers nothing, which
                // is what makes a partial grant observably different from a complete one.
                let found = delivered_messages(&router, &runtime, cluster, ABSENCE_LOOKS);
                assert!(
                    found.is_empty(),
                    "case {case:?}: an agent whose role is not permitted every write must \
                     deliver nothing, got {found:?}"
                );
                if row.grant == Grant::CustomerManagedPutOnly {
                    // Nothing is attached, so the group stays empty — and nothing of it is
                    // served at all.
                    let held = performance_messages(&router, &runtime, cluster);
                    assert!(
                        held.is_empty(),
                        "case {case:?}: the performance group must hold nothing, got {held:?}"
                    );
                    continue;
                }

                // The SAME role, given the writes it was short of, starts delivering —
                // nothing is recreated.
                attach_policy(&router, &runtime, row.agent_role, AGENT_POLICY);
                let delivered = delivered_messages(&router, &runtime, cluster, POLLS);
                assert_emf_about(case, cluster, &delivered);
                // The add-on is still the build the row pinned: the grant changed, not it.
                let held = describe_addon(&router, &runtime, cluster);
                assert_eq!(
                    held.body["addon"]["addonVersion"],
                    json!(pinned),
                    "case {case:?}: attaching the grant must not change the installed build, \
                     got {}",
                    held.body["addon"]
                );
            }
        })
        .expect("a sized thread")
        .join()
        .expect("the suite to run");
}
