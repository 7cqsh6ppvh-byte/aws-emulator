// SPDX-License-Identifier: CC0-1.0

//! The cap on the number of TAGS a stack operation carries, end to end over the awsQuery
//! wire.
//!
//! RULE: CloudFormation checks how many tags a stack operation was given ITSELF, before it
//! validates anything else about the request, and reports the cap in its own words: a
//! `ValidationError` (HTTP 400) reading `Tags must have length less than or equal to <max>`,
//! with the member named as the API publishes it and the maximum the member's own declaration
//! states — not the constraint clause the framework words for a member past a declared bound,
//! and with none of the submitted list in it. A request carrying no more than the maximum is
//! accepted and the stack carries every tag it was given.
//!
//! The rows differ along what the rule generalises over: how many tags the request carries —
//! none, one, exactly the maximum, one past it and well past it — and WHICH operation carries
//! them, since the cap is the member's rather than one call's (`CreateStack`, `UpdateStack`
//! and the stack-set surface's `CreateStackSet`). An accepted request's tags are read back
//! through `DescribeStacks`; nothing is created for a refused one.

use std::sync::Arc;

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, create_stack, member, refusal, settled_stack, xml_blocks, xml_text, REGION};
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The maximum number of tags a stack operation takes, from the member's own declaration
/// (`smithy_query(query="shape", shape="Tags")` reports `length: max 50`) — the same maximum
/// the sentence names.
const MAX_TAGS: usize = 50;

/// The code CloudFormation's Query API publishes for a refused request. Source:
/// `service::VALIDATION_REFUSAL_CODE`.
const VALIDATION_ERROR: &str = "ValidationError";

/// A router carrying CloudFormation alone: the template below declares a resource no owning
/// service has to provision, so what each case is about is the REQUEST.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(engine),
    );
    router
}

/// The one template every case deploys: a wait condition handle, which is CloudFormation's
/// own resource and needs no other service mounted.
fn template() -> String {
    json!({"Resources": {"Handle": {"Type": "AWS::CloudFormation::WaitConditionHandle"}}})
        .to_string()
}

/// `count` tags as the request's members: `Tags.member.<n>.Key` / `.Value`, the awsQuery
/// spelling of a list of structures.
fn tags(count: usize) -> Vec<(String, String)> {
    (1..=count)
        .flat_map(|index| {
            vec![
                member(&format!("Tags.member.{index}.Key"), &format!("key-{index}")),
                member(
                    &format!("Tags.member.{index}.Value"),
                    &format!("value-{index}"),
                ),
            ]
        })
        .collect()
}

/// The sentence CloudFormation reports for a request past the cap. Written out here rather
/// than read off the service's own formatter, so the assertion pins the wording.
fn over_the_cap() -> String {
    format!("Tags must have length less than or equal to {MAX_TAGS}")
}

/// The tags a settled stack carries, as `DescribeStacks` reports them: `(Key, Value)` in key
/// order, read inside the `Tags` block so another list's `<member>`s cannot be swept up.
fn reported_tags(described: &str) -> Vec<(String, String)> {
    let Some(block) = xml_blocks(described, "Tags").into_iter().next() else {
        return Vec::new();
    };
    let mut held: Vec<(String, String)> = xml_blocks(&block, "member")
        .iter()
        .filter_map(|entry| Some((xml_text(entry, "Key")?, xml_text(entry, "Value")?)))
        .collect();
    held.sort();
    held
}

/// The tags a request of `count` of them really asked for, in the same order.
fn wanted_tags(count: usize) -> Vec<(String, String)> {
    let mut wanted: Vec<(String, String)> = (1..=count)
        .map(|index| (format!("key-{index}"), format!("value-{index}")))
        .collect();
    wanted.sort();
    wanted
}

/// Every row: a create carrying no more than the maximum is accepted and the stack settles,
/// while one carrying more is refused with CloudFormation's own sentence and creates nothing.
#[tokio::test]
async fn a_create_past_the_tag_cap_is_refused_with_cloudformations_own_sentence() {
    // (case, how many tags the request carries, whether it is accepted).
    let rows: &[(&str, usize, bool)] = &[
        ("a create carrying no tags at all", 0, true),
        ("a create carrying one tag", 1, true),
        ("a create carrying exactly the maximum", MAX_TAGS, true),
        ("a create carrying one tag past the maximum", MAX_TAGS + 1, false),
        ("a create carrying half again as many", MAX_TAGS + 25, false),
    ];
    for (case, count, accepted) in rows {
        let router = router();
        let stack = format!("tag-cap-{count}");
        let (code, body) = create_stack(&router, &stack, &template(), &tags(*count)).await;
        if *accepted {
            assert_eq!(
                code, 200,
                "case {case:?}: expected the create to be accepted, got {code} {body}"
            );
            let described = settled_stack(case, &router, REGION, &stack).await;
            let settled = xml_text(&described, "StackStatus").unwrap_or_default();
            assert_eq!(
                settled,
                status::CREATE_COMPLETE,
                "case {case:?}: expected the stack to settle {}, got {settled:?}",
                status::CREATE_COMPLETE
            );
            // ...and the stack really carries every tag it was given, which is the other
            // half of the rule: a request under the cap is not merely accepted.
            let held = reported_tags(&described);
            assert_eq!(
                held,
                wanted_tags(*count),
                "case {case:?}: expected the stack to report the tags it was given, got \
                 {held:?}"
            );
            continue;
        }
        assert_eq!(
            code, 400,
            "case {case:?}: expected the create to be refused, got {code} {body}"
        );
        assert_eq!(
            refusal(&body),
            (VALIDATION_ERROR.to_string(), over_the_cap()),
            "case {case:?}: expected CloudFormation's own cap sentence, got {body}"
        );
        // Nothing was created: the request was refused before the stack existed.
        let (code, described) = call(
            &router,
            "DescribeStacks",
            &[member("StackName", &stack)],
        )
        .await;
        assert_ne!(
            code, 200,
            "case {case:?}: a refused create must leave no stack behind, got {described}"
        );
    }
}

/// The same member, the same sentence, on every OTHER operation that carries stack tags: the
/// cap is the member's rather than one call's.
#[tokio::test]
async fn an_update_past_the_tag_cap_is_refused_the_same_way() {
    let case = "an update carrying one tag past the maximum";
    let router = router();
    let stack = "tag-cap-update";

    let (code, created) = create_stack(&router, stack, &template(), &tags(1)).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must answer 200, got {code} {created}"
    );
    let settled = xml_text(
        &settled_stack(case, &router, REGION, stack).await,
        "StackStatus",
    )
    .unwrap_or_default();
    assert_eq!(
        settled,
        status::CREATE_COMPLETE,
        "case {case:?}: expected the create to complete, got {settled:?}"
    );

    let mut members = vec![
        member("StackName", stack),
        member("TemplateBody", &template()),
    ];
    members.extend(tags(MAX_TAGS + 1));
    let (code, body) = call(&router, "UpdateStack", &members).await;
    assert_eq!(
        code, 400,
        "case {case:?}: expected the update to be refused, got {code} {body}"
    );
    assert_eq!(
        refusal(&body),
        (VALIDATION_ERROR.to_string(), over_the_cap()),
        "case {case:?}: expected CloudFormation's own cap sentence, got {body}"
    );

    // ...and an operation of the STACK SET surface, which carries the same `Tags` member:
    // the sentence is the member's, so it does not change with the call.
    let case = "a stack set created with one tag past the maximum";
    let mut members = vec![
        member("StackSetName", "tag-cap-stack-set"),
        member("TemplateBody", &template()),
    ];
    members.extend(tags(MAX_TAGS + 1));
    let (code, body) = call(&router, "CreateStackSet", &members).await;
    assert_eq!(
        code, 400,
        "case {case:?}: expected the create to be refused, got {code} {body}"
    );
    assert_eq!(
        refusal(&body),
        (VALIDATION_ERROR.to_string(), over_the_cap()),
        "case {case:?}: expected CloudFormation's own cap sentence, got {body}"
    );
}
