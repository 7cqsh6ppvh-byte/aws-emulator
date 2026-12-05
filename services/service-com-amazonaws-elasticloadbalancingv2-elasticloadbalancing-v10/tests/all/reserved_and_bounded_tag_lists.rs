// SPDX-License-Identifier: CC0-1.0

//! The two rules every operation that WRITES tags holds a `Tags` list to, over the wire: a
//! key in the namespace Amazon Web Services keeps for its own tags is one no CLIENT may
//! assign, and a list naming more tags than one resource carries can never be stored.
//! Either way the call is refused in full and nothing it asked for is written — no tag on an
//! existing resource, and no resource for a create.
//!
//! The rule is about a `Tags` LIST rather than about one operation, so the suites below drive
//! it through every operation of this service that takes one — the tag write itself and each
//! create that can tag the resource it mints — and the rows span what the rule generalises
//! over: the letter case of the reserved prefix, what follows it, where the offending key
//! sits in the list, and the list's length at the published bound and one past it. The
//! recorded call (one `AddTags` carrying a single lower-case `aws:` key, and one
//! `CreateLoadBalancer` carrying more tags than a resource holds) is two rows of it.
//!
//! One suite drives THE OTHER HALF of the namespace rule: the tags Amazon Web Services sets
//! from inside itself. The reserved namespace binds a CLIENT's request, while a service
//! provisioning a resource on a caller's behalf is what SETS such a tag, through no public
//! API — in this emulator over the in-process callback, which the framework stamps — so a
//! request on that path stores a reserved key, and the per-resource bound (a rule about the
//! tag set a resource may hold rather than about a caller) still holds there.
//!
//! The refusal's own sentences are spelled out here rather than imported, so a wrong constant
//! in the implementation cannot make this suite pass. The wire harness, the tag-request
//! builder and the read-back helpers are the ones the sibling suites already carry
//! (`provisioning_loop`, `resource_tags`, `tag_writes`, `listener_rules`); nothing here
//! restates them.

use smithy_server_runtime::{CallbackRecursionDepth, MultiServiceRouter};

use crate::listener_rules::{forward_to, host_header};
use crate::provisioning_loop::{
    action, call, create_http_target_group, emulator, encode, members, p, Reply, REGION,
};
use crate::resource_tags::{sorted, tag_fields};
use crate::tag_writes::{add_tags_to, distinct_tags, message, owned, stored};
use crate::target_group_attributes_and_modification::unescaped;
use service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::state::TAGS_PER_RESOURCE;

/// The status and awsQuery code a request naming a key the caller may not assign is answered
/// under: the service's own `ValidationError`, which is what it answers a value the request
/// has to fix with.
const RESERVED_STATUS: u16 = 400;
const RESERVED_CODE: &str = "ValidationError";

/// The status and awsQuery code a `Tags` list past the per-resource bound is answered under:
/// the modelled `TooManyTagsException`.
const TOO_MANY_STATUS: u16 = 400;
const TOO_MANY_CODE: &str = "TooManyTags";

/// The fixed sentence the per-resource tag bound is refused with — it states neither the
/// quota nor the count the request carried.
const TOO_MANY_TAGS: &str = "The specified resource contains too many tags";

/// The sentence a key in the reserved namespace is refused with: fixed text carrying the key
/// the request sent and the prefix it may not start with.
fn reserved_refusal(key: &str) -> String {
    format!("Tag key '{key}' cannot start with 'aws:'")
}

/// One row of the reserved-key table: the case, the tag list the call carries, and the key
/// the refusal must name.
type ReservedRow = (&'static str, Vec<(String, String)>, &'static str);

/// Tag lists carrying a key in the reserved namespace.
///
/// The rows differ in the letter case of the prefix (the namespace is the one AWS reserves,
/// not one spelling of it), in what follows the prefix, and in where the offending key sits
/// in the list — the model constrains a `Tag` only by its characters and lengths
/// (`smithy_query(query="shape",shape="Tag")`: `Key` length 1..128 matching
/// `^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$`), so every key below is a value the boundary accepts.
fn reserved_rows() -> Vec<ReservedRow> {
    vec![
        ("the key alone", owned(&[("aws:owner", "me")]), "aws:owner"),
        (
            "a reserved key after a legitimate one",
            owned(&[("tier", "web"), ("aws:owner", "me")]),
            "aws:owner",
        ),
        (
            "a reserved key between legitimate ones",
            owned(&[
                ("tier", "web"),
                ("aws:cloudformation:stack-name", "deployed"),
                ("env", "prod"),
            ]),
            "aws:cloudformation:stack-name",
        ),
        (
            "an upper-case prefix",
            owned(&[("AWS:owner", "me")]),
            "AWS:owner",
        ),
        (
            "a mixed-case prefix",
            owned(&[("Aws:created-by", "cfn")]),
            "Aws:created-by",
        ),
        ("the prefix alone", owned(&[("aws:", "")]), "aws:"),
    ]
}

/// Tag keys that merely LOOK reserved: the letters without the separator, the prefix inside
/// the key rather than at its head, and a key of the caller's own namespace. Each one is a
/// key a caller may assign, so each must be stored.
fn lookalike_keys() -> Vec<&'static str> {
    vec!["aws", "awsome", "aws-owner", "team:aws:owner", "_aws:owner", "owner"]
}

/// Send one awsQuery request on the IN-PROCESS callback path: the request carries the
/// framework's own recursion-depth stamp, which is a typed request extension of this process
/// and so cannot arrive from a socket. It is the path a request another emulated service
/// makes while provisioning a resource on a caller's behalf travels on.
async fn call_in_process(router: &MultiServiceRouter, pairs: &[(String, String)]) -> Reply {
    let body = pairs
        .iter()
        .map(|(key, value)| format!("{}={}", encode(key), encode(value)))
        .collect::<Vec<_>>()
        .join("&");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!(
            "https://elasticloadbalancingv2.{REGION}.amazonaws.com/"
        ))
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}\
                 /elasticloadbalancingv2/aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .extension(CallbackRecursionDepth(1))
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    Reply {
        status: response.status().as_u16(),
        body: String::from_utf8_lossy(response.body()).to_string(),
    }
}

/// `CreateLoadBalancer` across two subnets, carrying `tags`.
async fn create_load_balancer(
    router: &MultiServiceRouter,
    name: &str,
    tags: &[(String, String)],
) -> Reply {
    let mut form = action("CreateLoadBalancer");
    form.push(p("Name", name));
    form.push(p("Subnets.member.1", "subnet-11111111"));
    form.push(p("Subnets.member.2", "subnet-22222222"));
    form.extend(tag_fields(tags));
    call(router, &form).await
}

/// `CreateTargetGroup` over HTTP, carrying `tags`.
async fn create_target_group(
    router: &MultiServiceRouter,
    name: &str,
    tags: &[(String, String)],
) -> Reply {
    let mut form = action("CreateTargetGroup");
    form.push(p("Name", name));
    form.push(p("Protocol", "HTTP"));
    form.push(p("Port", "80"));
    form.push(p("VpcId", "vpc-12345678"));
    form.extend(tag_fields(tags));
    call(router, &form).await
}

/// `CreateListener` on `port`, forwarding to `tg_arn` and carrying `tags`.
async fn create_listener(
    router: &MultiServiceRouter,
    lb_arn: &str,
    tg_arn: &str,
    port: i32,
    tags: &[(String, String)],
) -> Reply {
    let mut form = action("CreateListener");
    form.push(p("LoadBalancerArn", lb_arn));
    form.push(p("Protocol", "HTTP"));
    form.push(p("Port", &port.to_string()));
    form.push(p("DefaultActions.member.1.Type", "forward"));
    form.push(p("DefaultActions.member.1.TargetGroupArn", tg_arn));
    form.extend(tag_fields(tags));
    call(router, &form).await
}

/// `CreateRule` forwarding `host` to `tg_arn` at `priority`, carrying `tags`.
async fn create_rule(
    router: &MultiServiceRouter,
    listener_arn: &str,
    priority: i32,
    tg_arn: &str,
    host: &str,
    tags: &[(String, String)],
) -> Reply {
    let mut form = action("CreateRule");
    form.push(p("ListenerArn", listener_arn));
    form.push(p("Priority", &priority.to_string()));
    form.extend(host_header(host));
    form.extend(forward_to(tg_arn));
    form.extend(tag_fields(tags));
    call(router, &form).await
}

/// The ARN a served create answered with.
fn created(case: &str, reply: &Reply, member: &str) -> String {
    assert_eq!(
        reply.status, 200,
        "case {case}: expected the create to be served, got {} body {}",
        reply.status, reply.body
    );
    reply
        .text(member)
        .unwrap_or_else(|| panic!("case {case}: no {member} in {}", reply.body))
}

/// `DescribeLoadBalancers` selecting `name`.
async fn load_balancers_named(router: &MultiServiceRouter, name: &str) -> Reply {
    let mut form = action("DescribeLoadBalancers");
    form.push(p("Names.member.1", name));
    call(router, &form).await
}

/// `DescribeTargetGroups` selecting `name`.
async fn target_groups_named(router: &MultiServiceRouter, name: &str) -> Reply {
    let mut form = action("DescribeTargetGroups");
    form.push(p("Names.member.1", name));
    call(router, &form).await
}

/// How many listeners the load balancer `lb_arn` carries.
async fn listener_count(router: &MultiServiceRouter, case: &str, lb_arn: &str) -> usize {
    let mut form = action("DescribeListeners");
    form.push(p("LoadBalancerArn", lb_arn));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case {case}: expected the listener read to be served, got {} body {}",
        reply.status, reply.body
    );
    members(&reply.body, "Listeners").len()
}

/// How many rules the listener `listener_arn` carries, the default one included.
async fn rule_count(router: &MultiServiceRouter, case: &str, listener_arn: &str) -> usize {
    let mut form = action("DescribeRules");
    form.push(p("ListenerArn", listener_arn));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case {case}: expected the rule read to be served, got {} body {}",
        reply.status, reply.body
    );
    members(&reply.body, "Rules").len()
}

/// Assert `reply` is the refusal a key in the reserved namespace earns, naming `key`.
fn assert_reserved(case: &str, reply: &Reply, key: &str) {
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (RESERVED_STATUS, RESERVED_CODE),
        "case {case:?}: expected {RESERVED_STATUS} {RESERVED_CODE}, got {} body {}",
        reply.status,
        reply.body
    );
    let expected = reserved_refusal(key);
    let stated = unescaped(&message(reply));
    assert_eq!(
        stated, expected,
        "case {case:?}: expected the message {expected:?}, got {stated:?}"
    );
}

/// Assert `reply` is the refusal a `Tags` list past the per-resource bound earns.
fn assert_too_many_tags(case: &str, reply: &Reply) {
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (TOO_MANY_STATUS, TOO_MANY_CODE),
        "case {case:?}: expected {TOO_MANY_STATUS} {TOO_MANY_CODE}, got {} body {}",
        reply.status,
        reply.body
    );
    let stated = unescaped(&message(reply));
    assert_eq!(
        stated, TOO_MANY_TAGS,
        "case {case:?}: expected the message {TOO_MANY_TAGS:?}, got {stated:?}"
    );
}

// ---------------------------------------------------------------------------
// A tag write naming a key in the reserved namespace.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_tag_write_naming_a_reserved_key_is_refused_and_stores_nothing() {
    let (router, _engine) = emulator();
    let tg = create_http_target_group(&router, "rsv-tag-tg").await;

    // The tags the resource carries before every refused call, so each row can assert that
    // the refusal left them exactly as they were — a tag write is all-or-nothing.
    let already = owned(&[("owner", "sim2real")]);
    let accepted = add_tags_to(&router, &tg, &already).await;
    assert_eq!(
        accepted.status, 200,
        "case tag the target group: expected 200, got {} body {}",
        accepted.status, accepted.body
    );

    for (case, tags, key) in reserved_rows() {
        let refused = add_tags_to(&router, &tg, &tags).await;
        assert_reserved(case, &refused, key);
        assert_eq!(
            stored(&router, &tg).await,
            sorted(&already),
            "case {case:?}: expected the refused write to leave the stored tags alone"
        );
    }
}

#[tokio::test]
async fn a_tag_key_outside_the_reserved_namespace_is_stored() {
    let (router, _engine) = emulator();
    let tg = create_http_target_group(&router, "rsv-ok-tg").await;

    let mut expected: Vec<(String, String)> = Vec::new();
    for key in lookalike_keys() {
        let tags = vec![(key.to_string(), "mine".to_string())];
        let reply = add_tags_to(&router, &tg, &tags).await;
        assert_eq!(
            reply.status, 200,
            "case {key:?}: expected a key of the caller's own namespace to be stored, got {} body {}",
            reply.status, reply.body
        );
        expected.extend(tags);
        assert_eq!(
            stored(&router, &tg).await,
            sorted(&expected),
            "case {key:?}: expected the key to be stored"
        );
    }
}

// ---------------------------------------------------------------------------
// The other half of the namespace rule: the tags AWS sets from inside itself.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_provisioning_service_sets_a_reserved_tag_key_over_the_in_process_path() {
    let (router, _engine) = emulator();

    // The stack provenance a provisioning service records about a resource it created sits
    // in the reserved namespace, and it arrives on the in-process callback path — so it is
    // stored, beside the caller's own tags.
    let provenance = owned(&[
        ("aws:cloudformation:stack-name", "an-estate"),
        ("owner", "sim2real"),
    ]);
    let mut form = action("CreateLoadBalancer");
    form.push(p("Name", "provisioned-lb"));
    form.push(p("Subnets.member.1", "subnet-11111111"));
    form.push(p("Subnets.member.2", "subnet-22222222"));
    form.extend(tag_fields(&provenance));
    let reply = call_in_process(&router, &form).await;
    let lb = created("a provisioned create", &reply, "LoadBalancerArn");
    assert_eq!(
        stored(&router, &lb).await,
        sorted(&provenance),
        "case a provisioned create: expected the provenance tags to be stored"
    );

    // And so is a tag write on that path, which is how a later deployment re-stamps them.
    let restamped = owned(&[("aws:cloudformation:logical-id", "LoadBalancer")]);
    let mut form = action("AddTags");
    form.push(p("ResourceArns.member.1", &lb));
    form.extend(tag_fields(&restamped));
    let reply = call_in_process(&router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case a provisioned tag write: expected 200, got {} body {}",
        reply.status, reply.body
    );
    let mut expected = provenance.clone();
    expected.extend(restamped);
    assert_eq!(
        stored(&router, &lb).await,
        sorted(&expected),
        "case a provisioned tag write: expected the key to be stored beside the others"
    );

    // The per-resource bound is NOT a rule about a caller, so it holds on that path too.
    let mut form = action("AddTags");
    form.push(p("ResourceArns.member.1", &lb));
    form.extend(tag_fields(&distinct_tags(TAGS_PER_RESOURCE + 1)));
    let refused = call_in_process(&router, &form).await;
    assert_too_many_tags("a provisioned tag write past the bound", &refused);
    assert_eq!(
        stored(&router, &lb).await,
        sorted(&expected),
        "case a provisioned tag write past the bound: expected the stored tags to be left \
         alone"
    );
}

// ---------------------------------------------------------------------------
// A create naming a reserved key mints nothing.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_create_naming_a_reserved_tag_key_is_refused_and_mints_nothing() {
    let (router, _engine) = emulator();

    // One list for every create below: a legitimate tag beside a reserved one, which is the
    // shape of request a client sends when its tagging convention copies a key AWS owns.
    let tags = owned(&[("owner", "sim2real"), ("aws:owner", "me")]);
    let legitimate = owned(&[("owner", "sim2real")]);

    // CreateLoadBalancer: refused, and the name it asked for stays free — the read that
    // selects by name resolves nothing, which is this read's modelled refusal rather than an
    // empty list.
    let lb_name = "rsv-create-lb";
    let refused = create_load_balancer(&router, lb_name, &tags).await;
    assert_reserved("CreateLoadBalancer with a reserved key", &refused, "aws:owner");
    let read = load_balancers_named(&router, lb_name).await;
    assert_eq!(
        (read.status, read.error_code().as_str()),
        (400, "LoadBalancerNotFound"),
        "case CreateLoadBalancer with a reserved key: expected the name to resolve to nothing, got {} body {}",
        read.status,
        read.body
    );
    let stated = unescaped(&message(&read));
    let expected = format!("Load balancers '[{lb_name}]' not found");
    assert_eq!(
        stated, expected,
        "case CreateLoadBalancer with a reserved key: expected the message {expected:?}, got {stated:?}"
    );

    // CreateTargetGroup: the same reading, under its own modelled refusal.
    let tg_name = "rsv-create-tg";
    let refused = create_target_group(&router, tg_name, &tags).await;
    assert_reserved("CreateTargetGroup with a reserved key", &refused, "aws:owner");
    let read = target_groups_named(&router, tg_name).await;
    assert_eq!(
        (read.status, read.error_code().as_str()),
        (400, "TargetGroupNotFound"),
        "case CreateTargetGroup with a reserved key: expected the name to resolve to nothing, got {} body {}",
        read.status,
        read.body
    );

    // The names stayed free, so the same creates without the reserved key are served and the
    // resources carry exactly the tags the request named.
    let lb = created(
        "CreateLoadBalancer after the refusal",
        &create_load_balancer(&router, lb_name, &legitimate).await,
        "LoadBalancerArn",
    );
    let tg = created(
        "CreateTargetGroup after the refusal",
        &create_target_group(&router, tg_name, &legitimate).await,
        "TargetGroupArn",
    );
    for (case, arn) in [("the load balancer", &lb), ("the target group", &tg)] {
        assert_eq!(
            stored(&router, arn).await,
            sorted(&legitimate),
            "case {case}: expected the create's own tags to be stored"
        );
    }

    // CreateListener: refused, and the load balancer carries no listener for it.
    let refused = create_listener(&router, &lb, &tg, 80, &tags).await;
    assert_reserved("CreateListener with a reserved key", &refused, "aws:owner");
    assert_eq!(
        listener_count(&router, "CreateListener with a reserved key", &lb).await,
        0,
        "case CreateListener with a reserved key: expected no listener to be created"
    );

    // CreateRule: refused, and the listener carries only the default rule its create made.
    let listener = created(
        "CreateListener after the refusal",
        &create_listener(&router, &lb, &tg, 80, &legitimate).await,
        "ListenerArn",
    );
    let before = rule_count(&router, "the listener's own rules", &listener).await;
    let refused = create_rule(&router, &listener, 10, &tg, "rsv.example.com", &tags).await;
    assert_reserved("CreateRule with a reserved key", &refused, "aws:owner");
    assert_eq!(
        rule_count(&router, "CreateRule with a reserved key", &listener).await,
        before,
        "case CreateRule with a reserved key: expected no rule to be created"
    );
}

// ---------------------------------------------------------------------------
// How many tags one call may name for one resource.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_create_naming_more_tags_than_a_resource_carries_is_refused_and_mints_nothing() {
    let (router, _engine) = emulator();

    // Elastic Load Balancing publishes a maximum number of tags per resource, which the
    // service crate states once as `state::TAGS_PER_RESOURCE`: a list reaching it is stored,
    // and one past it can never be.
    let at_limit = distinct_tags(TAGS_PER_RESOURCE);
    let past_limit = distinct_tags(TAGS_PER_RESOURCE + 1);

    // CreateLoadBalancer at the bound: served, with every tag stored.
    let lb = created(
        "CreateLoadBalancer at the tag limit",
        &create_load_balancer(&router, "tagc-lb-at", &at_limit).await,
        "LoadBalancerArn",
    );
    assert_eq!(
        stored(&router, &lb).await,
        sorted(&at_limit),
        "case CreateLoadBalancer at the tag limit: expected every tag to be stored"
    );

    // And one past it: refused, with the load balancer never created — so the read that
    // selects it by name resolves nothing.
    let over_name = "tagc-lb-over";
    let refused = create_load_balancer(&router, over_name, &past_limit).await;
    assert_too_many_tags("CreateLoadBalancer past the tag limit", &refused);
    let read = load_balancers_named(&router, over_name).await;
    assert_eq!(
        (read.status, read.error_code().as_str()),
        (400, "LoadBalancerNotFound"),
        "case CreateLoadBalancer past the tag limit: expected the name to resolve to nothing, got {} body {}",
        read.status,
        read.body
    );
    let stated = unescaped(&message(&read));
    let expected = format!("Load balancers '[{over_name}]' not found");
    assert_eq!(
        stated, expected,
        "case CreateLoadBalancer past the tag limit: expected the message {expected:?}, got {stated:?}"
    );

    // The name stayed free: the same create inside the bound is served.
    let reused = created(
        "CreateLoadBalancer after the refusal",
        &create_load_balancer(&router, over_name, &at_limit).await,
        "LoadBalancerArn",
    );

    // CreateTargetGroup: refused past the bound, and the name resolves to nothing.
    let tg_name = "tagc-tg-over";
    let refused = create_target_group(&router, tg_name, &past_limit).await;
    assert_too_many_tags("CreateTargetGroup past the tag limit", &refused);
    let read = target_groups_named(&router, tg_name).await;
    assert_eq!(
        (read.status, read.error_code().as_str()),
        (400, "TargetGroupNotFound"),
        "case CreateTargetGroup past the tag limit: expected the name to resolve to nothing, got {} body {}",
        read.status,
        read.body
    );

    let tg = created(
        "CreateTargetGroup at the tag limit",
        &create_target_group(&router, tg_name, &at_limit).await,
        "TargetGroupArn",
    );

    // CreateListener and CreateRule: the same bound, each leaving the resource it would have
    // been created on untouched.
    let refused = create_listener(&router, &reused, &tg, 80, &past_limit).await;
    assert_too_many_tags("CreateListener past the tag limit", &refused);
    assert_eq!(
        listener_count(&router, "CreateListener past the tag limit", &reused).await,
        0,
        "case CreateListener past the tag limit: expected no listener to be created"
    );

    let listener = created(
        "CreateListener at the tag limit",
        &create_listener(&router, &reused, &tg, 80, &at_limit).await,
        "ListenerArn",
    );
    let before = rule_count(&router, "the listener's own rules", &listener).await;
    let refused = create_rule(&router, &listener, 10, &tg, "tagc.example.com", &past_limit).await;
    assert_too_many_tags("CreateRule past the tag limit", &refused);
    assert_eq!(
        rule_count(&router, "CreateRule past the tag limit", &listener).await,
        before,
        "case CreateRule past the tag limit: expected no rule to be created"
    );

    // And each resource created at the bound carries exactly the tags its create named.
    for (case, arn) in [
        ("the load balancer", &reused),
        ("the target group", &tg),
        ("the listener", &listener),
    ] {
        assert_eq!(
            stored(&router, arn).await,
            sorted(&at_limit),
            "case {case} at the tag limit: expected every tag to be stored"
        );
    }
}
