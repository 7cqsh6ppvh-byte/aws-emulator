// SPDX-License-Identifier: CC0-1.0

//! The SECURITY POLICY a listener that terminates TLS is carried at, driven over the wire
//! exactly as a client reads it.
//!
//! `CreateListenerInput$SslPolicy` is "[HTTPS and TLS listeners] The security policy that
//! defines which protocols and ciphers are supported"
//! (`smithy_query(query="doc",shape="CreateListenerInput",member="SslPolicy")`) and the
//! member is optional. A listener that terminates TLS negotiates every handshake under such a
//! policy — there is no HTTPS listener with no protocols and ciphers — so a request that names
//! none leaves the listener at the service's DEFAULT predefined policy, and every reply
//! reporting that listener publishes it: the write's own answer and the read beside it.
//!
//! Asserted over a TABLE spanning what the rule generalises over: the listener protocol (both
//! protocols the bracket names, on the load balancer family each belongs to, plus a protocol
//! that terminates no TLS), whether the request named a policy, and which policy it named —
//! and through the modification that moves a listener onto a TLS-terminating protocol without
//! naming one.

use crate::provisioning_loop::{action, call, emulator, first_text, members, p};
use smithy_server_runtime::MultiServiceRouter;

/// The form fields of one awsQuery request.
type Form = Vec<(String, String)>;

/// The policy a new HTTPS or TLS listener is carried at when the request names none: the
/// first entry of the catalogue `DescribeSSLPolicies` publishes, which that read describes as
/// "the default policy for a new HTTPS or TLS listener". Pinned here as the name a client
/// reads, and cross-checked against that read in
/// [`the_default_policy_is_one_the_catalogue_publishes`].
const DEFAULT_POLICY: &str = "ELBSecurityPolicy-2016-08";

/// Another name the same catalogue carries, so a row that NAMES a policy names one that is
/// not the default — the policy a request asks for is the one the listener reports.
const NAMED_POLICY: &str = "ELBSecurityPolicy-TLS13-1-2-2021-06";

/// A certificate ARN for the TLS-terminating listeners below. Nothing resolves it here: this
/// suite mounts this service alone, so the service that holds certificates answers nothing
/// and establishes nothing about it (`src/state/certificate_resolution.rs`); what the rows are
/// about is the security policy beside it.
const CERTIFICATE: &str = "arn:aws:acm:us-west-2:000000000000:certificate/policy-default";

/// One row: the case, the load balancer family and target group the listener belongs to, the
/// listener protocol, the policy the request names (`None` for a request that names none), and
/// the policy a reply reporting that listener must then carry.
struct Row {
    case: &'static str,
    /// The `CreateLoadBalancer` `Type`, and the target group protocol its listeners pair
    /// with.
    family: &'static str,
    target_group: &'static str,
    protocol: &'static str,
    port: i32,
    requested: Option<&'static str>,
    reported: Option<&'static str>,
}

/// Create a load balancer of `family` across two subnets and answer its ARN.
async fn load_balancer(router: &MultiServiceRouter, name: &str, family: &str) -> String {
    let mut form = action("CreateLoadBalancer");
    form.push(p("Name", name));
    form.push(p("Type", family));
    form.push(p("Subnets.member.1", "subnet-11111111"));
    form.push(p("Subnets.member.2", "subnet-22222222"));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "setup {name}: expected 200 from CreateLoadBalancer, got {} {}",
        reply.status, reply.body
    );
    first_text(&reply.body, "LoadBalancerArn")
        .unwrap_or_else(|| panic!("setup {name}: no LoadBalancerArn in {}", reply.body))
}

/// Create a target group of `protocol` and answer its ARN.
async fn target_group(router: &MultiServiceRouter, name: &str, protocol: &str) -> String {
    let mut form = action("CreateTargetGroup");
    form.push(p("Name", name));
    form.push(p("Protocol", protocol));
    form.push(p("Port", "443"));
    form.push(p("VpcId", "vpc-12345678"));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "setup {name}: expected 200 from CreateTargetGroup, got {} {}",
        reply.status, reply.body
    );
    first_text(&reply.body, "TargetGroupArn")
        .unwrap_or_else(|| panic!("setup {name}: no TargetGroupArn in {}", reply.body))
}

/// The `CreateListener` fields of one row.
fn listener_form(row: &Row, load_balancer: &str, group: &str) -> Form {
    let mut form = action("CreateListener");
    form.push(p("LoadBalancerArn", load_balancer));
    form.push(p("Protocol", row.protocol));
    form.push(p("Port", &row.port.to_string()));
    if let Some(policy) = row.requested {
        form.push(p("SslPolicy", policy));
    }
    if row.protocol != "HTTP" && row.protocol != "TCP" {
        form.push(p("Certificates.member.1.CertificateArn", CERTIFICATE));
    }
    form.push(p("DefaultActions.member.1.Type", "forward"));
    form.push(p("DefaultActions.member.1.TargetGroupArn", group));
    form
}

/// The `SslPolicy` one listener reports, read back where a client reads it.
async fn reported_policy(router: &MultiServiceRouter, listener: &str) -> Option<String> {
    let mut form = action("DescribeListeners");
    form.push(p("ListenerArns.member.1", listener));
    let reply = call(router, &form).await;
    let reported = members(&reply.body, "Listeners");
    assert_eq!(
        reported.len(),
        1,
        "expected exactly the listener read back, got {}",
        reply.body
    );
    first_text(&reported[0], "SslPolicy")
}

/// RULE: a listener that terminates TLS reports the security policy the request named, or the
/// service's default predefined policy when the request named none; a listener that
/// terminates no TLS reports no security policy at all.
#[tokio::test]
async fn a_tls_terminating_listener_reports_the_policy_it_negotiates_under() {
    let rows: &[Row] = &[
        Row {
            case: "an HTTPS listener created with no security policy",
            family: "application",
            target_group: "HTTP",
            protocol: "HTTPS",
            port: 443,
            requested: None,
            reported: Some(DEFAULT_POLICY),
        },
        Row {
            case: "an HTTPS listener created under a policy of its own",
            family: "application",
            target_group: "HTTP",
            protocol: "HTTPS",
            port: 8443,
            requested: Some(NAMED_POLICY),
            reported: Some(NAMED_POLICY),
        },
        Row {
            case: "an HTTPS listener created under the default policy by name",
            family: "application",
            target_group: "HTTP",
            protocol: "HTTPS",
            port: 9443,
            requested: Some(DEFAULT_POLICY),
            reported: Some(DEFAULT_POLICY),
        },
        Row {
            case: "a listener that terminates no TLS, which carries no policy",
            family: "application",
            target_group: "HTTP",
            protocol: "HTTP",
            port: 80,
            requested: None,
            reported: None,
        },
        Row {
            // The second protocol the member's bracket names, on the family whose listeners
            // carry it.
            case: "a TLS listener created with no security policy",
            family: "network",
            target_group: "TCP",
            protocol: "TLS",
            port: 443,
            requested: None,
            reported: Some(DEFAULT_POLICY),
        },
        Row {
            case: "a TCP listener, which terminates no TLS and carries no policy",
            family: "network",
            target_group: "TCP",
            protocol: "TCP",
            port: 80,
            requested: None,
            reported: None,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let (router, _engine) = emulator();
        let name = format!("policy-row-{index}");
        let lb = load_balancer(&router, &name, row.family).await;
        let group = target_group(&router, &format!("{name}-tg"), row.target_group).await;

        let created = call(&router, &listener_form(row, &lb, &group)).await;
        assert_eq!(
            created.status, 200,
            "case {}: expected the listener to be created, got {} {}",
            row.case, created.status, created.body
        );
        // The WRITE's own answer carries the policy the listener is carried at, because that
        // is the listener it left behind.
        assert_eq!(
            first_text(&created.body, "SslPolicy").as_deref(),
            row.reported,
            "case {}: unexpected SslPolicy in the created listener {}",
            row.case,
            created.body
        );

        let listener = first_text(&created.body, "ListenerArn")
            .unwrap_or_else(|| panic!("case {}: no ListenerArn in {}", row.case, created.body));
        let read_back = reported_policy(&router, &listener).await;
        assert_eq!(
            read_back.as_deref(),
            row.reported,
            "case {}: unexpected SslPolicy read back off the listener, got {read_back:?}",
            row.case
        );
    }
}

/// RULE, through the modification: a listener moved ONTO a TLS-terminating protocol without a
/// security policy named is left at the default one, and a move off that protocol drops it.
#[tokio::test]
async fn a_listener_moved_onto_tls_without_a_policy_is_left_at_the_default() {
    let (router, _engine) = emulator();
    let lb = load_balancer(&router, "policy-modify-lb", "application").await;
    let group = target_group(&router, "policy-modify-tg", "HTTP").await;
    let row = Row {
        case: "the listener to modify",
        family: "application",
        target_group: "HTTP",
        protocol: "HTTP",
        port: 80,
        requested: None,
        reported: None,
    };
    let created = call(&router, &listener_form(&row, &lb, &group)).await;
    assert_eq!(
        created.status, 200,
        "setup: expected the HTTP listener to be created, got {} {}",
        created.status, created.body
    );
    let listener = first_text(&created.body, "ListenerArn")
        .unwrap_or_else(|| panic!("setup: no ListenerArn in {}", created.body));

    // (case, the modification's fields, the policy the listener must then report)
    let steps: Vec<(&str, Form, Option<&str>)> = vec![
        (
            "a move onto a protocol that terminates TLS, naming no policy",
            vec![
                p("Protocol", "HTTPS"),
                p("Certificates.member.1.CertificateArn", CERTIFICATE),
            ],
            Some(DEFAULT_POLICY),
        ),
        (
            "a move onto a policy of its own",
            vec![p("SslPolicy", NAMED_POLICY)],
            Some(NAMED_POLICY),
        ),
        (
            // "Changing the protocol from HTTPS to HTTP, or from TLS to TCP, removes the
            // security policy and default certificate properties."
            "a move off the protocol that terminates TLS, which drops the policy",
            vec![p("Protocol", "HTTP")],
            None,
        ),
    ];

    for (case, fields, expected) in steps {
        let mut form = action("ModifyListener");
        form.push(p("ListenerArn", &listener));
        form.extend(fields);
        let reply = call(&router, &form).await;
        assert_eq!(
            reply.status, 200,
            "case {case}: expected the modification to be served, got {} {}",
            reply.status, reply.body
        );
        assert_eq!(
            first_text(&reply.body, "SslPolicy").as_deref(),
            expected,
            "case {case}: unexpected SslPolicy in the modified listener {}",
            reply.body
        );
        let read_back = reported_policy(&router, &listener).await;
        assert_eq!(
            read_back.as_deref(),
            expected,
            "case {case}: unexpected SslPolicy read back off the listener, got {read_back:?}"
        );
    }
}

/// The default this suite pins is a policy the published catalogue really carries, so the
/// listener reports a policy a handshake can be negotiated under rather than a name nothing
/// publishes.
#[tokio::test]
async fn the_default_policy_is_one_the_catalogue_publishes() {
    let (router, _engine) = emulator();
    let mut form = action("DescribeSSLPolicies");
    form.push(p("Names.member.1", DEFAULT_POLICY));
    let reply = call(&router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case the published catalogue: expected the read to be served, got {} {}",
        reply.status, reply.body
    );
    let policies = members(&reply.body, "SslPolicies");
    assert_eq!(
        policies.len(),
        1,
        "case the published catalogue: expected exactly the policy named, got {}",
        reply.body
    );
    assert!(
        policies[0].contains(&format!("<Name>{DEFAULT_POLICY}</Name>")),
        "case the published catalogue: expected the catalogue to carry {DEFAULT_POLICY}, got {}",
        policies[0]
    );
}
