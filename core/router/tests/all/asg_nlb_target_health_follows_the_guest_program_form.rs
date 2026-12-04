// SPDX-License-Identifier: CC0-1.0

//! What a target group's health checks decide follows what the registered instance's GUEST
//! really left listening — and the guest's program is read out of the instance's user data in
//! whatever FORM that document declares.
//!
//! The rule under test:
//!
//! > A registration's verdict is decided by the checks the target group makes of the target's
//! > own effective health-check port: a target whose guest answers there reaches `healthy`
//! > with no reason at all, and a target whose guest answers nothing there reaches
//! > `unhealthy` / `Target.FailedHealthChecks`. WHICH program the guest runs is read off the
//! > user-data document's own header — cloud-init decides the form from the document, never
//! > from the request that carried it — so the form the program arrived in changes nothing
//! > about the verdict, while the PORT that program left a server on decides it.
//!
//! The rows differ along what the rule generalises over: the form the user data is written in
//! (a `#!` user-data script, a `#cloud-config` document, a `#cloud-boothook`, and a MIME
//! multipart archive carrying a part that declares its own form), how that program starts its
//! server (a package manager plus the init system's unit, the interpreter's own HTTP server
//! module in the foreground, and the same module left running in the background), which port
//! that server listens on, and whether the program left a server on the port the checks go to
//! at all — one row whose program starts no server, and one whose server listens on a
//! DIFFERENT port from the one checked, so no row passes by a verdict that does not read the
//! guest.
//!
//! Every row's checks go to a health-check port OF ITS OWN, as the recorded configuration's do,
//! so what each verdict turns on is the server the guest left on that port and not the port the
//! registration itself names.
//!
//! Every row's security group admits the checked port from the subnet the load balancer's nodes
//! sit in from the start: what is varied here is the guest's program, and
//! `asg_nlb_target_health_verdicts_at_any_cadence.rs` beside it is where the ingress-less half
//! of that loop and the cadence a verdict is reached at are asserted. Every clock-owed move is
//! POLLED for until it holds, never slept for.

use std::sync::Arc;
use std::time::{Duration, Instant};

use aws_emulator_router::{build_router, InMemoryEngine};
use smithy_server_runtime::MultiServiceRouter;

use crate::elbv2_network_resolution::{ec2_ok, elbv2, form, send, Answer, BOOT_STACK_SIZE};
use crate::query_wire::{block_of, element, members_of, opt_element};

/// The API version an awsQuery request naming the Auto Scaling model carries.
const ASG_VERSION: &str = "2011-01-01";

/// The AMI and instance type every launch template names; this suite asserts nothing about
/// either.
const IMAGE_ID: &str = "ami-0123456789abcdef0";
const INSTANCE_TYPE: &str = "t3.micro";

/// How long a leg waits for the clock-owed moves it depends on before it gives up and reports
/// what it last read, and how often it looks.
///
/// Many multiples of the longest of them, because the deadline is only here so a failure is a
/// failure rather than a hang: every wait below looks for its CONDITION, so machine load
/// decides when a leg finishes and never whether it passes. Nothing here asserts on elapsed
/// time.
const DEADLINE: Duration = Duration::from_secs(240);
const POLL: Duration = Duration::from_millis(100);

/// The `TargetHealthStateEnum` values this suite reads.
const HEALTHY: &str = "healthy";
const UNHEALTHY: &str = "unhealthy";

/// The `TargetHealthReasonEnum` value a Network Load Balancer reports a check that did not
/// succeed under: "`Target.FailedHealthChecks` - The load balancer received an error while
/// establishing a connection to the target or the target response was malformed"
/// (`TargetHealth$Reason`).
const FAILED_HEALTH_CHECKS: &str = "Target.FailedHealthChecks";

/// The `LifecycleState` and the `HealthStatus` a group reports for a member in service.
const IN_SERVICE: &str = "InService";
const HEALTHY_INSTANCE: &str = "Healthy";

/// The path every row's health check requests, which is the file each row's program writes
/// into the directory its server serves.
const HEALTH_CHECK_PATH: &str = "/health-check";

/// The body of one control-plane answer that must have been served.
fn served(action: &str, answer: Answer) -> String {
    assert_eq!(
        answer.status, 200,
        "setup: {action} must succeed, got {answer:?}"
    );
    answer.text
}

/// Drive one Elastic Load Balancing v2 action that must succeed, and answer its body.
fn elbv2_ok(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    served(action, elbv2(router, runtime, action, params))
}

/// Drive one Auto Scaling action that must succeed, and answer its body.
fn asg_ok(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    served(
        action,
        send(
            router,
            runtime,
            "autoscaling",
            form(action, ASG_VERSION, params),
        ),
    )
}

/// The whole emulator over one engine, exactly as the binary assembles it, with signature
/// verification left to the front door.
fn router() -> MultiServiceRouter {
    let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
    let mut router = build_router(engine);
    router.set_request_authentication(false);
    router
}

/// A current-thread runtime, which carries each request below and drives the emulator's own
/// clock-owed work while it does.
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a current-thread runtime")
}

/// Spend one polling interval inside the runtime that drives the emulator's scheduled work.
fn waited(runtime: &tokio::runtime::Runtime) {
    runtime.block_on(async { tokio::time::sleep(POLL).await });
}

/// One VPC and the one subnet the load balancers' nodes and the groups' instances both sit in.
struct Network {
    vpc: String,
    subnet: String,
    block: String,
}

/// Create that network through Amazon EC2 itself, so every id below is one EC2 minted.
fn seed_network(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    vpc_block: &str,
    subnet_block: &str,
) -> Network {
    let vpc = element(
        &ec2_ok(router, runtime, "CreateVpc", &[("CidrBlock", vpc_block)]),
        "vpcId",
    );
    let subnet = element(
        &ec2_ok(
            router,
            runtime,
            "CreateSubnet",
            &[
                ("VpcId", vpc.as_str()),
                ("CidrBlock", subnet_block),
                ("AvailabilityZone", "us-west-2a"),
            ],
        ),
        "subnetId",
    );
    Network {
        vpc,
        subnet,
        block: subnet_block.to_string(),
    }
}

/// Create one security group in `vpc` admitting `port` from `block` — the only way a rule can
/// name a Network Load Balancer associated with no security group of its own — and answer its
/// id, so every row's checks ARRIVE and what decides its verdict is the guest alone.
fn admitting_security_group(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    vpc: &str,
    name: &str,
    port: &str,
    block: &str,
) -> String {
    let group = element(
        &ec2_ok(
            router,
            runtime,
            "CreateSecurityGroup",
            &[
                ("GroupName", name),
                ("GroupDescription", "the groups instances"),
                ("VpcId", vpc),
            ],
        ),
        "groupId",
    );
    ec2_ok(
        router,
        runtime,
        "AuthorizeSecurityGroupIngress",
        &[
            ("GroupId", group.as_str()),
            ("IpPermissions.1.IpProtocol", "tcp"),
            ("IpPermissions.1.FromPort", port),
            ("IpPermissions.1.ToPort", port),
            ("IpPermissions.1.IpRanges.1.CidrIp", block),
        ],
    );
    group
}

/// One MIME multipart archive carrying `parts`, each declaring the form it is to be read as:
/// the carrier cloud-init documents for user data that holds several programs.
fn mime_archive(parts: &[(&str, String)]) -> String {
    let boundary = "==USER-DATA==";
    let mut archive =
        format!("Content-Type: multipart/mixed; boundary=\"{boundary}\"\nMIME-Version: 1.0\n\n");
    for (declared, body) in parts {
        archive.push_str(&format!("--{boundary}\nContent-Type: {declared}\n\n{body}\n"));
    }
    archive.push_str(&format!("--{boundary}--\n"));
    archive
}

/// The lines of a shell program that writes the checked document into a directory of its own
/// and leaves the interpreter's own HTTP server module serving that directory on `port`.
fn serving_script(directory: &str, port: &str, background: bool) -> String {
    let trailing = if background { " &" } else { "" };
    format!(
        "mkdir -p {directory}\n\
         echo ok > {directory}{HEALTH_CHECK_PATH}\n\
         python3 -m http.server {port} --directory {directory}{trailing}\n"
    )
}

/// One row: the form the instance's user data is written in, the ports its group carries, and
/// the verdict the registration therefore reaches.
struct Row {
    case: &'static str,
    /// What every resource name of this row is suffixed with.
    slug: &'static str,
    /// The user-data document, read by the guest as the form its own header declares.
    user_data: String,
    /// `CreateTargetGroup$Port`, the port the registration names the target as listening on,
    /// which is where the listener forwards traffic — never the port checked here.
    traffic_port: &'static str,
    /// `HealthCheckPort`, the port the checks connect to: the port this row's program left a
    /// server on, or one nothing of its guest listens on.
    checked_port: &'static str,
    /// The `TargetHealthStateEnum` the registration must reach, and the reason it must carry
    /// there — "if the target state is healthy, a reason code is not provided".
    state: &'static str,
    reason: Option<&'static str>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            // The form the EC2 user guide's own web-server tutorial uses: a user-data script
            // that installs the server with the package manager, writes the page it serves and
            // starts its unit, so the server listens where its shipped configuration does.
            case: "a user-data script installing a server with the package manager and starting \
                   its unit",
            slug: "package",
            user_data: format!(
                "#!/bin/bash\n\
                 yum install -y httpd\n\
                 echo ok > /var/www/html{HEALTH_CHECK_PATH}\n\
                 systemctl enable httpd\n\
                 systemctl start httpd\n"
            ),
            traffic_port: "44300",
            // The port the Apache package's shipped configuration listens on.
            checked_port: "80",
            state: HEALTHY,
            reason: None,
        },
        Row {
            case: "a #cloud-config document whose write_files writes the document and whose \
                   runcmd starts the server",
            slug: "cloudcfg",
            user_data: format!(
                "#cloud-config\n\
                 write_files:\n  \
                   - path: /srv/pages{HEALTH_CHECK_PATH}\n    \
                     content: |\n      \
                       ok\n\
                 runcmd:\n  \
                   - python3 -m http.server 4100 --directory /srv/pages\n"
            ),
            traffic_port: "44301",
            checked_port: "4100",
            state: HEALTHY,
            reason: None,
        },
        Row {
            case: "a #cloud-boothook, the script form run on every boot, leaving its server \
                   running in the background",
            slug: "boothook",
            user_data: format!(
                "#cloud-boothook\n#!/bin/sh\n{}",
                serving_script("/srv/boot", "4200", true)
            ),
            traffic_port: "44302",
            checked_port: "4200",
            state: HEALTHY,
            reason: None,
        },
        Row {
            case: "a MIME multipart archive whose part declares the script form",
            slug: "archive",
            user_data: mime_archive(&[(
                "text/x-shellscript",
                format!("#!/bin/sh\n{}", serving_script("/srv/arch", "4300", true)),
            )]),
            traffic_port: "44303",
            checked_port: "4300",
            state: HEALTHY,
            reason: None,
        },
        Row {
            // The same document form as the first healthy row, with the one thing the verdict
            // reads left out: nothing starts a server, so the checks reach nothing.
            case: "a user-data script that writes the document but starts no server at all",
            slug: "noserver",
            user_data: format!(
                "#!/bin/bash\n\
                 mkdir -p /srv/none\n\
                 echo ok > /srv/none{HEALTH_CHECK_PATH}\n"
            ),
            traffic_port: "44304",
            checked_port: "4400",
            state: UNHEALTHY,
            reason: Some(FAILED_HEALTH_CHECKS),
        },
        Row {
            // A guest that IS serving, on a port the checks do not go to: the verdict follows
            // the port CHECKED rather than the presence of a server anywhere on the guest.
            case: "a program whose server listens on a port the checks do not go to",
            slug: "otherport",
            user_data: format!("#!/bin/sh\n{}", serving_script("/srv/other", "4500", true)),
            traffic_port: "4500",
            checked_port: "4550",
            state: UNHEALTHY,
            reason: Some(FAILED_HEALTH_CHECKS),
        },
    ]
}

/// Create one launch template that launches into `group` carrying `user_data`, which the API
/// carries base64-encoded.
fn launch_template(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    name: &str,
    group: &str,
    user_data: &str,
) {
    let encoded = aws_smithy_types::base64::encode(user_data);
    ec2_ok(
        router,
        runtime,
        "CreateLaunchTemplate",
        &[
            ("LaunchTemplateName", name),
            ("LaunchTemplateData.ImageId", IMAGE_ID),
            ("LaunchTemplateData.InstanceType", INSTANCE_TYPE),
            // `RequestLaunchTemplateData$SecurityGroupIds` travels as its own `xmlName`,
            // `SecurityGroupId`, which is what an ec2Query client sends.
            ("LaunchTemplateData.SecurityGroupId.1", group),
            ("LaunchTemplateData.UserData", encoded.as_str()),
        ],
    );
}

/// One registration as `DescribeTargetHealth` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reported {
    id: String,
    state: String,
    reason: Option<String>,
    description: Option<String>,
    health_check_port: Option<String>,
}

/// Every registration the target group `arn` holds right now, as a client reads it.
fn target_health(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    arn: &str,
) -> Vec<Reported> {
    let body = elbv2_ok(
        router,
        runtime,
        "DescribeTargetHealth",
        &[("TargetGroupArn", arn)],
    );
    let descriptions = block_of(&body, "TargetHealthDescriptions").unwrap_or_default();
    members_of(descriptions)
        .into_iter()
        .map(|member| {
            let target = block_of(member, "Target").unwrap_or_default();
            let health = block_of(member, "TargetHealth").unwrap_or_default();
            Reported {
                id: opt_element(target, "Id").unwrap_or_default(),
                state: opt_element(health, "State").unwrap_or_default(),
                reason: opt_element(health, "Reason"),
                description: opt_element(health, "Description"),
                health_check_port: opt_element(member, "HealthCheckPort"),
            }
        })
        .collect()
}

/// One instance of an Auto Scaling group, as `DescribeAutoScalingGroups` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Held {
    instance_id: String,
    lifecycle_state: String,
    health_status: String,
}

/// The instances the group `name` reports right now.
fn group_instances(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    name: &str,
) -> Vec<Held> {
    let body = asg_ok(
        router,
        runtime,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", name)],
    );
    let instances = block_of(&body, "Instances").unwrap_or_default();
    members_of(instances)
        .into_iter()
        .map(|member| Held {
            instance_id: opt_element(member, "InstanceId").unwrap_or_default(),
            lifecycle_state: opt_element(member, "LifecycleState").unwrap_or_default(),
            health_status: opt_element(member, "HealthStatus").unwrap_or_default(),
        })
        .collect()
}

/// Read both services until `settled` holds, or [`DEADLINE`] passes; answer the last reading
/// either way, so a failure reports what was really read.
fn read_until(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    target_group: &str,
    group_name: &str,
    settled: impl Fn(&[Reported], &[Held]) -> bool,
) -> (Vec<Reported>, Vec<Held>) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let reported = target_health(router, runtime, target_group);
        let held = group_instances(router, runtime, group_name);
        if settled(&reported, &held) || Instant::now() >= deadline {
            return (reported, held);
        }
        waited(runtime);
    }
}

/// Everything one row needs standing up, so every row's guest boots and is checked on the one
/// clock instead of one row waiting out the next row's setup.
struct Deployed {
    case: &'static str,
    checked_port: &'static str,
    state: &'static str,
    reason: Option<&'static str>,
    target_group: String,
    group_name: String,
}

/// RULE: a registration's verdict is decided by the checks of its own effective health-check
/// port — `healthy` with no reason where the guest answers there, `unhealthy` /
/// `Target.FailedHealthChecks` where nothing does — and the guest's program is read out of the
/// user data in whatever form that document declares, so the form changes no verdict.
#[test]
fn a_targets_verdict_follows_the_server_its_guests_program_left_listening() {
    std::thread::Builder::new()
        .name("asg-nlb-guest-forms".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let router = router();
            let runtime = runtime();
            // One subnet, which is where every internal Network Load Balancer below puts its
            // own nodes and where every group's instances are launched.
            let network = seed_network(&router, &runtime, "172.31.0.0/16", "172.31.0.0/23");

            let mut deployed: Vec<Deployed> = Vec::new();
            for row in rows() {
                let guarding = admitting_security_group(
                    &router,
                    &runtime,
                    &network.vpc,
                    &format!("asgform-{}-sg", row.slug),
                    row.checked_port,
                    &network.block,
                );
                let template = format!("asgform-{}-lt", row.slug);
                launch_template(&router, &runtime, &template, &guarding, &row.user_data);
                let group_label = format!("asgform-{}-tg", row.slug);
                let target_group = element(
                    &elbv2_ok(
                        &router,
                        &runtime,
                        "CreateTargetGroup",
                        &[
                            ("Name", group_label.as_str()),
                            ("Protocol", "TCP"),
                            ("Port", row.traffic_port),
                            ("VpcId", network.vpc.as_str()),
                            ("TargetType", "instance"),
                            ("HealthCheckProtocol", "HTTP"),
                            ("HealthCheckPort", row.checked_port),
                            ("HealthCheckPath", HEALTH_CHECK_PATH),
                            ("HealthCheckIntervalSeconds", "10"),
                            ("HealthCheckTimeoutSeconds", "5"),
                            ("HealthyThresholdCount", "2"),
                            ("UnhealthyThresholdCount", "2"),
                        ],
                    ),
                    "TargetGroupArn",
                );
                // An INTERNAL Network Load Balancer, associated with no security group of its
                // own, so the only rule that can name it is the one covering the subnet block
                // its nodes sit in — which every row's group admits.
                let balancer_name = format!("asgform-{}-nlb", row.slug);
                let balancer = element(
                    &elbv2_ok(
                        &router,
                        &runtime,
                        "CreateLoadBalancer",
                        &[
                            ("Name", balancer_name.as_str()),
                            ("Type", "network"),
                            ("Scheme", "internal"),
                            ("Subnets.member.1", network.subnet.as_str()),
                        ],
                    ),
                    "LoadBalancerArn",
                );
                // A target group nothing forwards to is checked by no load balancer at all, so
                // the listener is what starts the checks each row is about.
                elbv2_ok(
                    &router,
                    &runtime,
                    "CreateListener",
                    &[
                        ("LoadBalancerArn", balancer.as_str()),
                        ("Protocol", "TCP"),
                        ("Port", row.traffic_port),
                        ("DefaultActions.member.1.Type", "forward"),
                        ("DefaultActions.member.1.TargetGroupArn", target_group.as_str()),
                    ],
                );
                let group_name = format!("asgform-{}-asg", row.slug);
                asg_ok(
                    &router,
                    &runtime,
                    "CreateAutoScalingGroup",
                    &[
                        ("AutoScalingGroupName", group_name.as_str()),
                        ("MinSize", "1"),
                        ("MaxSize", "1"),
                        ("DesiredCapacity", "1"),
                        ("LaunchTemplate.LaunchTemplateName", template.as_str()),
                        ("VPCZoneIdentifier", network.subnet.as_str()),
                        ("TargetGroupARNs.member.1", target_group.as_str()),
                        // Amazon EC2's own checking, so the group replaces nothing: what this
                        // suite reads is the load balancer's verdict about the member the
                        // group keeps.
                        ("HealthCheckType", "EC2"),
                    ],
                );
                deployed.push(Deployed {
                    case: row.case,
                    checked_port: row.checked_port,
                    state: row.state,
                    reason: row.reason,
                    target_group,
                    group_name,
                });
            }

            for entry in &deployed {
                let case = entry.case;
                let wanted = entry.state;
                let (reported, held) = read_until(
                    &router,
                    &runtime,
                    &entry.target_group,
                    &entry.group_name,
                    |reported, _| reported.iter().any(|report| report.state == wanted),
                );
                let verdict = reported.iter().find(|report| report.state == wanted);
                assert!(
                    verdict.is_some(),
                    "case {case:?}: expected the registration to reach {wanted} for the checks \
                     of port {}, got {reported:?} with the group holding {held:?}",
                    entry.checked_port
                );
                let verdict = verdict.expect("the verdict asserted above");
                assert_eq!(
                    verdict.reason.as_deref(),
                    entry.reason,
                    "case {case:?}: expected the reason {:?} beside {wanted}, got {verdict:?}",
                    entry.reason
                );
                if entry.reason.is_none() {
                    // "If the target state is healthy, a reason code is not provided."
                    assert_eq!(
                        verdict.description.as_deref(),
                        None,
                        "case {case:?}: a healthy registration carries no description, got \
                         {verdict:?}"
                    );
                }
                // The checks of every row go to the health-check port its own group names.
                assert_eq!(
                    verdict.health_check_port.as_deref(),
                    Some(entry.checked_port),
                    "case {case:?}: expected the checks on port {}, got {verdict:?}",
                    entry.checked_port
                );
                // …and the registration is the member the group keeps, which the group reports
                // in service whatever the load balancer's own verdict about it is.
                assert!(
                    held.iter().any(|instance| {
                        instance.instance_id == verdict.id
                            && instance.health_status == HEALTHY_INSTANCE
                            && instance.lifecycle_state == IN_SERVICE
                    }),
                    "case {case:?}: expected the registration {verdict:?} to be the group's own \
                     member, {HEALTHY_INSTANCE} and {IN_SERVICE}, got {held:?}"
                );
            }
        })
        .expect("the suite's own thread")
        .join()
        .expect("the suite's own thread finishes");
}
