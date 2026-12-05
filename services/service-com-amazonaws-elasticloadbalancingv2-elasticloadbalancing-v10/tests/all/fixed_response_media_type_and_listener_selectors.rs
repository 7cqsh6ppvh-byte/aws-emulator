// SPDX-License-Identifier: CC0-1.0

//! Two rules this endpoint holds over the REQUEST, driven over the wire exactly as a client
//! drives them, each asserted over a table of inputs rather than over one call:
//!
//! * a fixed-response action returns its custom response under one of the media types
//!   `FixedResponseActionConfig$ContentType` documents, and a request naming any other is
//!   refused with the modelled `InvalidLoadBalancerAction` before anything is stored —
//!   wherever such an action is SET: a listener's default actions and a rule's actions, on
//!   the create that first stores them and on the modification that replaces them;
//! * `DescribeListeners` selects by `ListenerArns` or by `LoadBalancerArn` and refuses a
//!   request that names neither, rather than answering a listing of every listener in state.
//!
//! Each refusal is followed by a READ, because the fact a refused request stores nothing is
//! only visible there: a load balancer whose only create was refused reports no listeners at
//! all, and a rule a modification was refused for still reports what it was created with.

use crate::listener_rules::{
    add_rule, create_listener, create_load_balancer, create_rule, fixed_response_configured,
    host_header, rules_of, Form, FIXED_RESPONSE_CONTENT_TYPES,
};
use crate::provisioning_loop::{
    action, call, create_http_target_group, emulator, first_text, members, p, Reply,
};
// The envelope's `<Message>` carries XML-escaped text (the serializer escapes `'` as
// `&apos;`), so a message is read back through the crate's one unescaper rather than a
// second copy of it.
use crate::target_group_attributes_and_modification::unescaped;
use smithy_server_runtime::MultiServiceRouter;

/// Every media type a fixed-response action may name: the crate's ONE test-side reading of
/// that member's documented catalogue ([`crate::listener_rules`], which quotes the member's
/// documentation), so this suite and its siblings cannot drift on it. `text/plain`, the value
/// the service defaults, is one of its entries.
const ADMITTED_CONTENT_TYPES: &[&str] = FIXED_RESPONSE_CONTENT_TYPES;

/// Media types outside that catalogue, spanning what the rule generalises over: image types
/// (the class the issue cited is one row of), a binary type, a structured type the catalogue
/// does not carry, an admitted type in another case, an admitted type carrying a parameter,
/// and a value of no media-type form at all.
const REFUSED_CONTENT_TYPES: &[(&str, &str)] = &[
    ("a raster image type", "image/png"),
    ("a vector image type", "image/svg+xml"),
    ("a binary type", "application/octet-stream"),
    ("a structured type outside the catalogue", "application/xml"),
    ("an admitted type in another case", "TEXT/HTML"),
    ("an admitted type with a parameter", "text/html; charset=utf-8"),
    ("a value of no media type form", "html"),
];

/// The awsQuery error code of `InvalidLoadBalancerActionException`
/// (`smithy_query(query="operation",operation="CreateListener")`: `InvalidLoadBalancerAction`,
/// HTTP 400).
const INVALID_LOAD_BALANCER_ACTION: &str = "InvalidLoadBalancerAction";

/// The error code this service answers an input its own documented rules refuse with.
const VALIDATION_ERROR: &str = "ValidationError";

/// The refusal a content type outside the catalogue earns, as Elastic Load Balancing words
/// it: the fixed text and every admitted media type.
const CONTENT_TYPE_MESSAGE: &str = "The ContentType must be one of:'text/html', \
     'application/json', 'application/javascript', 'text/css', 'text/plain'.";

/// The refusal a listener read naming neither selector earns, as Elastic Load Balancing
/// words it.
const SELECTOR_MESSAGE: &str = "You must specify either listener ARNs or a load balancer ARN";

/// A fixed-response action naming `content_type`, under the member prefix `member` — so one
/// builder serves a rule's `Actions` and a listener's `DefaultActions`.
///
/// The wire spelling itself comes from the crate's ONE fixed-response builder
/// ([`crate::listener_rules::fixed_response_configured`], which spells a rule's `Actions`), so
/// this suite cannot drift from it: only the member prefix is rewritten, exactly as the
/// sibling suite that drives a listener's default actions does.
fn fixed_response_under(member: &str, content_type: Option<&str>) -> Form {
    fixed_response_configured("200", content_type, Some("x"))
        .into_iter()
        .map(|(key, value)| (key.replace("Actions.", &format!("{member}.")), value))
        .collect()
}

/// Assert one reply is the refusal a content type outside the catalogue earns: the modelled
/// code, its status and the message the service words it with.
fn assert_content_type_refusal(case: &str, where_from: &str, reply: &Reply) {
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (400, INVALID_LOAD_BALANCER_ACTION),
        "case {case:?}: expected {where_from} to answer 400 {INVALID_LOAD_BALANCER_ACTION}, got \
         {} {}",
        reply.status,
        reply.body
    );
    assert_eq!(
        reply.text("Type").as_deref(),
        Some("Sender"),
        "case {case:?}: {where_from} must answer a sender error, got {}",
        reply.body
    );
    assert_eq!(
        reply.text("Message").map(|text| unescaped(&text)).as_deref(),
        Some(CONTENT_TYPE_MESSAGE),
        "case {case:?}: {where_from} must state the catalogue, got {}",
        reply.body
    );
}

/// Every `ContentType` one `DescribeListeners` answer reports, in the order it reported them.
fn reported_content_types(body: &str) -> Vec<String> {
    members(body, "Listeners")
        .iter()
        .filter_map(|listener| first_text(listener, "ContentType"))
        .collect()
}

/// What `DescribeListeners` reports for one load balancer.
async fn listeners_of(router: &MultiServiceRouter, case: &str, load_balancer: &str) -> Reply {
    let mut form = action("DescribeListeners");
    form.push(p("LoadBalancerArn", load_balancer));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected 200 from DescribeListeners, got {} {}",
        reply.status, reply.body
    );
    reply
}

/// `CreateListener` stores a fixed-response default action for every media type the member
/// documents, and refuses every other one — leaving a load balancer whose only create was
/// refused with no listener at all.
#[tokio::test]
async fn a_listener_default_fixed_response_names_an_admitted_media_type() {
    let (router, _engine) = emulator();
    let admitted_lb = create_load_balancer(&router, "ct-admitted-lb").await;
    let refused_lb = create_load_balancer(&router, "ct-refused-lb").await;

    // One listener per admitted media type, each on its own port, read back where a client
    // reads it.
    for (index, content_type) in ADMITTED_CONTENT_TYPES.iter().enumerate() {
        let port = 80 + index as i32;
        let mut form = action("CreateListener");
        form.push(p("LoadBalancerArn", &admitted_lb));
        form.push(p("Protocol", "HTTP"));
        form.push(p("Port", &port.to_string()));
        form.extend(fixed_response_under("DefaultActions", Some(content_type)));
        let reply = call(&router, &form).await;
        assert_eq!(
            reply.status, 200,
            "case {content_type:?}: expected 200 from CreateListener, got {} {}",
            reply.status, reply.body
        );
        let listener = reply
            .text("ListenerArn")
            .unwrap_or_else(|| panic!("case {content_type:?}: no ListenerArn in {}", reply.body));

        let mut read = action("DescribeListeners");
        read.push(p("ListenerArns.member.1", &listener));
        let described = call(&router, &read).await;
        assert_eq!(
            reported_content_types(&described.body),
            vec![content_type.to_string()],
            "case {content_type:?}: DescribeListeners must report the stored content type, got {}",
            described.body
        );
    }
    assert_eq!(
        members(
            &listeners_of(&router, "every admitted media type", &admitted_lb)
                .await
                .body,
            "Listeners"
        )
        .len(),
        ADMITTED_CONTENT_TYPES.len(),
        "case \"every admitted media type\": the load balancer holds one listener per admitted \
         media type"
    );

    // And one refused create per media type outside the catalogue, each followed by the read
    // that shows it stored nothing.
    for (index, (case, content_type)) in REFUSED_CONTENT_TYPES.iter().enumerate() {
        let port = 8080 + index as i32;
        let mut form = action("CreateListener");
        form.push(p("LoadBalancerArn", &refused_lb));
        form.push(p("Protocol", "HTTP"));
        form.push(p("Port", &port.to_string()));
        form.extend(fixed_response_under("DefaultActions", Some(content_type)));
        let reply = call(&router, &form).await;
        assert_content_type_refusal(case, "CreateListener", &reply);

        let described = listeners_of(&router, case, &refused_lb).await;
        assert!(
            members(&described.body, "Listeners").is_empty(),
            "case {case:?}: a refused create must leave the load balancer with no listener, got {}",
            described.body
        );
        assert!(
            !described.body.contains(content_type),
            "case {case:?}: the refused content type must not be stored, got {}",
            described.body
        );
    }
}

/// `CreateRule` holds the same catalogue on a rule's own actions, and a refused create leaves
/// the listener with exactly the rules it already had.
#[tokio::test]
async fn a_rule_fixed_response_names_an_admitted_media_type() {
    let (router, _engine) = emulator();
    let target_group = create_http_target_group(&router, "ct-rule-tg").await;
    let lb = create_load_balancer(&router, "ct-rule-lb").await;
    let listener = create_listener(&router, &lb, &target_group, 80).await;

    for (index, content_type) in ADMITTED_CONTENT_TYPES.iter().enumerate() {
        let priority = 100 + index as i32;
        let mut fields = host_header(&format!("admitted-{index}.example.com"));
        fields.extend(fixed_response_under("Actions", Some(content_type)));
        let arn = add_rule(&router, content_type, &listener, priority, &fields).await;

        let mut read = action("DescribeRules");
        read.push(p("RuleArns.member.1", &arn));
        let described = call(&router, &read).await;
        let reported: Vec<String> = members(&described.body, "Rules")
            .iter()
            .filter_map(|rule| first_text(rule, "ContentType"))
            .collect();
        assert_eq!(
            reported,
            vec![content_type.to_string()],
            "case {content_type:?}: DescribeRules must report the stored content type, got {}",
            described.body
        );
    }

    // The rules the listener holds once every admitted row is in: the ones above plus the
    // default rule the listener minted with itself.
    let before = rules_of(&router, "before the refusals", &listener).await;
    assert_eq!(
        before.len(),
        ADMITTED_CONTENT_TYPES.len() + 1,
        "case \"before the refusals\": expected one rule per admitted media type plus the \
         default rule, got {before:?}"
    );

    for (index, (case, content_type)) in REFUSED_CONTENT_TYPES.iter().enumerate() {
        let mut fields = host_header(&format!("refused-{index}.example.com"));
        fields.extend(fixed_response_under("Actions", Some(content_type)));
        let reply = create_rule(&router, &listener, &(200 + index).to_string(), &fields).await;
        assert_content_type_refusal(case, "CreateRule", &reply);

        let after = rules_of(&router, case, &listener).await;
        assert_eq!(
            after, before,
            "case {case:?}: a refused create must leave the listener's rules unchanged"
        );
    }
}

/// A MODIFICATION holds the same catalogue, and a refused one leaves the stored action exactly
/// as it was: asserted on a listener's default actions and on a rule's actions alike.
#[tokio::test]
async fn a_modification_holds_the_fixed_response_media_type_catalogue() {
    let (router, _engine) = emulator();
    let lb = create_load_balancer(&router, "ct-modify-lb").await;

    // A listener created with an admitted content type, and a rule of it carrying another.
    let mut form = action("CreateListener");
    form.push(p("LoadBalancerArn", &lb));
    form.push(p("Protocol", "HTTP"));
    form.push(p("Port", "80"));
    form.extend(fixed_response_under("DefaultActions", Some("text/html")));
    let created = call(&router, &form).await;
    assert_eq!(
        created.status, 200,
        "setup the listener: expected 200, got {} {}",
        created.status, created.body
    );
    let listener = created
        .text("ListenerArn")
        .unwrap_or_else(|| panic!("setup the listener: no ListenerArn in {}", created.body));
    let mut fields = host_header("modify.example.com");
    fields.extend(fixed_response_under("Actions", Some("application/json")));
    let rule = add_rule(&router, "setup the rule", &listener, 10, &fields).await;

    for (case, content_type) in REFUSED_CONTENT_TYPES {
        let mut form = action("ModifyListener");
        form.push(p("ListenerArn", &listener));
        form.extend(fixed_response_under("DefaultActions", Some(content_type)));
        let reply = call(&router, &form).await;
        assert_content_type_refusal(case, "ModifyListener", &reply);

        let mut read = action("DescribeListeners");
        read.push(p("ListenerArns.member.1", &listener));
        let described = call(&router, &read).await;
        assert_eq!(
            reported_content_types(&described.body),
            vec!["text/html".to_string()],
            "case {case:?}: a refused modification must leave the listener's action unchanged, \
             got {}",
            described.body
        );

        let mut form = action("ModifyRule");
        form.push(p("RuleArn", &rule));
        form.extend(fixed_response_under("Actions", Some(content_type)));
        let reply = call(&router, &form).await;
        assert_content_type_refusal(case, "ModifyRule", &reply);

        let mut read = action("DescribeRules");
        read.push(p("RuleArns.member.1", &rule));
        let described = call(&router, &read).await;
        assert_eq!(
            first_text(&described.body, "ContentType").as_deref(),
            Some("application/json"),
            "case {case:?}: a refused modification must leave the rule's action unchanged, got {}",
            described.body
        );
    }

    // And a modification onto an ADMITTED media type is served, so the catalogue is what
    // decides and not the modification itself.
    for content_type in ADMITTED_CONTENT_TYPES {
        let mut form = action("ModifyListener");
        form.push(p("ListenerArn", &listener));
        form.extend(fixed_response_under("DefaultActions", Some(content_type)));
        let reply = call(&router, &form).await;
        assert_eq!(
            reply.status, 200,
            "case {content_type:?}: expected 200 from ModifyListener, got {} {}",
            reply.status, reply.body
        );
        let mut read = action("DescribeListeners");
        read.push(p("ListenerArns.member.1", &listener));
        let described = call(&router, &read).await;
        assert_eq!(
            reported_content_types(&described.body),
            vec![content_type.to_string()],
            "case {content_type:?}: the modification must leave the named content type, got {}",
            described.body
        );
    }
}

/// `DescribeListeners` reports a selection: a request naming one of its two selectors is
/// served, and one naming neither is refused rather than answered with everything in state.
#[tokio::test]
async fn describe_listeners_requires_one_of_its_two_selectors() {
    let (router, _engine) = emulator();
    let target_group = create_http_target_group(&router, "selector-tg").await;
    let first_lb = create_load_balancer(&router, "selector-lb-one").await;
    let second_lb = create_load_balancer(&router, "selector-lb-two").await;
    let first = create_listener(&router, &first_lb, &target_group, 80).await;
    let second_group = create_http_target_group(&router, "selector-tg-two").await;
    let second = create_listener(&router, &second_lb, &second_group, 80).await;

    // The rows that NAME a selector are served, and each answers only the listeners that
    // selector names.
    let served: Vec<(&str, Form, Vec<String>)> = vec![
        (
            "one listener ARN",
            vec![p("ListenerArns.member.1", &first)],
            vec![first.clone()],
        ),
        (
            "two listener ARNs",
            vec![
                p("ListenerArns.member.1", &first),
                p("ListenerArns.member.2", &second),
            ],
            vec![first.clone(), second.clone()],
        ),
        (
            "one load balancer ARN",
            vec![p("LoadBalancerArn", &second_lb)],
            vec![second.clone()],
        ),
        (
            "a load balancer ARN and a page size",
            vec![p("LoadBalancerArn", &first_lb), p("PageSize", "10")],
            vec![first.clone()],
        ),
    ];
    for (case, fields, expected) in &served {
        let mut form = action("DescribeListeners");
        form.extend(fields.iter().cloned());
        let reply = call(&router, &form).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected 200, got {} {}",
            reply.status, reply.body
        );
        let reported: Vec<String> = members(&reply.body, "Listeners")
            .iter()
            .filter_map(|listener| first_text(listener, "ListenerArn"))
            .collect();
        assert_eq!(
            reported, *expected,
            "case {case:?}: expected exactly the listeners the selector names, got {}",
            reply.body
        );
    }

    // And the rows that name NEITHER selector are refused, whatever else they carry: the
    // selection is what the operation reports, so there is nothing to report without one.
    let refused: Vec<(&str, Form)> = vec![
        ("no member at all", Vec::new()),
        ("a page size alone", vec![p("PageSize", "10")]),
        (
            "a page size and a marker alone",
            vec![p("PageSize", "10"), p("Marker", "whatever")],
        ),
    ];
    for (case, fields) in &refused {
        let mut form = action("DescribeListeners");
        form.extend(fields.iter().cloned());
        let reply = call(&router, &form).await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (400, VALIDATION_ERROR),
            "case {case:?}: expected 400 {VALIDATION_ERROR}, got {} {}",
            reply.status,
            reply.body
        );
        assert_eq!(
            reply.text("Type").as_deref(),
            Some("Sender"),
            "case {case:?}: the refusal is a sender error, got {}",
            reply.body
        );
        assert_eq!(
            reply.text("Message").map(|text| unescaped(&text)).as_deref(),
            Some(SELECTOR_MESSAGE),
            "case {case:?}: expected the wording the service refuses this with, got {}",
            reply.body
        );
        assert!(
            !reply.body.contains(&first) && !reply.body.contains(&second),
            "case {case:?}: a refused read must report no listener, got {}",
            reply.body
        );
    }

    // The listeners are still there to be read, so the refusal reported nothing rather than
    // consuming anything.
    for (listener, load_balancer) in [(&first, &first_lb), (&second, &second_lb)] {
        let described = listeners_of(&router, "after the refusals", load_balancer).await;
        let reported: Vec<String> = members(&described.body, "Listeners")
            .iter()
            .filter_map(|member| first_text(member, "ListenerArn"))
            .collect();
        assert_eq!(
            reported,
            vec![listener.clone()],
            "case \"after the refusals\": the load balancer still holds its listener, got {}",
            described.body
        );
    }
}
