// SPDX-License-Identifier: CC0-1.0

//! The pair an environment publishes to be reached at, held across the calls that
//! CHANGE that environment.
//!
//! RULE under test: the two values an operation publishes for a client to reach an
//! environment are host identities with different owners, and a call that changes
//! the environment moves each of them only as far as what it owns moved.
//! `EnvironmentDescription$CNAME` ("the URL to the CNAME for this environment",
//! target `DNSCname`, from `smithy_query(query="operation",
//! operation="DescribeEnvironments")`) is the NAME the environment's CNAME prefix
//! forms — the environment's published identity, which only a call that moves the
//! name itself may move — while `EndpointURL` ("for load-balanced, autoscaling
//! environments, the URL to the LoadBalancer. For single-instance environments, the
//! IP address of the instance") is the address of what answers BEHIND that name,
//! read off the resources the environment is made of, so it moves exactly when
//! those resources do. Neither ever carries a scheme, a port or a path: WHERE this
//! emulator answers the traffic sent to them is its own routing detail, published
//! in no member.
//!
//! Why it is worth asserting over a LIFETIME rather than at a launch: a client
//! writes the CNAME into a DNS record, a certificate or a health probe once and
//! keeps it, and re-reads the endpoint after every change it makes. A name that is
//! re-minted by an unrelated update invalidates every record pointing at it, and an
//! address that stops naming a resource the environment still holds points a client
//! at nothing — which is also how a value quietly turns into the emulator's own
//! listener address instead of the environment's.
//!
//! The rows span what the rule generalises over: WHICH call changes the environment
//! (a description update, a configuration-option update, an application-server
//! restart and a rebuild) and whether that call replaces the resources the address
//! is read off, crossed with what the environment is MADE of — behind a load
//! balancer, or a single instance with no load balancer in front of it — which is
//! what decides which of the two documented forms the `EndpointURL` takes.
//!
//! What this suite does NOT repeat: the published pair's form at a LAUNCH, and the
//! dial of a published host, which are `published_host_identities.rs`'s and
//! `published_environment_name.rs`'s subjects — and the two readings this suite
//! needs of them, the load balancer an environment holds and the FORM each member
//! publishes, are that suite's `load_balancer_of` and `assert_endpoint_form` rather
//! than a second copy here. The HTTP harness (the router, the form encoder and the
//! XML element reader) is the one `lifecycle.rs` owns in this same test binary.

use crate::environment_info::SINGLE_INSTANCE;
use crate::harness::{wait_for_status, Answer, Emulator, SOLUTION_STACK};
use crate::lifecycle::{assert_published_cname, TEST_REGION};
use crate::published_host_identities::{assert_endpoint_form, load_balancer_of};

use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

/// The application every environment below is launched under.
const APPLICATION: &str = "published-pair-app";

/// The first octet of the range an instance of this emulator answers on
/// (`127.0.0.0/8`, the interface the core binds its listeners on): an instance's
/// published address names the machine this process runs on, never a range
/// somebody else answers on.
const LOOPBACK_FIRST_OCTET: u8 = 127;

/// `aws:autoscaling:asg` / `MinSize` — "the minimum number of instances you want
/// in your Auto Scaling group" — as the option an update changes.
const MIN_SIZE_2: &[(&str, &str)] = &[
    ("OptionSettings.member.1.Namespace", "aws:autoscaling:asg"),
    ("OptionSettings.member.1.OptionName", "MinSize"),
    ("OptionSettings.member.1.Value", "2"),
];

/// One environment the mutations below are applied to.
struct EnvironmentRow {
    case: &'static str,
    environment_name: &'static str,
    /// The `CNAMEPrefix` the launch supplies, which is the first label of the name
    /// the environment then publishes.
    cname_prefix: &'static str,
    /// Extra launch parameters — what the environment is MADE of.
    extra: &'static [(&'static str, &'static str)],
}

/// One call that changes a running environment.
struct Mutation {
    case: &'static str,
    action: &'static str,
    /// The parameters beside `EnvironmentName`.
    params: &'static [(&'static str, &'static str)],
    /// Whether this call REPLACES the resources the environment is made of, which
    /// is what may move the address behind the published name:
    /// `RebuildEnvironment` "deletes and recreates all of the Amazon Web Services
    /// resources (for example: the Auto Scaling group, load balancer, etc.) for a
    /// specified environment", while `UpdateEnvironment` "updates the configuration
    /// settings in the running environment" and `RestartAppServer` "causes the
    /// environment to restart the application container server".
    replaces_resources: bool,
    /// Whether this call's OWN answer reports an `EnvironmentDescription`, and so
    /// has to publish the pair itself: `UpdateEnvironment` answers with one,
    /// `RestartAppServer` and `RebuildEnvironment` answer with an empty result.
    reports_the_environment: bool,
}

/// The environments, one per form the `EndpointURL` takes.
fn environment_rows() -> Vec<EnvironmentRow> {
    vec![
        EnvironmentRow {
            case: "behind a load balancer",
            environment_name: "pair-balanced",
            cname_prefix: "pair-balanced-site",
            extra: &[],
        },
        EnvironmentRow {
            case: "a single instance",
            environment_name: "pair-single",
            cname_prefix: "pair-single-site",
            extra: SINGLE_INSTANCE,
        },
    ]
}

/// The mutations, in the order one environment takes them.
fn mutations() -> Vec<Mutation> {
    vec![
        Mutation {
            case: "a description update",
            action: "UpdateEnvironment",
            params: &[("Description", "the environment, described again")],
            replaces_resources: false,
            reports_the_environment: true,
        },
        Mutation {
            case: "a configuration-option update",
            action: "UpdateEnvironment",
            params: MIN_SIZE_2,
            replaces_resources: false,
            reports_the_environment: true,
        },
        Mutation {
            case: "an application-server restart",
            action: "RestartAppServer",
            params: &[],
            replaces_resources: false,
            reports_the_environment: false,
        },
        Mutation {
            case: "a rebuild",
            action: "RebuildEnvironment",
            params: &[],
            replaces_resources: true,
            reports_the_environment: false,
        },
    ]
}

/// Call `action` in [`TEST_REGION`], failing the named case unless it answered 200.
async fn ok(emulator: &Emulator, case: &str, action: &str, params: &[(&str, &str)]) -> Answer {
    let answer = emulator.call(action, params).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected 200 from {action}, got {} and body {}",
        answer.status, answer.body
    );
    answer
}

/// The pair `DescribeEnvironments` publishes for `environment_name`, as
/// `(CNAME, EndpointURL)`.
async fn published_pair(
    emulator: &Emulator,
    case: &str,
    environment_name: &str,
) -> (String, String) {
    let described = ok(
        emulator,
        case,
        "DescribeEnvironments",
        &[("EnvironmentNames.member.1", environment_name)],
    )
    .await;
    (
        described
            .expect("Environments/member/CNAME", case)
            .to_string(),
        described
            .expect("Environments/member/EndpointURL", case)
            .to_string(),
    )
}

/// The ids of the Amazon EC2 instances the environment `environment_name` holds, as
/// the owning read (`DescribeEnvironmentResources`) reports them — the resources an
/// environment with no load balancer in front of it publishes the address of. The
/// load balancer of the same inventory is read by
/// [`load_balancer_of`].
async fn reported_instances(
    emulator: &Emulator,
    case: &str,
    environment_name: &str,
) -> Vec<String> {
    ok(
        emulator,
        case,
        "DescribeEnvironmentResources",
        &[("EnvironmentName", environment_name)],
    )
    .await
    .values_at("EnvironmentResources/Instances/member/Id")
    .into_iter()
    .map(str::to_string)
    .collect()
}

/// Hold the published `endpoint` to the form the environment's own inventory puts
/// it in — the shared reading of that form
/// ([`assert_endpoint_form`]) — and, for an environment with no load balancer in
/// front of it, to naming an instance the owning read actually reports: an address
/// of the interface this emulator binds, carried by one of `instances`, rather than
/// an address of this emulator's own front door or of a machine nothing here runs
/// on.
fn assert_endpoint_is_behind_the_inventory(
    case: &str,
    endpoint: &str,
    load_balancer: Option<&str>,
    instances: &[String],
) {
    assert_endpoint_form(case, endpoint, TEST_REGION, load_balancer);
    if load_balancer.is_some() {
        return;
    }
    let address: std::net::IpAddr = endpoint.parse().unwrap_or_else(|error| {
        panic!(
            "case {case:?}: an environment with no load balancer publishes the IP address of its \
             instance, got {endpoint:?}: {error}"
        )
    });
    let first_octet = match address {
        std::net::IpAddr::V4(address) => Some(address.octets()[0]),
        std::net::IpAddr::V6(_) => None,
    };
    assert_eq!(
        first_octet,
        Some(LOOPBACK_FIRST_OCTET),
        "case {case:?}: the instance running the application answers on the interface this \
         emulator binds, got {endpoint:?}"
    );
    assert!(
        instances
            .iter()
            .any(|instance| eb::state::instance_address(instance) == endpoint),
        "case {case:?}: the published EndpointURL must be the address of an instance the inventory \
         reports ({instances:?}), got {endpoint:?}"
    );
}

/// RULE: across every call that changes a running environment, the published CNAME
/// stays the one name its prefix forms — the environment's identity — while the
/// published `EndpointURL` stays the address of what the environment is made of,
/// moving only when a call replaces those resources. Neither ever becomes a
/// `host:port` or carries a path.
#[tokio::test]
async fn the_published_pair_follows_the_environment_and_not_the_emulator() {
    let emulator = Emulator::new();
    ok(
        &emulator,
        "setup",
        "CreateApplication",
        &[("ApplicationName", APPLICATION)],
    )
    .await;

    for row in environment_rows() {
        let mut params: Vec<(&str, &str)> = vec![
            ("ApplicationName", APPLICATION),
            ("EnvironmentName", row.environment_name),
            ("CNAMEPrefix", row.cname_prefix),
            ("SolutionStackName", SOLUTION_STACK.as_str()),
        ];
        params.extend_from_slice(row.extra);
        ok(&emulator, row.case, "CreateEnvironment", &params).await;
        // "Ready: Environment is available to have an action performed on it" —
        // the CONDITION each call below waits on, never a fixed wait.
        wait_for_status(
            &emulator,
            row.case,
            row.environment_name,
            eb::state::STATUS_READY,
        )
        .await;

        let (launch_cname, mut endpoint) =
            published_pair(&emulator, row.case, row.environment_name).await;
        assert_published_cname(row.case, &launch_cname, TEST_REGION, row.cname_prefix);
        let load_balancer =
            load_balancer_of(&emulator, row.case, TEST_REGION, row.environment_name).await;
        let instances = reported_instances(&emulator, row.case, row.environment_name).await;
        assert_eq!(
            load_balancer.is_none(),
            row.extra == SINGLE_INSTANCE,
            "case {:?}: only an environment with no load balancer in front of it has none, got \
             {load_balancer:?}",
            row.case
        );
        assert_endpoint_is_behind_the_inventory(
            row.case,
            &endpoint,
            load_balancer.as_deref(),
            &instances,
        );

        for mutation in mutations() {
            let case = format!("{}, {}", row.case, mutation.case);
            let mut params: Vec<(&str, &str)> = vec![("EnvironmentName", row.environment_name)];
            params.extend_from_slice(mutation.params);
            let answered = ok(&emulator, &case, mutation.action, &params).await;
            // A call that reports an `EnvironmentDescription` of its own reports the
            // pair the environment HOLDS, rather than a second composition of it.
            if mutation.reports_the_environment {
                assert_eq!(
                    answered.value("CNAME"),
                    Some(launch_cname.as_str()),
                    "case {case:?}: {} must report the name the environment publishes, got body \
                     {}",
                    mutation.action,
                    answered.body
                );
                assert_eq!(
                    answered.value("EndpointURL"),
                    Some(endpoint.as_str()),
                    "case {case:?}: {} must report the address behind that name, got body {}",
                    mutation.action,
                    answered.body
                );
            }
            wait_for_status(
                &emulator,
                &case,
                row.environment_name,
                eb::state::STATUS_READY,
            )
            .await;

            let (cname, moved) = published_pair(&emulator, &case, row.environment_name).await;
            // The NAME is the environment's identity: no call that leaves the name
            // where it is may re-mint it.
            assert_eq!(
                cname, launch_cname,
                "case {case:?}: the published CNAME is the environment's own name and this call \
                 does not move it"
            );
            assert_published_cname(&case, &cname, TEST_REGION, row.cname_prefix);

            // The ADDRESS is read off what the environment is made of NOW, so it
            // still names a resource the owning read reports …
            let load_balancer =
                load_balancer_of(&emulator, &case, TEST_REGION, row.environment_name).await;
            let instances = reported_instances(&emulator, &case, row.environment_name).await;
            assert_endpoint_is_behind_the_inventory(
                &case,
                &moved,
                load_balancer.as_deref(),
                &instances,
            );
            // … and it moved exactly when the resources behind the name did.
            match mutation.replaces_resources {
                true => assert_ne!(
                    moved, endpoint,
                    "case {case:?}: {} recreates the resources, so the address behind the name is \
                     the new one's",
                    mutation.action
                ),
                false => assert_eq!(
                    moved, endpoint,
                    "case {case:?}: {} leaves the resources in place, so the address behind the \
                     name is where it was",
                    mutation.action
                ),
            }
            endpoint = moved;
        }
    }
}
