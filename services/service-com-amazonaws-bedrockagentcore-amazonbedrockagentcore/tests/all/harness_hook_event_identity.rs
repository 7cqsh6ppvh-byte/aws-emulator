// SPDX-License-Identifier: CC0-1.0

//! WHICH HOOK a lifecycle-hook target is being asked about, driven end to end over the wire
//! across the three components one harness invocation spans: Lambda owns the hook functions
//! (`CreateFunction`), the AgentCore control plane owns the harness and the hooks registered
//! on it (`CreateHarness`), and this plane's `InvokeHarness` applies them.
//!
//! RULE under test: the event a `lambda` hook target is invoked with IDENTIFIES the
//! registration that is asking — the point of the agent loop the hook is registered against,
//! spelled as the `HarnessHookEventType` value of the `HarnessHook` union member it was
//! registered under (`beforeInvocation` is raised as `before_invocation`, `beforeToolCall` as
//! `before_tool_call`, and so on), beside the hook's own `name`, which every member of that
//! union carries as `@required` (source: the control plane's `smithy_query(query="shape",
//! shape="HarnessHook,HarnessHookEventType,HarnessHookName")`). The `reason` the target
//! answers with is then reported verbatim on the `hookEvent` the decision is carried by
//! (`HarnessHookEvent$reason`, `smithy_query(query="shape", shape="HarnessHookEvent")`).
//!
//! Why it is a rule rather than one point's spelling: one function commonly serves several
//! points, and branches on the event to tell them apart, so a hook that cannot say which
//! point or which registration is asking either allows everything or denies everything, and
//! every audit string it derives from its event is wrong.
//!
//! ONE function serves every row here, and it builds its reason out of its OWN event alone —
//! the point it names, the name it names and the conversation it carried, joined — so a
//! segment that comes back as Python's `None` is a member the event did not carry. The rows
//! span what the rule generalises over: every point this loop raises hooks at, two hooks of
//! ONE point registered under different names, hook names of other forms `HarnessHookName`
//! admits (including its published upper bound), and both decisions a target can state — the
//! deny that stops what it was asked about as much as the allow that lets it go ahead.

use serde_json::{json, Value};

use crate::harness_lambda_hooks::{
    conversation, create_function, create_harness, event_kinds, hook, hook_events, invoke_harness,
    lambda_target, registered_tool, router, stop_reasons, PROMPT, STOP_END_TURN,
    STOP_HOOK_STOPPED, STOP_TOOL_RESULT, STOP_TOOL_USE,
};

/// A hook name of the longest form the member admits: `HarnessHookName` is `@length(1..64)`
/// with `@pattern(^[a-zA-Z0-9_-]+$)`, so the rule is read on a name of the published upper
/// bound as well as on the short ones.
const LONGEST_HOOK_NAME: &str =
    "hook-64-chars-long_0123456789_0123456789_0123456789_0123456789ab";

/// A hook name carrying every other character class the member's pattern admits.
const MIXED_HOOK_NAME: &str = "Hook_9-Reader";

/// A hook function answering `decision`, whose reason is what its OWN event told it: the
/// point of the agent loop it was raised at, the name of the hook being asked, and the
/// conversation the invocation carried, joined. A segment that comes back as `None` is a
/// member the event did not carry.
fn identity_hook_source(decision: &str) -> String {
    format!(
        "def handler(event, context):\n\
         \x20   said = \"\"\n\
         \x20   held = (event.get(\"context\") or {{}}).get(\"messages\") or []\n\
         \x20   for message in held:\n\
         \x20       for block in message.get(\"content\") or []:\n\
         \x20           said = said + (block.get(\"text\") or \"\")\n\
         \x20   read = [str(event.get(\"event\")), str(event.get(\"name\")), said]\n\
         \x20   return {{\"decision\": \"{decision}\", \"reason\": \"|\".join(read)}}\n"
    )
}

/// The reason [`identity_hook_source`] builds when it is asked as the hook `name` registered
/// at `point`, over the conversation every invocation here carries.
fn identity_reason(point: &str, name: &str) -> String {
    format!("{point}|{name}|{PROMPT}")
}

/// One row: the case, the hooks the harness is created with, whether it registers a tool for
/// the turn to ask for, the decisions expected in stream order as `(name, point, decision)`,
/// and the stop reasons the invocation serves.
type Row = (
    &'static str,
    Value,
    bool,
    Vec<(&'static str, &'static str, &'static str)>,
    Vec<&'static str>,
);

/// THE RULE: whichever point a hook is registered against and whichever name it is registered
/// under, the event its target is handed names that point and that name — and the reason the
/// target built out of them is what the `hookEvent` reports.
#[tokio::test]
async fn the_event_a_hook_target_receives_names_the_hook_being_asked() {
    let router = router();
    let allowing = create_function(&router, "identity-allow", &identity_hook_source("allow")).await;
    let denying = create_function(&router, "identity-deny", &identity_hook_source("deny")).await;
    assert_eq!(
        LONGEST_HOOK_NAME.len(),
        64,
        "case \"the longest-name row\": expected the member's published upper bound, got {}",
        LONGEST_HOOK_NAME.len()
    );

    let rows: Vec<Row> = vec![
        (
            "one hook at each point of an invocation, one function serving both",
            json!([
                hook(
                    "beforeInvocation",
                    "screen_request",
                    lambda_target(&allowing, None)
                ),
                hook(
                    "afterInvocation",
                    "audit_response",
                    lambda_target(&allowing, None)
                ),
            ]),
            false,
            vec![
                ("screen_request", "before_invocation", "allow"),
                ("audit_response", "after_invocation", "allow"),
            ],
            vec![STOP_END_TURN],
        ),
        (
            "two hooks of ONE point, registered under different names",
            json!([
                hook(
                    "beforeInvocation",
                    "screen_request",
                    lambda_target(&allowing, None)
                ),
                hook(
                    "beforeInvocation",
                    "screen_again",
                    lambda_target(&allowing, None)
                ),
            ]),
            false,
            vec![
                ("screen_request", "before_invocation", "allow"),
                ("screen_again", "before_invocation", "allow"),
            ],
            vec![STOP_END_TURN],
        ),
        (
            "hook names of the other forms the member admits",
            json!([
                hook(
                    "beforeInvocation",
                    MIXED_HOOK_NAME,
                    lambda_target(&allowing, None)
                ),
                hook(
                    "afterInvocation",
                    LONGEST_HOOK_NAME,
                    lambda_target(&allowing, None)
                ),
            ]),
            false,
            vec![
                (MIXED_HOOK_NAME, "before_invocation", "allow"),
                (LONGEST_HOOK_NAME, "after_invocation", "allow"),
            ],
            vec![STOP_END_TURN],
        ),
        (
            "the point of a TOOL CALL, beside the point the invocation began at",
            json!([
                hook(
                    "beforeInvocation",
                    "screen_request",
                    lambda_target(&allowing, None)
                ),
                hook(
                    "beforeToolCall",
                    "guard_call",
                    lambda_target(&allowing, None)
                ),
            ]),
            true,
            vec![
                ("screen_request", "before_invocation", "allow"),
                ("guard_call", "before_tool_call", "allow"),
            ],
            vec![STOP_TOOL_USE],
        ),
        (
            "a deny at the start of the invocation, stating the reason it built",
            json!([hook(
                "beforeInvocation",
                "screen_request",
                lambda_target(&denying, None)
            )]),
            false,
            vec![("screen_request", "before_invocation", "deny")],
            vec![STOP_HOOK_STOPPED],
        ),
        (
            "a deny of the tool call, with the completion hook that follows it",
            json!([
                hook("beforeToolCall", "guard_call", lambda_target(&denying, None)),
                hook(
                    "afterInvocation",
                    "audit_response",
                    lambda_target(&allowing, None)
                ),
            ]),
            true,
            vec![
                ("guard_call", "before_tool_call", "deny"),
                ("audit_response", "after_invocation", "allow"),
            ],
            vec![STOP_TOOL_USE, STOP_TOOL_RESULT, STOP_END_TURN],
        ),
    ];

    for (index, (case, hooks, tooled, expected, stops)) in rows.into_iter().enumerate() {
        let tools = if tooled {
            Some(json!([registered_tool()]))
        } else {
            None
        };
        let harness = create_harness(&router, &format!("hookasked{index}"), hooks, tools).await;
        let frames = invoke_harness(&router, case, &harness, conversation()).await;
        let kinds = event_kinds(&frames);
        let reported = hook_events(&frames);
        // What each target READ out of its own event is its reason; the point the decision is
        // reported under is what the harness registered it against. The two agree, hook by
        // hook, which is the rule: the event named the registration that was being asked.
        let wanted: Vec<(String, String, String, String)> = expected
            .iter()
            .map(|(name, point, decision)| {
                (
                    (*name).to_string(),
                    (*point).to_string(),
                    (*decision).to_string(),
                    identity_reason(point, name),
                )
            })
            .collect();
        assert_eq!(
            reported, wanted,
            "case {case:?}: expected each hook's target to read the point and the name it was \
             asked under, got {reported:?} from the event kinds {kinds:?}"
        );
        assert_eq!(
            stop_reasons(&frames),
            stops
                .iter()
                .map(|stop| (*stop).to_string())
                .collect::<Vec<String>>(),
            "case {case:?}: expected the invocation to end as {stops:?}, got the event kinds \
             {kinds:?}"
        );
    }
}
