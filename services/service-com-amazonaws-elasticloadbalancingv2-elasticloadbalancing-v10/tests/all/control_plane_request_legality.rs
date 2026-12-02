// SPDX-License-Identifier: CC0-1.0

//! What this control plane REFUSES before it writes anything, driven over the wire exactly
//! as a client drives it — awsQuery form body in, XML out.
//!
//! Every rule below is asserted over a TABLE whose rows differ along what the rule
//! generalises over, and every refusal row reads the resource back to show the refused call
//! left it exactly as it was:
//!
//! * `SslPolicy` names one of the predefined security policies this service publishes
//!   (`DescribeSSLPolicies`), on the create of a listener and on its modification; a name
//!   outside that catalogue is the modelled `SSLPolicyNotFoundException`.
//! * Each value a rule CONDITION matches on is at most as long as the member carrying it
//!   publishes — 128 characters for the strings a request is compared with, 40 for the name
//!   of the HTTP header a condition matches on — and a longer one is refused.
//! * Two target group attributes are bracketed to the ALGORITHM beside them: slow start
//!   works only with `round_robin`, anomaly mitigation only with `weighted_random`, and a
//!   collection that would hold an illegal pairing is the modelled
//!   `InvalidConfigurationRequestException`.
//! * A load balancer that carries security groups keeps at least one, so `SetSecurityGroups`
//!   refuses a request naming none — a value the request has to fix, under this service's own
//!   `ValidationError` — and leaves the groups it holds in place.
//! * `CreateTargetGroup` is idempotent over the target group's own CONFIGURATION — what a
//!   read of it reports — so a repeat that restates a default, or that carries other tags, is
//!   the same settings, while a repeat differing in a reported member is the modelled
//!   `DuplicateTargetGroupNameException`.
//! * A load balancer holds one listener per port: a create naming a port one of its listeners
//!   already holds is the modelled `DuplicateListenerException` whatever it carries, and of
//!   two creates racing on one port exactly one wins the port.
//!
//! The harness is `all/provisioning_loop.rs`'s, reused rather than written twice.

use crate::provisioning_loop::{
    action, attribute_sequence, call, emulator, first_text, members, p,
};
use smithy_server_runtime::MultiServiceRouter;

/// The awsQuery error code Elastic Load Balancing answers a value it cannot accept with, for
/// a rule its model documents in prose and declares no error shape for.
const VALIDATION_ERROR: &str = "ValidationError";

/// The awsQuery code of `SSLPolicyNotFoundException`
/// (`smithy_query(query="operation",operation="CreateListener")`).
const SSL_POLICY_NOT_FOUND: &str = "SSLPolicyNotFound";

/// The awsQuery code of `DuplicateListenerException`.
pub(crate) const DUPLICATE_LISTENER: &str = "DuplicateListener";

/// The awsQuery code of `DuplicateTargetGroupNameException`.
const DUPLICATE_TARGET_GROUP_NAME: &str = "DuplicateTargetGroupName";

/// The awsQuery code of `InvalidConfigurationRequestException`.
const INVALID_CONFIGURATION: &str = "InvalidConfigurationRequest";

/// A certificate ARN for the HTTPS listeners below. Nothing resolves it here: this suite
/// mounts this service alone, so the service that holds certificates answers nothing and
/// establishes nothing about it (`src/state/certificate_resolution.rs`); what the rows are
/// about is the security policy beside it.
const CERTIFICATE: &str = "arn:aws:acm:us-west-2:000000000000:certificate/policy-listener";

/// An Application Load Balancer over two subnets, which is the smallest placement the family
/// accepts; answers its ARN.
///
/// `pub(crate)` because the concurrency probe beside this suite (`all/zz_probe.rs`) races two
/// creates against a load balancer made exactly this way: ONE builder for the two, so they
/// cannot drift on how a load balancer under test is placed.
pub(crate) async fn load_balancer(router: &MultiServiceRouter, name: &str) -> String {
    let mut form = action("CreateLoadBalancer");
    form.push(p("Name", name));
    form.push(p("Subnets.member.1", "subnet-aaaa0001"));
    form.push(p("Subnets.member.2", "subnet-aaaa0002"));
    form.push(p("SecurityGroups.member.1", "sg-aaaa0001"));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "setup {name}: expected 200 from CreateLoadBalancer, got {} {}",
        reply.status, reply.body
    );
    first_text(&reply.body, "LoadBalancerArn")
        .unwrap_or_else(|| panic!("setup {name}: no LoadBalancerArn in {}", reply.body))
}

/// An HTTP/80 target group; answers its ARN.
///
/// `pub(crate)` for the same reason as [`load_balancer`].
pub(crate) async fn target_group(router: &MultiServiceRouter, name: &str) -> String {
    let mut form = action("CreateTargetGroup");
    form.push(p("Name", name));
    form.push(p("Protocol", "HTTP"));
    form.push(p("Port", "80"));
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

/// The `SslPolicy` a listener reports, read back where a client reads it.
async fn reported_policy(router: &MultiServiceRouter, listener: &str) -> Option<String> {
    let mut form = action("DescribeListeners");
    form.push(p("ListenerArns.member.1", listener));
    let reply = call(router, &form).await;
    first_text(&reply.body, "SslPolicy")
}

// ---------------------------------------------------------------------------
// The security policy a listener negotiates under.
// ---------------------------------------------------------------------------

/// Names the published catalogue carries, read off `DescribeSSLPolicies`' own entries
/// (`src/ops/describe_ssl_policies.rs`'s catalogue): the default a new listener takes, a
/// forward-secrecy policy and a TLS 1.3 one — none of them the policy any issue cited.
const PUBLISHED_POLICIES: [&str; 3] = [
    "ELBSecurityPolicy-2016-08",
    "ELBSecurityPolicy-FS-1-2-Res-2020-10",
    "ELBSecurityPolicy-TLS13-1-2-2021-06",
];

/// Values that name no published policy, spanning what the rule generalises over: a name of
/// the right shape that nothing publishes, a misspelling of a published one, a published name
/// with something appended, a published name in another case, and a value of another form
/// entirely.
const UNPUBLISHED_POLICIES: [(&str, &str); 5] = [
    ("a policy shape nothing publishes", "ELBSecurityPolicy-Nonexistent-9999"),
    ("a misspelled published policy", "ELBSecurityPolicy-2016-09"),
    ("a published name with a suffix", "ELBSecurityPolicy-2016-08-extra"),
    ("a published name in another case", "elbsecuritypolicy-2016-08"),
    ("a value of no policy form at all", "TLSv1.2"),
];

#[tokio::test]
async fn a_listener_is_created_only_under_a_published_security_policy() {
    let (router, _engine) = emulator();
    let group = target_group(&router, "ssl-create-tg").await;
    let lb = load_balancer(&router, "ssl-create-lb").await;

    let https = |port: i32, policy: &str| {
        let mut form = action("CreateListener");
        form.push(p("LoadBalancerArn", &lb));
        form.push(p("Protocol", "HTTPS"));
        form.push(p("Port", &port.to_string()));
        form.push(p("SslPolicy", policy));
        form.push(p("Certificates.member.1.CertificateArn", CERTIFICATE));
        form.push(p("DefaultActions.member.1.Type", "forward"));
        form.push(p("DefaultActions.member.1.TargetGroupArn", &group));
        form
    };

    // A published policy is accepted and is the policy the stored listener reports.
    for (index, policy) in PUBLISHED_POLICIES.iter().enumerate() {
        let port = 10_000 + index as i32;
        let created = call(&router, &https(port, policy)).await;
        assert_eq!(
            created.status, 200,
            "case {policy:?}: expected a published policy to be accepted, got {} {}",
            created.status, created.body
        );
        let listener = first_text(&created.body, "ListenerArn")
            .unwrap_or_else(|| panic!("case {policy:?}: no ListenerArn in {}", created.body));
        let reported = reported_policy(&router, &listener).await;
        assert_eq!(
            reported.as_deref(),
            Some(*policy),
            "case {policy:?}: the stored listener must report the policy it was created \
             under, got {reported:?}"
        );
    }

    // And a name the catalogue does not carry is refused, with no listener on that port.
    for (index, (case, policy)) in UNPUBLISHED_POLICIES.iter().enumerate() {
        let port = 20_000 + index as i32;
        let refused = call(&router, &https(port, policy)).await;
        assert_eq!(
            (refused.status, refused.error_code().as_str()),
            (400, SSL_POLICY_NOT_FOUND),
            "case {case:?}: expected 400 {SSL_POLICY_NOT_FOUND}, got {} {}",
            refused.status,
            refused.body
        );
        let mut form = action("DescribeListeners");
        form.push(p("LoadBalancerArn", &lb));
        let listeners = call(&router, &form).await;
        assert!(
            !listeners.body.contains(*policy),
            "case {case:?}: a refused create must store nothing, got {}",
            listeners.body
        );
    }
}

#[tokio::test]
async fn a_listener_is_modified_only_onto_a_published_security_policy() {
    let (router, _engine) = emulator();
    let group = target_group(&router, "ssl-modify-tg").await;
    let lb = load_balancer(&router, "ssl-modify-lb").await;

    let mut form = action("CreateListener");
    form.push(p("LoadBalancerArn", &lb));
    form.push(p("Protocol", "HTTPS"));
    form.push(p("Port", "443"));
    form.push(p("SslPolicy", PUBLISHED_POLICIES[0]));
    form.push(p("Certificates.member.1.CertificateArn", CERTIFICATE));
    form.push(p("DefaultActions.member.1.Type", "forward"));
    form.push(p("DefaultActions.member.1.TargetGroupArn", &group));
    let created = call(&router, &form).await;
    let listener = first_text(&created.body, "ListenerArn")
        .unwrap_or_else(|| panic!("setup: no ListenerArn in {}", created.body));

    for (case, policy) in UNPUBLISHED_POLICIES {
        let mut form = action("ModifyListener");
        form.push(p("ListenerArn", &listener));
        form.push(p("SslPolicy", policy));
        let refused = call(&router, &form).await;
        assert_eq!(
            (refused.status, refused.error_code().as_str()),
            (400, SSL_POLICY_NOT_FOUND),
            "case {case:?}: expected 400 {SSL_POLICY_NOT_FOUND}, got {} {}",
            refused.status,
            refused.body
        );
        let reported = reported_policy(&router, &listener).await;
        assert_eq!(
            reported.as_deref(),
            Some(PUBLISHED_POLICIES[0]),
            "case {case:?}: a refused modification must leave the policy as it was, got \
             {reported:?}"
        );
    }

    // And the modification onto another published policy is served.
    let mut form = action("ModifyListener");
    form.push(p("ListenerArn", &listener));
    form.push(p("SslPolicy", PUBLISHED_POLICIES[2]));
    let modified = call(&router, &form).await;
    assert_eq!(
        modified.status, 200,
        "case a published policy: expected the modification to be served, got {} {}",
        modified.status, modified.body
    );
    let reported = reported_policy(&router, &listener).await;
    assert_eq!(
        reported.as_deref(),
        Some(PUBLISHED_POLICIES[2]),
        "case a published policy: the listener must report the policy it was moved onto, got \
         {reported:?}"
    );
}

// ---------------------------------------------------------------------------
// How long a rule condition's values may be.
// ---------------------------------------------------------------------------

/// The maximum length of a string a rule condition matches a request against: "The maximum
/// length of each string is 128 characters", stated by `RuleCondition$Values`,
/// `HostHeaderConditionConfig$Values`, `PathPatternConditionConfig$Values`,
/// `HttpHeaderConditionConfig$Values`, `QueryStringConditionConfig$Values` and the
/// `RegexValues` members beside them.
const VALUE_CHARS: usize = 128;

/// The maximum length of the HTTP header NAME a condition matches on: "The maximum length is
/// 40 characters" (`HttpHeaderConditionConfig$HttpHeaderName`).
const HEADER_NAME_CHARS: usize = 40;

/// One condition the rule table drives: the member the value is carried under, and how to
/// write a condition of that member holding a value of a given length.
struct ConditionRow {
    case: &'static str,
    /// The condition's form fields for a value of `length` characters.
    fields: fn(usize) -> Vec<(String, String)>,
    /// The published maximum for that member.
    limit: usize,
}

/// A value of `length` characters that is admitted at every length — no wildcard, so the
/// wildcard quota never decides a row — inside the character sets the fields document, and
/// carrying the one label separator a `host-header` value must hold, so a row is refused for
/// its LENGTH and never for the form of the value it carries.
fn filler(length: usize) -> String {
    format!("{}.a", "a".repeat(length.saturating_sub(2)))
}

#[tokio::test]
async fn a_rule_condition_value_past_its_published_maximum_is_refused() {
    let (router, _engine) = emulator();
    let group = target_group(&router, "cond-length-tg").await;
    let lb = load_balancer(&router, "cond-length-lb").await;
    let mut form = action("CreateListener");
    form.push(p("LoadBalancerArn", &lb));
    form.push(p("Protocol", "HTTP"));
    form.push(p("Port", "80"));
    form.push(p("DefaultActions.member.1.Type", "forward"));
    form.push(p("DefaultActions.member.1.TargetGroupArn", &group));
    let created = call(&router, &form).await;
    let listener = first_text(&created.body, "ListenerArn")
        .unwrap_or_else(|| panic!("setup: no ListenerArn in {}", created.body));

    // The rows span the members a condition carries a matched value under: the two fields
    // with a top-level spelling, each field's own configuration shape, a query-string key and
    // value, a regular expression, and the header name beside them.
    let rows: &[ConditionRow] = &[
        ConditionRow {
            case: "a host-header value",
            fields: |length| {
                vec![
                    p("Conditions.member.1.Field", "host-header"),
                    p("Conditions.member.1.Values.member.1", &filler(length)),
                ]
            },
            limit: VALUE_CHARS,
        },
        ConditionRow {
            case: "a path-pattern value",
            fields: |length| {
                vec![
                    p("Conditions.member.1.Field", "path-pattern"),
                    p("Conditions.member.1.Values.member.1", &filler(length)),
                ]
            },
            limit: VALUE_CHARS,
        },
        ConditionRow {
            case: "a path-pattern value inside its own configuration",
            fields: |length| {
                vec![
                    p("Conditions.member.1.Field", "path-pattern"),
                    p(
                        "Conditions.member.1.PathPatternConfig.Values.member.1",
                        &filler(length),
                    ),
                ]
            },
            limit: VALUE_CHARS,
        },
        ConditionRow {
            case: "an http-header value",
            fields: |length| {
                vec![
                    p("Conditions.member.1.Field", "http-header"),
                    p(
                        "Conditions.member.1.HttpHeaderConfig.HttpHeaderName",
                        "x-probe",
                    ),
                    p(
                        "Conditions.member.1.HttpHeaderConfig.Values.member.1",
                        &filler(length),
                    ),
                ]
            },
            limit: VALUE_CHARS,
        },
        ConditionRow {
            case: "an http-header name",
            fields: |length| {
                vec![
                    p("Conditions.member.1.Field", "http-header"),
                    p(
                        "Conditions.member.1.HttpHeaderConfig.HttpHeaderName",
                        &filler(length),
                    ),
                    p(
                        "Conditions.member.1.HttpHeaderConfig.Values.member.1",
                        "probe",
                    ),
                ]
            },
            limit: HEADER_NAME_CHARS,
        },
        ConditionRow {
            case: "a query-string value",
            fields: |length| {
                vec![
                    p("Conditions.member.1.Field", "query-string"),
                    p(
                        "Conditions.member.1.QueryStringConfig.Values.member.1.Key",
                        "probe",
                    ),
                    p(
                        "Conditions.member.1.QueryStringConfig.Values.member.1.Value",
                        &filler(length),
                    ),
                ]
            },
            limit: VALUE_CHARS,
        },
        ConditionRow {
            case: "a query-string key",
            fields: |length| {
                vec![
                    p("Conditions.member.1.Field", "query-string"),
                    p(
                        "Conditions.member.1.QueryStringConfig.Values.member.1.Key",
                        &filler(length),
                    ),
                    p(
                        "Conditions.member.1.QueryStringConfig.Values.member.1.Value",
                        "probe",
                    ),
                ]
            },
            limit: VALUE_CHARS,
        },
        ConditionRow {
            case: "a host-header regular expression",
            fields: |length| {
                vec![
                    p("Conditions.member.1.Field", "host-header"),
                    p(
                        "Conditions.member.1.HostHeaderConfig.RegexValues.member.1",
                        &filler(length),
                    ),
                ]
            },
            limit: VALUE_CHARS,
        },
    ];

    let mut priority = 0;
    for row in rows {
        // Each published bound is driven at the length it admits and one past it.
        for (length, accepted) in [(row.limit, true), (row.limit + 1, false)] {
            priority += 1;
            let mut form = action("CreateRule");
            form.push(p("ListenerArn", &listener));
            form.push(p("Priority", &priority.to_string()));
            form.extend((row.fields)(length));
            form.push(p("Actions.member.1.Type", "forward"));
            form.push(p("Actions.member.1.TargetGroupArn", &group));
            let reply = call(&router, &form).await;
            let rules = {
                let mut form = action("DescribeRules");
                form.push(p("ListenerArn", &listener));
                call(&router, &form).await
            };
            // Whether the rule THIS row asked for is there: the rule of its own priority,
            // holding the value it sent as one whole element — a shorter value is a prefix of
            // a longer one another row stored, so the element's own bounds are what is
            // matched.
            let held = members(&rules.body, "Rules");
            let stored = held
                .iter()
                .any(|rule| {
                    rule.contains(&format!("<Priority>{priority}</Priority>"))
                        && rule.contains(&format!(">{}<", filler(length)))
                });
            if accepted {
                assert_eq!(
                    reply.status, 200,
                    "case {} at {length} characters: expected the published maximum to be \
                     accepted, got {} code {}",
                    row.case,
                    reply.status,
                    reply.error_code()
                );
                assert!(
                    stored,
                    "case {} at {length} characters: the accepted rule must be stored, got \
                     {} rules holding no such value",
                    row.case,
                    held.len()
                );
            } else {
                assert_eq!(
                    (reply.status, reply.error_code().as_str()),
                    (400, VALIDATION_ERROR),
                    "case {} at {length} characters: expected 400 {VALIDATION_ERROR}, got {} \
                     code {}",
                    row.case,
                    reply.status,
                    reply.error_code()
                );
                assert!(
                    !stored,
                    "case {} at {length} characters: a refused create must store nothing, got \
                     the value among {} rules",
                    row.case,
                    held.len()
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Which target group attributes hold together.
// ---------------------------------------------------------------------------

/// One row of the attribute-legality table: the keys and values the write carries, and
/// whether the collection it would leave behind is one a target group can hold.
struct AttributeRow {
    case: &'static str,
    attributes: &'static [(&'static str, &'static str)],
    legal: bool,
}

/// Write `attributes` on the target group `group`, and answer the reply.
async fn write_attributes(
    router: &MultiServiceRouter,
    group: &str,
    attributes: &[(&str, &str)],
) -> crate::provisioning_loop::Reply {
    let mut form = action("ModifyTargetGroupAttributes");
    form.push(p("TargetGroupArn", group));
    for (index, (key, value)) in attributes.iter().enumerate() {
        let at = index + 1;
        form.push(p(&format!("Attributes.member.{at}.Key"), key));
        form.push(p(&format!("Attributes.member.{at}.Value"), value));
    }
    call(router, &form).await
}

/// The value the target group `group` reports for the attribute `key`, read back where a
/// client reads it.
async fn reported_attribute(router: &MultiServiceRouter, group: &str, key: &str) -> String {
    all_attributes(router, group)
        .await
        .into_iter()
        .find(|(reported, _)| reported == key)
        .map(|(_, value)| value)
        .unwrap_or_else(|| panic!("the group must report {key}"))
}

/// The WHOLE attribute collection the target group `group` reports, in the order it reports
/// it — what a refused write must leave exactly as it was.
async fn all_attributes(router: &MultiServiceRouter, group: &str) -> Vec<(String, String)> {
    let mut form = action("DescribeTargetGroupAttributes");
    form.push(p("TargetGroupArn", group));
    let reply = call(router, &form).await;
    attribute_sequence(&reply.body)
}

#[tokio::test]
async fn target_group_attributes_bracketed_to_the_algorithm_are_refused_beside_another_one() {
    let (router, _engine) = emulator();

    // (the attributes one write carries, whether they hold together)
    //
    // The rows span the two bracketed attributes, each at a value that engages it and at the
    // value that does not, against each algorithm the attribute's own value set names.
    let rows: &[AttributeRow] = &[
        AttributeRow {
            case: "slow start with the rotation it is documented for",
            attributes: &[
                ("load_balancing.algorithm.type", "round_robin"),
                ("slow_start.duration_seconds", "60"),
            ],
            legal: true,
        },
        AttributeRow {
            case: "slow start with the fewest-requests algorithm",
            attributes: &[
                ("load_balancing.algorithm.type", "least_outstanding_requests"),
                ("slow_start.duration_seconds", "60"),
            ],
            legal: false,
        },
        AttributeRow {
            case: "slow start with the weighted draw",
            attributes: &[
                ("load_balancing.algorithm.type", "weighted_random"),
                ("slow_start.duration_seconds", "30"),
            ],
            legal: false,
        },
        AttributeRow {
            case: "slow start disabled beside the fewest-requests algorithm",
            attributes: &[
                ("load_balancing.algorithm.type", "least_outstanding_requests"),
                ("slow_start.duration_seconds", "0"),
            ],
            legal: true,
        },
        AttributeRow {
            case: "anomaly mitigation with the draw it is documented for",
            attributes: &[
                ("load_balancing.algorithm.type", "weighted_random"),
                ("load_balancing.algorithm.anomaly_mitigation", "on"),
            ],
            legal: true,
        },
        AttributeRow {
            case: "anomaly mitigation with the rotation",
            attributes: &[
                ("load_balancing.algorithm.type", "round_robin"),
                ("load_balancing.algorithm.anomaly_mitigation", "on"),
            ],
            legal: false,
        },
        AttributeRow {
            case: "anomaly mitigation off beside the rotation",
            attributes: &[
                ("load_balancing.algorithm.type", "round_robin"),
                ("load_balancing.algorithm.anomaly_mitigation", "off"),
            ],
            legal: true,
        },
        AttributeRow {
            case: "sticky sessions with the weighted draw",
            attributes: &[
                ("load_balancing.algorithm.type", "weighted_random"),
                ("stickiness.enabled", "true"),
            ],
            legal: false,
        },
        AttributeRow {
            case: "sticky sessions with the rotation",
            attributes: &[
                ("load_balancing.algorithm.type", "round_robin"),
                ("stickiness.enabled", "true"),
            ],
            legal: true,
        },
        AttributeRow {
            case: "sticky sessions with the fewest-requests algorithm",
            attributes: &[
                ("load_balancing.algorithm.type", "least_outstanding_requests"),
                ("stickiness.enabled", "true"),
            ],
            legal: true,
        },
        AttributeRow {
            case: "the weighted draw beside sticky sessions turned off",
            attributes: &[
                ("load_balancing.algorithm.type", "weighted_random"),
                ("stickiness.enabled", "false"),
            ],
            legal: true,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        // Each row writes on a group of its own, so no row is judged against another's
        // collection.
        let group = target_group(&router, &format!("attr-legality-{index}")).await;
        let before = all_attributes(&router, &group).await;
        let reply = write_attributes(&router, &group, row.attributes).await;
        let after = all_attributes(&router, &group).await;
        if row.legal {
            assert_eq!(
                reply.status, 200,
                "case {}: expected the pairing to be accepted, got {} {}",
                row.case, reply.status, reply.body
            );
            for (key, value) in row.attributes {
                let reported = reported_attribute(&router, &group, key).await;
                assert_eq!(
                    reported, *value,
                    "case {}: the group must report {key}={value}, got {reported:?}",
                    row.case
                );
            }
        } else {
            assert_eq!(
                (reply.status, reply.error_code().as_str()),
                (400, INVALID_CONFIGURATION),
                "case {}: expected 400 {INVALID_CONFIGURATION}, got {} {}",
                row.case,
                reply.status,
                reply.body
            );
            assert_eq!(
                after, before,
                "case {}: a refused write must leave the whole collection as it was",
                row.case
            );
        }
    }
}

#[tokio::test]
async fn a_bracketed_attribute_is_judged_against_the_value_the_group_already_carries() {
    let (router, _engine) = emulator();
    let group = target_group(&router, "attr-carried").await;

    // Slow start first, on the rotation the group carries by default: legal.
    let enabled = write_attributes(&router, &group, &[("slow_start.duration_seconds", "60")]).await;
    assert_eq!(
        enabled.status, 200,
        "case slow start on the default algorithm: expected 200, got {} {}",
        enabled.status, enabled.body
    );

    // Then the algorithm alone — the write names no slow start, and the one the group already
    // carries is what makes the collection illegal.
    let refused = write_attributes(
        &router,
        &group,
        &[(
            "load_balancing.algorithm.type",
            "least_outstanding_requests",
        )],
    )
    .await;
    assert_eq!(
        (refused.status, refused.error_code().as_str()),
        (400, INVALID_CONFIGURATION),
        "case the algorithm alone against a carried slow start: expected 400 \
         {INVALID_CONFIGURATION}, got {} {}",
        refused.status,
        refused.body
    );
    let algorithm = reported_attribute(&router, &group, "load_balancing.algorithm.type").await;
    assert_eq!(
        algorithm, "round_robin",
        "case the algorithm alone: a refused write must leave the algorithm as it was, got \
         {algorithm:?}"
    );

    // And once slow start is off again, the same write is served.
    let disabled =
        write_attributes(&router, &group, &[("slow_start.duration_seconds", "0")]).await;
    assert_eq!(
        disabled.status, 200,
        "case slow start turned off: expected 200, got {} {}",
        disabled.status, disabled.body
    );
    let served = write_attributes(
        &router,
        &group,
        &[(
            "load_balancing.algorithm.type",
            "least_outstanding_requests",
        )],
    )
    .await;
    assert_eq!(
        served.status, 200,
        "case the algorithm with slow start off: expected 200, got {} {}",
        served.status, served.body
    );
    let algorithm = reported_attribute(&router, &group, "load_balancing.algorithm.type").await;
    assert_eq!(
        algorithm, "least_outstanding_requests",
        "case the algorithm with slow start off: the group must report the algorithm it was \
         written to, got {algorithm:?}"
    );
}

/// One row of the stickiness-type table: the target group to create, the kinds a group of
/// that family admits, and the kinds it does not.
struct StickinessRow {
    case: &'static str,
    /// The fields the create carries beside the group's name.
    fields: &'static [(&'static str, &'static str)],
    admitted: &'static [&'static str],
    refused: &'static [&'static str],
}

/// Every `stickiness.type` is bracketed to ONE family of load balancer, so a value no target
/// group of this group's family can carry is refused and the group keeps the kind it had.
#[tokio::test]
async fn a_stickiness_type_is_refused_on_a_target_group_of_another_family() {
    let (router, _engine) = emulator();

    // The brackets `stickiness.type`'s own documentation states: "lb_cookie and app_cookie
    // for Application Load Balancers. source_ip for Network Load Balancers.
    // source_ip_dest_ip and source_ip_dest_ip_proto for Gateway Load Balancers."
    let rows: &[StickinessRow] = &[
        StickinessRow {
            case: "an HTTP target group (Application)",
            fields: &[("Protocol", "HTTP"), ("Port", "80"), ("VpcId", "vpc-1")],
            admitted: &["lb_cookie", "app_cookie"],
            refused: &["source_ip", "source_ip_dest_ip", "source_ip_dest_ip_proto"],
        },
        StickinessRow {
            case: "a TCP target group (Network)",
            fields: &[("Protocol", "TCP"), ("Port", "1234"), ("VpcId", "vpc-1")],
            admitted: &["source_ip"],
            refused: &["lb_cookie", "app_cookie", "source_ip_dest_ip_proto"],
        },
        StickinessRow {
            case: "a GENEVE target group (Gateway)",
            fields: &[("Protocol", "GENEVE"), ("Port", "6081"), ("VpcId", "vpc-1")],
            admitted: &["source_ip_dest_ip", "source_ip_dest_ip_proto"],
            refused: &["lb_cookie", "app_cookie", "source_ip"],
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let StickinessRow {
            case,
            fields,
            admitted,
            refused,
        } = row;
        let mut form = action("CreateTargetGroup");
        form.push(p("Name", &format!("sticky-family-{index}")));
        for (key, value) in *fields {
            form.push(p(key, value));
        }
        let created = call(&router, &form).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected 200 from CreateTargetGroup, got {} {}",
            created.status, created.body
        );
        let group = first_text(&created.body, "TargetGroupArn")
            .unwrap_or_else(|| panic!("case {case:?}: no TargetGroupArn in {}", created.body));

        for kind in *admitted {
            let reply = write_attributes(&router, &group, &[("stickiness.type", kind)]).await;
            assert_eq!(
                reply.status, 200,
                "case {case:?} with {kind:?}: expected the family's own kind to be accepted, \
                 got {} {}",
                reply.status, reply.body
            );
            let reported = reported_attribute(&router, &group, "stickiness.type").await;
            assert_eq!(
                reported, *kind,
                "case {case:?} with {kind:?}: the group must report the kind it was written \
                 to, got {reported:?}"
            );
        }
        for kind in *refused {
            let held = reported_attribute(&router, &group, "stickiness.type").await;
            let reply = write_attributes(&router, &group, &[("stickiness.type", kind)]).await;
            assert_eq!(
                (reply.status, reply.error_code().as_str()),
                (400, INVALID_CONFIGURATION),
                "case {case:?} with {kind:?}: expected 400 {INVALID_CONFIGURATION}, got {} {}",
                reply.status,
                reply.body
            );
            let after = reported_attribute(&router, &group, "stickiness.type").await;
            assert_eq!(
                after, held,
                "case {case:?} with {kind:?}: a refused write must leave the kind as it was, \
                 expected {held:?}, got {after:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The security groups a load balancer keeps.
// ---------------------------------------------------------------------------

/// The `SecurityGroupIds` a load balancer reports, read back where a client reads it.
async fn reported_security_groups(router: &MultiServiceRouter, arn: &str) -> Vec<String> {
    let mut form = action("DescribeLoadBalancers");
    form.push(p("LoadBalancerArns.member.1", arn));
    let reply = call(router, &form).await;
    let found = members(&reply.body, "LoadBalancers");
    let described = found
        .first()
        .unwrap_or_else(|| panic!("the load balancer must be described, got {}", reply.body));
    members(described, "SecurityGroups")
}

/// Set the security groups of `arn` to `groups` — an empty slice naming none at all, which
/// the wire form this API is called over carries as the member with nothing in it.
async fn set_security_groups(
    router: &MultiServiceRouter,
    arn: &str,
    groups: &[&str],
) -> crate::provisioning_loop::Reply {
    let mut form = action("SetSecurityGroups");
    form.push(p("LoadBalancerArn", arn));
    if groups.is_empty() {
        form.push(p("SecurityGroups", ""));
    }
    for (index, group) in groups.iter().enumerate() {
        form.push(p(
            &format!("SecurityGroups.member.{}", index + 1),
            group,
        ));
    }
    call(router, &form).await
}

#[tokio::test]
async fn a_load_balancer_that_carries_security_groups_keeps_at_least_one() {
    let (router, _engine) = emulator();
    let lb = load_balancer(&router, "sg-floor-lb").await;

    // (case, the groups the request names, whether the call is served)
    //
    // The rows differ in how many groups the request names: one, several, and none at all.
    let rows: &[(&str, &[&str], bool)] = &[
        ("one group", &["sg-aaaa0002"], true),
        ("two groups", &["sg-aaaa0002", "sg-aaaa0003"], true),
        ("no group at all", &[], false),
    ];

    for (case, groups, served) in rows {
        let held = reported_security_groups(&router, &lb).await;
        let reply = set_security_groups(&router, &lb, groups).await;
        let after = reported_security_groups(&router, &lb).await;
        if *served {
            assert_eq!(
                reply.status, 200,
                "case {case:?}: expected the call to be served, got {} {}",
                reply.status, reply.body
            );
            assert_eq!(
                after,
                groups.iter().map(|group| group.to_string()).collect::<Vec<_>>(),
                "case {case:?}: the load balancer must report the groups it was set to"
            );
        } else {
            assert_eq!(
                (reply.status, reply.error_code().as_str()),
                (400, VALIDATION_ERROR),
                "case {case:?}: expected 400 {VALIDATION_ERROR}, got {} {}",
                reply.status,
                reply.body
            );
            assert_eq!(
                after, held,
                "case {case:?}: a refused call must leave the groups as they were, expected \
                 {held:?}, got {after:?}"
            );
            assert!(
                !after.is_empty(),
                "case {case:?}: the load balancer must keep a security group, got {after:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// What makes a repeat of a create the same settings.
// ---------------------------------------------------------------------------

/// One row of the target-group repeat table: the fields the repeat carries beside the name,
/// and whether that is the same configuration as the first create's.
struct RepeatRow {
    case: &'static str,
    extra: &'static [(&'static str, &'static str)],
    same_settings: bool,
}

#[tokio::test]
async fn a_target_group_create_repeat_is_judged_by_the_configuration_a_read_reports() {
    let (router, _engine) = emulator();
    let name = "repeat-probe-tg";

    // The create every row below repeats: an HTTP/80 group of one VPC, with every
    // health-check member left to the default its documentation gives it.
    let create = |extra: &[(&str, &str)]| {
        let mut fields: Vec<(String, String)> = vec![
            p("Name", name),
            p("Protocol", "HTTP"),
            p("Port", "80"),
            p("VpcId", "vpc-12345678"),
        ];
        // A row's own field REPLACES the one the base create carries, so a row that names
        // another port sends that port rather than two.
        for (key, value) in extra {
            fields.retain(|(existing, _)| existing != key);
            fields.push(p(key, value));
        }
        let mut form = action("CreateTargetGroup");
        form.extend(fields);
        form
    };
    let created = call(&router, &create(&[])).await;
    assert_eq!(
        created.status, 200,
        "setup: expected 200 from CreateTargetGroup, got {} {}",
        created.status, created.body
    );
    let group = first_text(&created.body, "TargetGroupArn")
        .unwrap_or_else(|| panic!("setup: no TargetGroupArn in {}", created.body));

    // The rows differ along what the rule generalises over: a repeat identical to the first
    // create, one that spells out a member at the very value the first create defaulted it
    // to, one that carries tags (which no read of the group reports), and ones differing in a
    // member the group DOES report — its port, its protocol, its VPC, its target type and its
    // health-check schedule.
    let rows: &[RepeatRow] = &[
        RepeatRow {
            case: "the identical request",
            extra: &[],
            same_settings: true,
        },
        RepeatRow {
            case: "the documented default health-check cadence spelled out",
            extra: &[("HealthCheckIntervalSeconds", "30")],
            same_settings: true,
        },
        RepeatRow {
            case: "every documented default spelled out",
            extra: &[
                ("TargetType", "instance"),
                ("IpAddressType", "ipv4"),
                ("ProtocolVersion", "HTTP1"),
                ("HealthCheckProtocol", "HTTP"),
                ("HealthCheckPort", "traffic-port"),
                ("HealthCheckPath", "/"),
                ("HealthCheckEnabled", "true"),
                ("HealthCheckIntervalSeconds", "30"),
                ("HealthCheckTimeoutSeconds", "5"),
                ("HealthyThresholdCount", "5"),
                ("UnhealthyThresholdCount", "2"),
                ("Matcher.HttpCode", "200"),
            ],
            same_settings: true,
        },
        RepeatRow {
            case: "tags beside the same configuration",
            extra: &[("Tags.member.1.Key", "owner"), ("Tags.member.1.Value", "platform")],
            same_settings: true,
        },
        RepeatRow {
            case: "another port",
            extra: &[("Port", "8080")],
            same_settings: false,
        },
        RepeatRow {
            case: "another protocol",
            extra: &[("Protocol", "HTTPS")],
            same_settings: false,
        },
        RepeatRow {
            case: "another VPC",
            extra: &[("VpcId", "vpc-87654321")],
            same_settings: false,
        },
        RepeatRow {
            case: "another target type",
            extra: &[("TargetType", "ip")],
            same_settings: false,
        },
        RepeatRow {
            case: "another health-check cadence",
            extra: &[("HealthCheckIntervalSeconds", "60")],
            same_settings: false,
        },
    ];

    for row in rows {
        let repeat = call(&router, &create(row.extra)).await;
        if row.same_settings {
            assert_eq!(
                (repeat.status, first_text(&repeat.body, "TargetGroupArn")),
                (200, Some(group.clone())),
                "case {}: expected the stored target group, got {} {}",
                row.case,
                repeat.status,
                repeat.body
            );
        } else {
            assert_eq!(
                (repeat.status, repeat.error_code().as_str()),
                (400, DUPLICATE_TARGET_GROUP_NAME),
                "case {}: expected 400 {DUPLICATE_TARGET_GROUP_NAME}, got {} {}",
                row.case,
                repeat.status,
                repeat.body
            );
        }
        // However it was answered, the account still holds exactly one group of that name.
        let mut form = action("DescribeTargetGroups");
        form.push(p("Names.member.1", name));
        let described = call(&router, &form).await;
        let found = members(&described.body, "TargetGroups");
        assert_eq!(
            found.len(),
            1,
            "case {}: the name must still name one target group, got {}",
            row.case,
            described.body
        );
    }
}

/// Tagging a target group out of band is no change to its CONFIGURATION, so an identical
/// create afterwards is still the idempotent repeat.
#[tokio::test]
async fn tagging_a_target_group_does_not_change_what_a_create_repeat_is_judged_by() {
    let (router, _engine) = emulator();
    let name = "repeat-tagged-tg";
    let create = || {
        let mut form = action("CreateTargetGroup");
        form.push(p("Name", name));
        form.push(p("Protocol", "HTTP"));
        form.push(p("Port", "80"));
        form.push(p("VpcId", "vpc-12345678"));
        form
    };
    let created = call(&router, &create()).await;
    let group = first_text(&created.body, "TargetGroupArn")
        .unwrap_or_else(|| panic!("setup: no TargetGroupArn in {}", created.body));

    let mut form = action("AddTags");
    form.push(p("ResourceArns.member.1", &group));
    form.push(p("Tags.member.1.Key", "owner"));
    form.push(p("Tags.member.1.Value", "platform"));
    let tagged = call(&router, &form).await;
    assert_eq!(
        tagged.status, 200,
        "setup: expected 200 from AddTags, got {} {}",
        tagged.status, tagged.body
    );

    let repeat = call(&router, &create()).await;
    assert_eq!(
        (repeat.status, first_text(&repeat.body, "TargetGroupArn")),
        (200, Some(group.clone())),
        "case a repeat after the group was tagged: expected the stored target group, got {} {}",
        repeat.status,
        repeat.body
    );
}

// ---------------------------------------------------------------------------
// One listener per port.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_port_a_listener_already_holds_is_the_duplicate_whatever_the_create_carries() {
    let (router, _engine) = emulator();
    let group = target_group(&router, "port-held-tg").await;
    let other = target_group(&router, "port-held-tg-2").await;
    let lb = load_balancer(&router, "port-held-lb").await;

    let mut form = action("CreateListener");
    form.push(p("LoadBalancerArn", &lb));
    form.push(p("Protocol", "HTTP"));
    form.push(p("Port", "80"));
    form.push(p("DefaultActions.member.1.Type", "forward"));
    form.push(p("DefaultActions.member.1.TargetGroupArn", &group));
    let created = call(&router, &form).await;
    let listener = first_text(&created.body, "ListenerArn")
        .unwrap_or_else(|| panic!("setup: no ListenerArn in {}", created.body));

    // (case, the fields the repeat carries on the held port)
    //
    // The rows differ along what the rule is indifferent to: the same settings as the first
    // create, a different protocol, a different action type, a different action
    // configuration, and a different tag set.
    let rows: &[(&str, Vec<(String, String)>)] = &[
        (
            "the same settings",
            vec![
                p("Protocol", "HTTP"),
                p("DefaultActions.member.1.Type", "forward"),
                p("DefaultActions.member.1.TargetGroupArn", &group),
            ],
        ),
        (
            "another protocol",
            vec![
                p("Protocol", "HTTPS"),
                p("Certificates.member.1.CertificateArn", CERTIFICATE),
                p("DefaultActions.member.1.Type", "forward"),
                p("DefaultActions.member.1.TargetGroupArn", &group),
            ],
        ),
        (
            "another target group",
            vec![
                p("Protocol", "HTTP"),
                p("DefaultActions.member.1.Type", "forward"),
                p("DefaultActions.member.1.TargetGroupArn", &other),
            ],
        ),
        (
            "another action type",
            vec![
                p("Protocol", "HTTP"),
                p("DefaultActions.member.1.Type", "fixed-response"),
                p("DefaultActions.member.1.FixedResponseConfig.StatusCode", "503"),
            ],
        ),
        (
            "the same settings with a tag",
            vec![
                p("Protocol", "HTTP"),
                p("DefaultActions.member.1.Type", "forward"),
                p("DefaultActions.member.1.TargetGroupArn", &group),
                p("Tags.member.1.Key", "racer"),
                p("Tags.member.1.Value", "2"),
            ],
        ),
    ];

    for (case, fields) in rows {
        let mut form = action("CreateListener");
        form.push(p("LoadBalancerArn", &lb));
        form.push(p("Port", "80"));
        form.extend(fields.iter().cloned());
        let repeat = call(&router, &form).await;
        assert_eq!(
            (repeat.status, repeat.error_code().as_str()),
            (400, DUPLICATE_LISTENER),
            "case {case:?}: expected 400 {DUPLICATE_LISTENER}, got {} {}",
            repeat.status,
            repeat.body
        );
        // And the load balancer still holds exactly the one listener the first create made.
        let mut form = action("DescribeListeners");
        form.push(p("LoadBalancerArn", &lb));
        let listeners = call(&router, &form).await;
        let held = members(&listeners.body, "Listeners");
        assert_eq!(
            (
                held.len(),
                held.first().and_then(|one| first_text(one, "ListenerArn"))
            ),
            (1, Some(listener.clone())),
            "case {case:?}: the port must still be held by the first listener, got {}",
            listeners.body
        );
    }
}
