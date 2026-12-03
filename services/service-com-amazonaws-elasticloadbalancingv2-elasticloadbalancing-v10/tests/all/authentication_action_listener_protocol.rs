// SPDX-License-Identifier: CC0-1.0

//! WHICH listener performs a user-authentication action, driven over the wire exactly as a
//! client drives it.
//!
//! The rule, from `Action`'s own documentation
//! (`smithy_query(query="doc",shape="Action")`): "Optionally, a rule for an HTTPS listener
//! can also include one of the following user authentication actions:
//! `authenticate-oidc`, `authenticate-cognito`, or `jwt-validation`" — and each of the three
//! configuration members beside it is bracketed the same way ("[HTTPS listeners] Information
//! …"). So an action of one of those types is performed by an HTTPS listener and by no
//! other, and a request attaching one to a listener of any other protocol asks for something
//! that listener cannot do: the modelled `InvalidLoadBalancerActionException` (awsQuery code
//! `InvalidLoadBalancerAction`, HTTP 400), stating the TYPE the request carried.
//!
//! Asserted over a TABLE spanning what the rule generalises over — each of the three action
//! types the sentence names, on a listener that performs them and on one that does not, and
//! at each of the four places an action is attached to a listener (a rule's actions on the
//! create and on the modification, a listener's default actions on the create and on the
//! modification). Every refusal row reads the resource back, which is what proves the refused
//! call stored nothing, and the accepted rows prove the refusal is about the pairing rather
//! than about the operation.

use crate::listener_rules::{create_load_balancer, create_rule, rules_of, Form};
use crate::provisioning_loop::{
    action, call, create_http_target_group, emulator, first_text, members, p,
};
use crate::trust_store_lifecycle::message;
use service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::state::authentication_action_protocol_message;
use smithy_server_runtime::MultiServiceRouter;

/// The awsQuery error code of `InvalidLoadBalancerActionException`, which every operation
/// that takes an action models
/// (`smithy_query(query="operation",operation="CreateRule")`).
///
/// `pub(crate)` because the suite beside this one drives the other clause `Action`'s
/// documentation states about a rule's actions — which of them is performed last
/// (`all/rule_routing_action_order.rs`) — under the same modelled code and off the same
/// deployment, so the two cannot drift on either.
pub(crate) const INVALID_ACTION: &str = "InvalidLoadBalancerAction";

/// A certificate ARN for the HTTPS and TLS listeners below. Nothing resolves it here: this
/// suite mounts this service alone, so the service that holds certificates answers nothing
/// and establishes nothing about it (`src/state/certificate_resolution.rs`); what the rows
/// are about is the action beside it.
const CERTIFICATE: &str = "arn:aws:acm:us-west-2:000000000000:certificate/auth-action-listener";

/// The three action types the model brackets to an HTTPS listener, read off `Action`'s own
/// documentation (quoted in this suite's module docs) — the catalogue this suite's rows span.
const AUTHENTICATION_ACTION_TYPES: [&str; 3] =
    ["authenticate-oidc", "authenticate-cognito", "jwt-validation"];

/// The `Actions.member.<index>` fields of one authentication action of `kind`, carrying the
/// members its configuration shape marks required
/// (`smithy_query(query="shape",shape="AuthenticateOidcActionConfig")` and the two beside
/// it).
pub(crate) fn authentication_action(index: usize, kind: &str) -> Form {
    let member = format!("Actions.member.{index}");
    let mut fields = vec![
        p(&format!("{member}.Type"), kind),
        p(&format!("{member}.Order"), &index.to_string()),
    ];
    match kind {
        "authenticate-oidc" => {
            let config = format!("{member}.AuthenticateOidcConfig");
            for (name, value) in [
                ("Issuer", "https://idp.example.com"),
                (
                    "AuthorizationEndpoint",
                    "https://idp.example.com/oauth2/authorize",
                ),
                ("TokenEndpoint", "https://idp.example.com/oauth2/token"),
                ("UserInfoEndpoint", "https://idp.example.com/oauth2/userinfo"),
                ("ClientId", "oidc-client"),
                ("ClientSecret", "oidc-secret"),
            ] {
                fields.push(p(&format!("{config}.{name}"), value));
            }
        }
        "authenticate-cognito" => {
            let config = format!("{member}.AuthenticateCognitoConfig");
            for (name, value) in [
                (
                    "UserPoolArn",
                    "arn:aws:cognito-idp:us-west-2:000000000000:userpool/us-west-2_pool",
                ),
                ("UserPoolClientId", "pool-client"),
                ("UserPoolDomain", "auth.example.com"),
            ] {
                fields.push(p(&format!("{config}.{name}"), value));
            }
        }
        "jwt-validation" => {
            let config = format!("{member}.JwtValidationConfig");
            for (name, value) in [
                (
                    "JwksEndpoint",
                    "https://idp.example.com/.well-known/jwks.json",
                ),
                ("Issuer", "https://idp.example.com"),
            ] {
                fields.push(p(&format!("{config}.{name}"), value));
            }
        }
        other => panic!("no configuration is spelled for the action type {other:?}"),
    }
    fields
}

/// The `Actions.member.<index>` fields of one fixed-response action, which is the routing
/// action a rule carrying an authentication action ends with.
pub(crate) fn fixed_response_at(index: usize, body: &str) -> Form {
    let member = format!("Actions.member.{index}");
    vec![
        p(&format!("{member}.Type"), "fixed-response"),
        p(&format!("{member}.Order"), &index.to_string()),
        p(&format!("{member}.FixedResponseConfig.StatusCode"), "200"),
        p(&format!("{member}.FixedResponseConfig.MessageBody"), body),
    ]
}

/// One path-pattern condition, so a rule row carries a condition at all.
pub(crate) fn path_pattern(path: &str) -> Form {
    vec![
        p("Conditions.member.1.Field", "path-pattern"),
        p("Conditions.member.1.PathPatternConfig.Values.member.1", path),
    ]
}

/// A listener of `protocol` on `port`, forwarding to `target_group`, carrying the default
/// certificate a TLS-terminating protocol needs and `extra`.
fn listener_form(
    load_balancer: &str,
    target_group: &str,
    protocol: &str,
    port: i32,
    extra: Form,
) -> Form {
    let mut form = action("CreateListener");
    form.push(p("LoadBalancerArn", load_balancer));
    form.push(p("Protocol", protocol));
    form.push(p("Port", &port.to_string()));
    if protocol == "HTTPS" || protocol == "TLS" {
        form.push(p("Certificates.member.1.CertificateArn", CERTIFICATE));
    }
    if extra.is_empty() {
        form.push(p("DefaultActions.member.1.Type", "forward"));
        form.push(p("DefaultActions.member.1.TargetGroupArn", target_group));
    } else {
        form.extend(extra);
    }
    form
}

/// Create a listener that must be accepted and answer its ARN.
async fn create_listener(
    router: &MultiServiceRouter,
    case: &str,
    load_balancer: &str,
    target_group: &str,
    protocol: &str,
    port: i32,
) -> String {
    let reply = call(
        router,
        &listener_form(load_balancer, target_group, protocol, port, Vec::new()),
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "setup {case}: expected the {protocol} listener on {port} to be created, got {} {}",
        reply.status, reply.body
    );
    first_text(&reply.body, "ListenerArn")
        .unwrap_or_else(|| panic!("setup {case}: no ListenerArn in {}", reply.body))
}

/// The `DescribeRules` body for one listener, which is where a stored rule's actions are
/// read back.
async fn described_rules(router: &MultiServiceRouter, case: &str, listener: &str) -> String {
    let mut form = action("DescribeRules");
    form.push(p("ListenerArn", listener));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case {case}: expected the rules to be read, got {} {}",
        reply.status, reply.body
    );
    reply.body
}

/// A load balancer, a target group and one listener of each protocol the rows pair an
/// authentication action with.
pub(crate) struct Deployment {
    pub(crate) router: MultiServiceRouter,
    pub(crate) target_group: String,
    pub(crate) http: String,
    pub(crate) https: String,
}

pub(crate) async fn deployment(name: &str) -> Deployment {
    let (router, _engine) = emulator();
    let load_balancer = create_load_balancer(&router, name).await;
    let target_group = create_http_target_group(&router, &format!("{name}-tg")).await;
    let http = create_listener(
        &router,
        "the HTTP listener",
        &load_balancer,
        &target_group,
        "HTTP",
        80,
    )
    .await;
    let https = create_listener(
        &router,
        "the HTTPS listener",
        &load_balancer,
        &target_group,
        "HTTPS",
        443,
    )
    .await;
    Deployment {
        router,
        target_group,
        http,
        https,
    }
}

/// RULE: a rule carrying a user-authentication action is created on an HTTPS listener and
/// refused on a listener of any other protocol, naming the type the request carried.
#[tokio::test]
async fn create_rule_takes_an_authentication_action_only_on_an_https_listener() {
    let field = deployment("auth-action-create").await;
    let router = &field.router;

    for (index, kind) in AUTHENTICATION_ACTION_TYPES.iter().enumerate() {
        let priority = i32::try_from(index + 1).expect("a rule priority");
        let mut fields = path_pattern(&format!("/auth-{index}"));
        fields.extend(authentication_action(1, kind));
        fields.extend(fixed_response_at(2, "guarded"));

        let before = rules_of(router, kind, &field.http).await;
        let refused = create_rule(router, &field.http, &priority.to_string(), &fields).await;
        assert_eq!(
            (
                refused.status,
                refused.error_code(),
                message(&refused).as_str()
            ),
            (
                400,
                INVALID_ACTION.to_string(),
                authentication_action_protocol_message(kind).as_str()
            ),
            "case {kind:?} on an HTTP listener: expected the modelled refusal naming the \
             action type, got {} {}",
            refused.status,
            refused.body
        );
        let after = rules_of(router, kind, &field.http).await;
        assert_eq!(
            after, before,
            "case {kind:?} on an HTTP listener: a refused create stores nothing, got {after:?}"
        );

        // The same action list on the listener that performs it: the refusal above is about
        // the pairing, not about the action or the operation.
        let served = create_rule(router, &field.https, &priority.to_string(), &fields).await;
        assert_eq!(
            served.status, 200,
            "case {kind:?} on an HTTPS listener: expected the rule to be created, got {} {}",
            served.status, served.body
        );
        let reported = described_rules(router, kind, &field.https).await;
        assert!(
            reported.contains(*kind),
            "case {kind:?} on an HTTPS listener: the stored rule must carry the action, got \
             {reported}"
        );
    }

    // And a rule carrying no authentication action at all is created on the HTTP listener,
    // so nothing about that listener's rules is refused as such.
    let mut fields = path_pattern("/open");
    fields.extend(fixed_response_at(1, "open"));
    let served = create_rule(router, &field.http, "40", &fields).await;
    assert_eq!(
        served.status, 200,
        "case a rule with no authentication action: expected 200, got {} {}",
        served.status, served.body
    );
}

/// RULE, through the modification: a rule cannot be left carrying an authentication action
/// on a listener that performs none, and the refused modification leaves the rule as it was.
#[tokio::test]
async fn modify_rule_takes_an_authentication_action_only_on_an_https_listener() {
    let field = deployment("auth-action-modify").await;
    let router = &field.router;

    for (case, listener, refused_with) in [
        ("an HTTP listener", &field.http, true),
        ("an HTTPS listener", &field.https, false),
    ] {
        let mut fields = path_pattern("/guard");
        fields.extend(fixed_response_at(1, "plain"));
        let created = create_rule(router, listener, "7", &fields).await;
        assert_eq!(
            created.status, 200,
            "setup {case}: expected the rule to be created, got {} {}",
            created.status, created.body
        );
        let rule = first_text(&created.body, "RuleArn")
            .unwrap_or_else(|| panic!("setup {case}: no RuleArn in {}", created.body));

        let kind = AUTHENTICATION_ACTION_TYPES[0];
        let mut form = action("ModifyRule");
        form.push(p("RuleArn", &rule));
        form.extend(authentication_action(1, kind));
        form.extend(fixed_response_at(2, "guarded"));
        let reply = call(router, &form).await;

        if refused_with {
            assert_eq!(
                (reply.status, reply.error_code(), message(&reply).as_str()),
                (
                    400,
                    INVALID_ACTION.to_string(),
                    authentication_action_protocol_message(kind).as_str()
                ),
                "case {case}: expected the modelled refusal naming the action type, got {} {}",
                reply.status,
                reply.body
            );
        } else {
            assert_eq!(
                reply.status, 200,
                "case {case}: expected the modification to be served, got {} {}",
                reply.status, reply.body
            );
        }

        let reported = described_rules(router, case, listener).await;
        assert_eq!(
            reported.contains(kind),
            !refused_with,
            "case {case}: expected the stored rule to carry the authentication action: \
             {}, got {reported}",
            !refused_with
        );
    }
}

/// RULE, for a listener's DEFAULT actions: a listener carries an authentication action among
/// them only on an HTTPS listener, on the create and through the modification that would move
/// it onto another protocol.
#[tokio::test]
async fn a_listener_default_action_authenticates_only_on_an_https_listener() {
    let (router, _engine) = emulator();
    let load_balancer = create_load_balancer(&router, "auth-default-action").await;
    let target_group = create_http_target_group(&router, "auth-default-action-tg").await;

    /// The default-action fields of a listener that authenticates in front of its forward.
    fn guarded_default_actions(target_group: &str) -> Form {
        let mut fields: Form = authentication_action(1, "authenticate-cognito")
            .into_iter()
            .map(|(key, value)| (key.replace("Actions.member", "DefaultActions.member"), value))
            .collect();
        fields.push(p("DefaultActions.member.2.Type", "forward"));
        fields.push(p("DefaultActions.member.2.Order", "2"));
        fields.push(p("DefaultActions.member.2.TargetGroupArn", target_group));
        fields
    }

    // The create: refused on the listener that performs no authentication, and nothing is
    // stored on that port.
    let refused = call(
        &router,
        &listener_form(
            &load_balancer,
            &target_group,
            "HTTP",
            8080,
            guarded_default_actions(&target_group),
        ),
    )
    .await;
    assert_eq!(
        (
            refused.status,
            refused.error_code(),
            message(&refused).as_str()
        ),
        (
            400,
            INVALID_ACTION.to_string(),
            authentication_action_protocol_message("authenticate-cognito").as_str()
        ),
        "case an HTTP listener whose default action authenticates: expected the modelled \
         refusal, got {} {}",
        refused.status,
        refused.body
    );
    let mut form = action("DescribeListeners");
    form.push(p("LoadBalancerArn", &load_balancer));
    let listeners = call(&router, &form).await;
    // Read the PORTS the load balancer reports rather than searching the whole envelope for
    // the digits: every answer carries a `RequestId` of its own as well, and a digit run can
    // turn up inside one, which would decide this assertion by the id the call happened to be
    // given instead of by what the store holds.
    let ports: Vec<Option<String>> = members(&listeners.body, "Listeners")
        .iter()
        .map(|listener| first_text(listener, "Port"))
        .collect();
    assert!(
        !ports.iter().any(|port| port.as_deref() == Some("8080")),
        "case an HTTP listener whose default action authenticates: a refused create stores \
         nothing, got the ports {ports:?} in {}",
        listeners.body
    );

    // And served on the listener that performs it.
    let served = call(
        &router,
        &listener_form(
            &load_balancer,
            &target_group,
            "HTTPS",
            8443,
            guarded_default_actions(&target_group),
        ),
    )
    .await;
    assert_eq!(
        served.status, 200,
        "case an HTTPS listener whose default action authenticates: expected the listener to \
         be created, got {} {}",
        served.status, served.body
    );
    let listener = first_text(&served.body, "ListenerArn").unwrap_or_else(|| {
        panic!(
            "case an HTTPS listener whose default action authenticates: no ListenerArn in {}",
            served.body
        )
    });

    // The modification that would leave that listener on a protocol performing none is
    // refused, and the listener keeps the protocol it had.
    let mut form = action("ModifyListener");
    form.push(p("ListenerArn", &listener));
    form.push(p("Protocol", "HTTP"));
    let moved = call(&router, &form).await;
    assert_eq!(
        (moved.status, moved.error_code(), message(&moved).as_str()),
        (
            400,
            INVALID_ACTION.to_string(),
            authentication_action_protocol_message("authenticate-cognito").as_str()
        ),
        "case a move off HTTPS with an authenticating default action: expected the modelled \
         refusal, got {} {}",
        moved.status,
        moved.body
    );
    let mut form = action("DescribeListeners");
    form.push(p("ListenerArns.member.1", &listener));
    let described = call(&router, &form).await;
    let reported = members(&described.body, "Listeners");
    assert_eq!(
        reported.len(),
        1,
        "case a move off HTTPS with an authenticating default action: expected the listener \
         to be reported, got {}",
        described.body
    );
    assert_eq!(
        first_text(&reported[0], "Protocol").as_deref(),
        Some("HTTPS"),
        "case a move off HTTPS with an authenticating default action: a refused modification \
         leaves the protocol as it was, got {}",
        reported[0]
    );
}
