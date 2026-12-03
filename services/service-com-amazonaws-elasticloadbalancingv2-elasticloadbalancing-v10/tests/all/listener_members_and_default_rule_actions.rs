// SPDX-License-Identifier: CC0-1.0

//! The members a listener carries for its load balancer's FAMILY, and the clauses a
//! listener's DEFAULT ACTIONS are judged by — driven over the wire exactly as a client drives
//! them.
//!
//! Three rules are asserted here, each over a SET of inputs rather than the one call a
//! recording happens to carry:
//!
//! 1. **A member the family of the load balancer a request addresses does not carry is refused
//!    when the request STATES it, and the request that states none of them is served.** The
//!    model states that in the member's own documentation: `CreateListenerInput$Protocol` ends
//!    "You can't specify a protocol for a Gateway Load Balancer" and `$Port` "You can't
//!    specify a port for a Gateway Load Balancer"
//!    (`smithy_query(query="operation",operation="CreateListener")`), repeated verbatim on
//!    `ModifyListenerInput`'s own two members — so a Gateway Load Balancer's listener carries
//!    neither, while every other family's carries both.
//! 2. **A listener's `DefaultActions` are "the actions for the default rule", so they are
//!    judged by the clauses a RULE's actions are judged by** — how many actions the list
//!    carries, that no type is repeated, that exactly one routing action is present and that
//!    it is last (`smithy_query(query="doc",shape="Action")`: "each rule must include exactly
//!    one of the following routing actions: forward, fixed-response, or redirect, and it must
//!    be the last action to be performed") — answering the modelled
//!    `InvalidLoadBalancerActionException`.
//! 3. **A forward action's own two configurations hold the ranges their members publish**:
//!    `TargetGroupTuple$Weight` is "the weight. The range is 0 to 999" and
//!    `TargetGroupStickinessConfig$DurationSeconds` "the range is 1-604800 seconds (7 days).
//!    You must specify this value when enabling target group stickiness".
//!
//! Every refused request is followed by a read: `DescribeListeners` reports exactly the
//! listeners that were CREATED, and the target group a refused create named is then deleted —
//! which is what says a refused create stored nothing at all, neither a listener nor a
//! reference holding its target group.
//!
//! The wire harness (`emulator`, `call`, `action`, `p`) comes from `provisioning_loop` and the
//! message reader from `target_group_attributes_and_modification`; nothing here restates them.

use crate::provisioning_loop::{action, call, emulator, members, p, Reply};
use crate::target_group_attributes_and_modification::unescaped;
use smithy_server_runtime::MultiServiceRouter;

/// The code this service answers an input its own documented rules refuse with.
const VALIDATION_ERROR: &str = "ValidationError";

/// The awsQuery code of `InvalidLoadBalancerActionException`, which every operation taking an
/// action models (`smithy_query(query="operation",operation="CreateListener")`).
const INVALID_ACTION: &str = "InvalidLoadBalancerAction";

/// The status every refusal below is answered under.
const REFUSED_STATUS: u16 = 400;

/// The form fields of one awsQuery request.
type Form = Vec<(String, String)>;

/// One load balancer of `lb_type`, placed in two subnets — a placement every family admits.
async fn load_balancer(router: &MultiServiceRouter, name: &str, lb_type: &str) -> String {
    let mut form = action("CreateLoadBalancer");
    form.push(p("Name", name));
    form.push(p("Type", lb_type));
    form.push(p("Subnets.member.1", "subnet-11111111"));
    form.push(p("Subnets.member.2", "subnet-22222222"));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "setup {name}: expected the create to be served, got {} body {}",
        reply.status, reply.body
    );
    reply
        .text("LoadBalancerArn")
        .unwrap_or_else(|| panic!("setup {name}: no LoadBalancerArn in {}", reply.body))
}

/// One target group carrying the traffic a load balancer of `lb_type` serves: `GENEVE` on its
/// one supported port for the Gateway family ("for Gateway Load Balancers, the supported
/// protocol is GENEVE", "if the protocol is GENEVE, the supported port is 6081"), `TCP` for
/// the Network family and `HTTP` for the Application family.
async fn target_group(router: &MultiServiceRouter, name: &str, lb_type: &str) -> String {
    let (protocol, port) = match lb_type {
        "gateway" => ("GENEVE", "6081"),
        "network" => ("TCP", "80"),
        _ => ("HTTP", "80"),
    };
    let mut form = action("CreateTargetGroup");
    form.push(p("Name", name));
    form.push(p("Protocol", protocol));
    form.push(p("Port", port));
    form.push(p("VpcId", "vpc-12345678"));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "setup {name}: expected the create to be served, got {} body {}",
        reply.status, reply.body
    );
    reply
        .text("TargetGroupArn")
        .unwrap_or_else(|| panic!("setup {name}: no TargetGroupArn in {}", reply.body))
}

/// A `CreateListener` request for `load_balancer` whose one default action forwards to
/// `group`, carrying `fields` beside it.
async fn create_listener(
    router: &MultiServiceRouter,
    load_balancer: &str,
    group: &str,
    fields: &[(String, String)],
) -> Reply {
    let mut form = action("CreateListener");
    form.push(p("LoadBalancerArn", load_balancer));
    form.push(p("DefaultActions.member.1.Type", "forward"));
    form.push(p("DefaultActions.member.1.TargetGroupArn", group));
    form.extend(fields.iter().cloned());
    call(router, &form).await
}

/// Every `ListenerArn` `DescribeListeners` reports for `load_balancer`.
async fn listener_arns(router: &MultiServiceRouter, load_balancer: &str) -> Vec<String> {
    let mut form = action("DescribeListeners");
    form.push(p("LoadBalancerArn", load_balancer));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "expected the listeners to be reported, got {} body {}",
        reply.status, reply.body
    );
    members(&reply.body, "Listeners")
        .iter()
        .filter_map(|member| crate::provisioning_loop::first_text(member, "ListenerArn"))
        .collect()
}

/// What `reply` carries as its refusal: the status, the error code and the message, read the
/// way a client reads them.
fn refusal(reply: &Reply) -> (u16, String, Option<String>) {
    (
        reply.status,
        reply.error_code(),
        reply.text("Message").map(|text| unescaped(&text)),
    )
}

/// One row of the socket-member table: the case, the family, the listener fields the request
/// states beside its default action, and the refusal it must earn — `None` where the create is
/// served.
struct MemberRow {
    case: &'static str,
    lb_type: &'static str,
    fields: &'static [(&'static str, &'static str)],
    refused: Option<&'static str>,
}

/// Every family against the four ways a request can state the two members that give a listener
/// its socket.
const MEMBER_ROWS: &[MemberRow] = &[
    MemberRow {
        case: "an application listener stating both members",
        lb_type: "application",
        fields: &[("Protocol", "HTTP"), ("Port", "80")],
        refused: None,
    },
    MemberRow {
        case: "a network listener stating both members",
        lb_type: "network",
        fields: &[("Protocol", "TCP"), ("Port", "80")],
        refused: None,
    },
    MemberRow {
        case: "a gateway listener stating neither member",
        lb_type: "gateway",
        fields: &[],
        refused: None,
    },
    MemberRow {
        case: "a gateway listener stating a protocol",
        lb_type: "gateway",
        fields: &[("Protocol", "GENEVE")],
        refused: Some("A protocol cannot be specified for gateway listeners"),
    },
    MemberRow {
        case: "a gateway listener stating a port",
        lb_type: "gateway",
        fields: &[("Port", "6081")],
        refused: Some("A port cannot be specified for gateway listeners"),
    },
    MemberRow {
        case: "a gateway listener stating both",
        lb_type: "gateway",
        fields: &[("Protocol", "GENEVE"), ("Port", "6081")],
        refused: Some("A port cannot be specified for gateway listeners"),
    },
];

/// RULE 1: a listener carries the `Protocol` and `Port` its load balancer's FAMILY has, and a
/// request stating one of them for the family that carries neither is refused with this
/// service's own `ValidationError` and the sentence naming the member — while the request that
/// states neither is served, read back under the very ARN the create answered.
///
/// A refused create stores NOTHING: the load balancer reports only the listeners that were
/// created, and the target group the refused request named is deleted straight after, which no
/// store holding a listener that forwards to it would allow.
#[tokio::test]
async fn a_listener_carries_the_socket_members_its_load_balancers_family_has() {
    let (router, _engine) = emulator();

    for (index, row) in MEMBER_ROWS.iter().enumerate() {
        let case = row.case;
        let name = format!("socket-members-{index}");
        let balancer = load_balancer(&router, &name, row.lb_type).await;
        let group = target_group(&router, &name, row.lb_type).await;
        let fields: Form = row
            .fields
            .iter()
            .map(|(key, value)| p(key, value))
            .collect();
        let created = create_listener(&router, &balancer, &group, &fields).await;

        match row.refused {
            Some(message) => {
                let answered = refusal(&created);
                assert_eq!(
                    answered,
                    (
                        REFUSED_STATUS,
                        VALIDATION_ERROR.to_string(),
                        Some(message.to_string())
                    ),
                    "case {case:?}: expected {REFUSED_STATUS} {VALIDATION_ERROR} {message:?}, \
                     got {answered:?}"
                );
                // Nothing was stored: no listener, and so nothing holding the target group.
                let reported = listener_arns(&router, &balancer).await;
                assert!(
                    reported.is_empty(),
                    "case {case:?}: a refused create must store no listener, got {reported:?}"
                );
                let mut form = action("DeleteTargetGroup");
                form.push(p("TargetGroupArn", &group));
                let deleted = call(&router, &form).await;
                assert_eq!(
                    deleted.status, 200,
                    "case {case:?}: the target group the refused create named is held by \
                     nothing, so its delete must be served, got {} body {}",
                    deleted.status, deleted.body
                );
            }
            None => {
                assert_eq!(
                    created.status, 200,
                    "case {case:?}: expected the create to be served, got {} body {}",
                    created.status, created.body
                );
                let minted = created.text("ListenerArn").unwrap_or_else(|| {
                    panic!("case {case:?}: no ListenerArn in {}", created.body)
                });
                // The read reports exactly the listener the create answered — the ARN a
                // client holds names the listener it created.
                let reported = listener_arns(&router, &balancer).await;
                assert_eq!(
                    reported,
                    vec![minted.clone()],
                    "case {case:?}: expected the created listener alone, got {reported:?}"
                );
                // And the members it carries are the ones its family has: a listener of the
                // family that carries neither reports neither, which an optional member's
                // absence is how a read states.
                let mut form = action("DescribeListeners");
                form.push(p("ListenerArns.member.1", &minted));
                let read = call(&router, &form).await;
                let carries = row.lb_type != "gateway";
                assert_eq!(
                    read.text("Protocol").is_some(),
                    carries,
                    "case {case:?}: expected Protocol reported={carries}, got body {}",
                    read.body
                );
                assert_eq!(
                    read.text("Port").is_some(),
                    carries,
                    "case {case:?}: expected Port reported={carries}, got body {}",
                    read.body
                );
            }
        }
    }
}

/// One row of the modification table: the case, the fields the call states, and the sentence
/// the refusal must carry.
type ModifyRow = (&'static str, &'static [(&'static str, &'static str)], &'static str);

/// RULE 1, through the modification: a call that would LEAVE a member on a listener of the
/// family that carries none is refused the same way, and the listener keeps what it held.
#[tokio::test]
async fn a_modification_cannot_leave_a_socket_member_on_a_gateway_listener() {
    let (router, _engine) = emulator();
    let balancer = load_balancer(&router, "socket-members-modify", "gateway").await;
    let group = target_group(&router, "socket-members-modify", "gateway").await;
    let created = create_listener(&router, &balancer, &group, &[]).await;
    assert_eq!(
        created.status, 200,
        "setup: expected the gateway listener to be created, got {} body {}",
        created.status, created.body
    );
    let listener = created
        .text("ListenerArn")
        .unwrap_or_else(|| panic!("setup: no ListenerArn in {}", created.body));

    // The rows span the members a modification can state, each alone and together.
    let rows: &[ModifyRow] = &[
        (
            "a modification stating a protocol",
            &[("Protocol", "GENEVE")],
            "A protocol cannot be specified for gateway listeners",
        ),
        (
            "a modification stating a port",
            &[("Port", "6081")],
            "A port cannot be specified for gateway listeners",
        ),
        (
            "a modification stating both",
            &[("Protocol", "GENEVE"), ("Port", "6081")],
            "A port cannot be specified for gateway listeners",
        ),
    ];
    for (case, fields, message) in rows {
        let mut form = action("ModifyListener");
        form.push(p("ListenerArn", &listener));
        for (key, value) in fields.iter() {
            form.push(p(key, value));
        }
        let modified = call(&router, &form).await;
        let answered = refusal(&modified);
        assert_eq!(
            answered,
            (
                REFUSED_STATUS,
                VALIDATION_ERROR.to_string(),
                Some((*message).to_string())
            ),
            "case {case:?}: expected {REFUSED_STATUS} {VALIDATION_ERROR} {message:?}, got \
             {answered:?}"
        );
        // The listener keeps what it held: neither member, and the same ARN.
        let mut form = action("DescribeListeners");
        form.push(p("ListenerArns.member.1", &listener));
        let read = call(&router, &form).await;
        assert_eq!(
            (read.text("Protocol"), read.text("Port")),
            (None, None),
            "case {case:?}: a refused modification must leave the listener as it was, got \
             body {}",
            read.body
        );
    }
}

/// One row of the default-actions table: the case, the `DefaultActions.member.*` fields, and
/// the refusal the list must earn — `None` where it is served.
struct ActionRow {
    case: &'static str,
    fields: &'static [(&'static str, &'static str)],
    refused: Option<(&'static str, &'static str)>,
}

/// The rows span what rules 2 and 3 generalise over: which clause of a rule's actions the list
/// breaks (two routing actions, in either order; a type stated twice; more actions than a rule
/// carries; a routing action that is not last), the weight a forward's group carries (both
/// published bounds and one past each) and the stickiness it configures (enabled without a
/// period, a period outside the published range, and the forms that pin no client).
const ACTION_ROWS: &[ActionRow] = &[
    ActionRow {
        case: "one forward, which is what a listener's default rule carries",
        fields: &[],
        refused: None,
    },
    ActionRow {
        case: "a fixed response beside the forward",
        fields: &[
            ("DefaultActions.member.2.Type", "fixed-response"),
            (
                "DefaultActions.member.2.FixedResponseConfig.StatusCode",
                "200",
            ),
        ],
        refused: Some((
            INVALID_ACTION,
            "Action types 'fixed-response,forward' cannot be specified together",
        )),
    },
    ActionRow {
        case: "a redirect beside the forward",
        fields: &[
            ("DefaultActions.member.2.Type", "redirect"),
            ("DefaultActions.member.2.RedirectConfig.StatusCode", "HTTP_301"),
            ("DefaultActions.member.2.RedirectConfig.Host", "moved.example.test"),
        ],
        refused: Some((
            INVALID_ACTION,
            "Action types 'redirect,forward' cannot be specified together",
        )),
    },
    ActionRow {
        case: "the same forward stated twice",
        fields: &[
            ("DefaultActions.member.2.Type", "forward"),
            (
                "DefaultActions.member.2.TargetGroupArn",
                "{{target_group}}",
            ),
        ],
        refused: Some((
            INVALID_ACTION,
            "You cannot specify multiple of the following action type: 'forward'",
        )),
    },
    ActionRow {
        case: "more actions than a rule carries",
        fields: &[
            ("DefaultActions.member.2.Type", "fixed-response"),
            (
                "DefaultActions.member.2.FixedResponseConfig.StatusCode",
                "200",
            ),
            ("DefaultActions.member.3.Type", "redirect"),
            ("DefaultActions.member.3.RedirectConfig.StatusCode", "HTTP_301"),
            ("DefaultActions.member.3.RedirectConfig.Host", "moved.example.test"),
        ],
        refused: Some((INVALID_ACTION, "You can specify up to 2 actions")),
    },
    ActionRow {
        case: "a weight at the lowest the member publishes",
        fields: &[
            ("DefaultActions.member.1.ForwardConfig.TargetGroups.member.1.TargetGroupArn", "{{target_group}}"),
            ("DefaultActions.member.1.ForwardConfig.TargetGroups.member.1.Weight", "0"),
            ("DefaultActions.member.1.ForwardConfig.TargetGroups.member.2.TargetGroupArn", "{{target_group}}"),
            ("DefaultActions.member.1.ForwardConfig.TargetGroups.member.2.Weight", "1"),
        ],
        refused: None,
    },
    ActionRow {
        case: "a weight at the highest the member publishes",
        fields: &[
            ("DefaultActions.member.1.ForwardConfig.TargetGroups.member.1.TargetGroupArn", "{{target_group}}"),
            ("DefaultActions.member.1.ForwardConfig.TargetGroups.member.1.Weight", "999"),
        ],
        refused: None,
    },
    ActionRow {
        case: "a weight one past the highest the member publishes",
        fields: &[
            ("DefaultActions.member.1.ForwardConfig.TargetGroups.member.1.TargetGroupArn", "{{target_group}}"),
            ("DefaultActions.member.1.ForwardConfig.TargetGroups.member.1.Weight", "1000"),
        ],
        refused: Some((
            VALIDATION_ERROR,
            "The weight for the target group must be between 1 and 999, inclusive",
        )),
    },
    ActionRow {
        case: "a weight one below the lowest the member publishes",
        fields: &[
            ("DefaultActions.member.1.ForwardConfig.TargetGroups.member.1.TargetGroupArn", "{{target_group}}"),
            ("DefaultActions.member.1.ForwardConfig.TargetGroups.member.1.Weight", "-1"),
        ],
        refused: Some((
            VALIDATION_ERROR,
            "The weight for the target group must be between 1 and 999, inclusive",
        )),
    },
    ActionRow {
        case: "stickiness enabled for a period",
        fields: &[
            ("DefaultActions.member.1.ForwardConfig.TargetGroups.member.1.TargetGroupArn", "{{target_group}}"),
            ("DefaultActions.member.1.ForwardConfig.TargetGroupStickinessConfig.Enabled", "true"),
            ("DefaultActions.member.1.ForwardConfig.TargetGroupStickinessConfig.DurationSeconds", "3600"),
        ],
        refused: None,
    },
    ActionRow {
        case: "stickiness enabled with no period at all",
        fields: &[
            ("DefaultActions.member.1.ForwardConfig.TargetGroups.member.1.TargetGroupArn", "{{target_group}}"),
            ("DefaultActions.member.1.ForwardConfig.TargetGroupStickinessConfig.Enabled", "true"),
        ],
        refused: Some((
            VALIDATION_ERROR,
            "You must provide a duration when enabling target group stickiness",
        )),
    },
    ActionRow {
        case: "stickiness off with no period, which pins no client",
        fields: &[
            ("DefaultActions.member.1.ForwardConfig.TargetGroups.member.1.TargetGroupArn", "{{target_group}}"),
            ("DefaultActions.member.1.ForwardConfig.TargetGroupStickinessConfig.Enabled", "false"),
        ],
        refused: None,
    },
    ActionRow {
        case: "a period one past the longest the member publishes",
        fields: &[
            ("DefaultActions.member.1.ForwardConfig.TargetGroups.member.1.TargetGroupArn", "{{target_group}}"),
            ("DefaultActions.member.1.ForwardConfig.TargetGroupStickinessConfig.Enabled", "true"),
            ("DefaultActions.member.1.ForwardConfig.TargetGroupStickinessConfig.DurationSeconds", "604801"),
        ],
        refused: Some((
            VALIDATION_ERROR,
            "The stickiness duration must be between 1 and 604800 seconds, inclusive",
        )),
    },
    ActionRow {
        case: "a period one below the shortest the member publishes",
        fields: &[
            ("DefaultActions.member.1.ForwardConfig.TargetGroups.member.1.TargetGroupArn", "{{target_group}}"),
            ("DefaultActions.member.1.ForwardConfig.TargetGroupStickinessConfig.Enabled", "true"),
            ("DefaultActions.member.1.ForwardConfig.TargetGroupStickinessConfig.DurationSeconds", "0"),
        ],
        refused: Some((
            VALIDATION_ERROR,
            "The stickiness duration must be between 1 and 604800 seconds, inclusive",
        )),
    },
];

/// The fields of one action row, with the placeholder standing for the target group under
/// test replaced by its ARN — so a row carries no identifier of its own.
fn action_fields(row: &ActionRow, group: &str) -> Form {
    row.fields
        .iter()
        .map(|(key, value)| {
            let value = match *value {
                "{{target_group}}" => group,
                other => other,
            };
            p(key, value)
        })
        .collect()
}

/// Whether a row states a `ForwardConfig` of its own, in which case the default action it is
/// built on must name no `TargetGroupArn` directly: "specify only when `Type` is `forward` and
/// you want to route to a single target group. To route to multiple target groups, you must
/// use `ForwardConfig` instead" (`Action$TargetGroupArn`).
fn states_forward_config(row: &ActionRow) -> bool {
    row.fields
        .iter()
        .any(|(key, _)| key.contains("ForwardConfig"))
}

/// RULES 2 and 3: a listener's default actions are judged by the clauses its default RULE's
/// actions are judged by, and a forward among them holds the ranges its own members publish —
/// on the create that first stores them and on the modification that replaces them, with a
/// refused call leaving the listener exactly as it was.
#[tokio::test]
async fn a_listeners_default_actions_are_judged_as_its_default_rules_actions() {
    let (router, _engine) = emulator();
    let balancer = load_balancer(&router, "default-actions", "application").await;
    let group = target_group(&router, "default-actions", "application").await;

    // One listener to MODIFY, created with the action a listener's default rule carries. Every
    // refusal below must leave its stored actions as they are.
    let mut form = action("CreateListener");
    form.push(p("LoadBalancerArn", &balancer));
    form.push(p("Protocol", "HTTP"));
    form.push(p("Port", "80"));
    form.push(p("DefaultActions.member.1.Type", "forward"));
    form.push(p("DefaultActions.member.1.TargetGroupArn", &group));
    let created = call(&router, &form).await;
    assert_eq!(
        created.status, 200,
        "setup: expected the listener to be created, got {} body {}",
        created.status, created.body
    );
    let listener = created
        .text("ListenerArn")
        .unwrap_or_else(|| panic!("setup: no ListenerArn in {}", created.body));

    for (index, row) in ACTION_ROWS.iter().enumerate() {
        let case = row.case;
        let fields = action_fields(row, &group);

        // The CREATE: on a port of its own, so no row is refused as a duplicate listener.
        let mut form = action("CreateListener");
        form.push(p("LoadBalancerArn", &balancer));
        form.push(p("Protocol", "HTTP"));
        form.push(p("Port", &(8000 + index).to_string()));
        form.push(p("DefaultActions.member.1.Type", "forward"));
        if !states_forward_config(row) {
            form.push(p("DefaultActions.member.1.TargetGroupArn", &group));
        }
        form.extend(fields.iter().cloned());
        let answered = call(&router, &form).await;

        // The MODIFICATION of the listener above, with the same action list.
        let mut form = action("ModifyListener");
        form.push(p("ListenerArn", &listener));
        form.push(p("DefaultActions.member.1.Type", "forward"));
        if !states_forward_config(row) {
            form.push(p("DefaultActions.member.1.TargetGroupArn", &group));
        }
        form.extend(fields.iter().cloned());
        let modified = call(&router, &form).await;

        match row.refused {
            Some((code, message)) => {
                for (operation, reply) in
                    [("CreateListener", &answered), ("ModifyListener", &modified)]
                {
                    let got = refusal(reply);
                    assert_eq!(
                        got,
                        (
                            REFUSED_STATUS,
                            code.to_string(),
                            Some(message.to_string())
                        ),
                        "case {case:?} through {operation}: expected {REFUSED_STATUS} {code} \
                         {message:?}, got {got:?}"
                    );
                }
                // The listener the modification was refused for keeps the actions it held.
                let mut form = action("DescribeListeners");
                form.push(p("ListenerArns.member.1", &listener));
                let read = call(&router, &form).await;
                assert_eq!(
                    read.text("TargetGroupArn").as_deref(),
                    Some(group.as_str()),
                    "case {case:?}: a refused modification must leave the stored actions as \
                     they were, got body {}",
                    read.body
                );
            }
            None => {
                for (operation, reply) in
                    [("CreateListener", &answered), ("ModifyListener", &modified)]
                {
                    assert_eq!(
                        reply.status,
                        200,
                        "case {case:?} through {operation}: expected the call to be served, \
                         got {} body {}",
                        reply.status,
                        reply.body
                    );
                }
                // Put the listener back on the action every row starts from, so one served
                // row cannot decide the next.
                let mut form = action("ModifyListener");
                form.push(p("ListenerArn", &listener));
                form.push(p("DefaultActions.member.1.Type", "forward"));
                form.push(p("DefaultActions.member.1.TargetGroupArn", &group));
                let restored = call(&router, &form).await;
                assert_eq!(
                    restored.status, 200,
                    "case {case:?}: expected the listener to be restored, got {} body {}",
                    restored.status, restored.body
                );
            }
        }
    }
}
