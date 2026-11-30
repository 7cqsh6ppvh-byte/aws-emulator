// SPDX-License-Identifier: CC0-1.0

//! A request that states a stack policy BOTH ways — inline, as the policy body, and by
//! reference, as the URL of the document — over the awsQuery wire.
//!
//! RULE: where a stack policy may be stated either inline or by reference, stating both is a
//! `ValidationError` whose message is fixed text naming the REFERENCE member first and the
//! inline member second, with no trailing full stop and nothing of the request's values in it
//! — so every operation that takes such a pair, and every pair an operation takes, is refused
//! in the same words, before either document is read.
//!
//! The rows differ along what the rule generalises over: WHICH operation takes the pair
//! (`CreateStack`, `UpdateStack`, `SetStackPolicy`), WHICH pair of members it is (the policy
//! the stack carries and the policy that overrides it for one update), what the inline
//! document says, and what the URL addresses — including a URL nothing could resolve, since
//! the refusal is decided before the reference is followed.

use crate::change_set_lifecycle::settle_the_store;
use crate::harness::{
    call, create_stack, member, refusal, router_with_engine, xml_text, REGION,
};
use crate::stack_lifecycle::describe_stack;

/// A template declaring one parameter, whose value an update changes.
fn template(value: &str) -> String {
    format!(
        r#"{{"Resources":{{"Free":{{"Type":"AWS::SSM::Parameter",
             "Properties":{{"Type":"String","Value":"{value}"}}}}}}}}"#
    )
}

/// A policy allowing every update action on every resource: the document a stack carries
/// when nothing is protected.
fn permissive_policy() -> String {
    r#"{"Statement":[{"Effect":"Allow","Action":"Update:*","Principal":"*","Resource":"*"}]}"#
        .to_string()
}

/// A policy that allows every update action except a delete, so a row can state a DIFFERENT
/// document without protecting a logical id the template does not declare.
fn no_deletes_policy() -> String {
    r#"{"Statement":[{"Effect":"Allow","Action":"Update:*","Principal":"*","Resource":"*"},
        {"Effect":"Deny","Action":"Update:Delete","Principal":"*","Resource":"*"}]}"#
        .to_string()
}

/// The bucket the rows' URLs address. Nothing is staged in it: the exclusion is decided
/// before any reference is followed, which is what the rows that address an absent object
/// show.
const POLICY_BUCKET: &str = "policy-source-exclusion";

/// The virtual-hosted URL of one object. Source: Amazon S3's documented request styles.
fn virtual_hosted(key: &str) -> String {
    format!("https://{POLICY_BUCKET}.s3.{REGION}.amazonaws.com/{key}")
}

/// The path-style URL of one object, the other documented request style.
fn path_style(key: &str) -> String {
    format!("https://s3.{REGION}.amazonaws.com/{POLICY_BUCKET}/{key}")
}

/// One row of the exclusion table: an operation, the pair of members it is given, and the
/// sentence it must answer.
struct Both {
    case: &'static str,
    action: &'static str,
    /// The members that say what the call acts on, beside the pair itself.
    head: Vec<(String, String)>,
    /// The member the document is stated inline on, and what it is given.
    body_member: &'static str,
    body: String,
    /// The member the document is stated by reference on, and what it addresses.
    url_member: &'static str,
    url: String,
    /// The message AWS words for THIS pair, spelled out here rather than built from the
    /// member names, so what the row asserts is the wording.
    message: &'static str,
}

/// The stack the `UpdateStack` and `SetStackPolicy` rows act on, which no refusal may
/// change.
const LIVE_STACK: &str = "policy-source-exclusion-live";

/// The name the refused `CreateStack` rows name, which must still be nobody's stack
/// afterwards.
const NEVER_CREATED: &str = "policy-source-exclusion-never-created";

fn exclusion_rows() -> Vec<Both> {
    vec![
        Both {
            case: "CreateStack, the policy the new stack would carry",
            action: "CreateStack",
            head: vec![
                member("StackName", NEVER_CREATED),
                member("TemplateBody", &template("v1")),
            ],
            body_member: "StackPolicyBody",
            body: permissive_policy(),
            url_member: "StackPolicyURL",
            url: virtual_hosted("policies/created.json"),
            message: "You cannot specify both StackPolicyURL and StackPolicyBody",
        },
        Both {
            case: "UpdateStack, the policy the update leaves on the stack",
            action: "UpdateStack",
            head: vec![
                member("StackName", LIVE_STACK),
                member("TemplateBody", &template("v2")),
            ],
            body_member: "StackPolicyBody",
            body: no_deletes_policy(),
            url_member: "StackPolicyURL",
            url: path_style("nested/prefix/updated.json"),
            message: "You cannot specify both StackPolicyURL and StackPolicyBody",
        },
        Both {
            case: "UpdateStack, the policy that overrides the stack's for this update",
            action: "UpdateStack",
            head: vec![
                member("StackName", LIVE_STACK),
                member("TemplateBody", &template("v3")),
            ],
            body_member: "StackPolicyDuringUpdateBody",
            body: permissive_policy(),
            url_member: "StackPolicyDuringUpdateURL",
            url: virtual_hosted("during-update.json"),
            message: "You cannot specify both StackPolicyDuringUpdateURL and \
                      StackPolicyDuringUpdateBody",
        },
        Both {
            // A document that is not a policy at all, and a URL in a scheme the
            // documentation does not support: neither is looked at, because the request
            // states the document twice.
            case: "SetStackPolicy, a document no reader would accept and a scheme no reader \
                   supports",
            action: "SetStackPolicy",
            head: vec![member("StackName", LIVE_STACK)],
            body_member: "StackPolicyBody",
            body: "{}".to_string(),
            url_member: "StackPolicyURL",
            url: format!("s3://{POLICY_BUCKET}/set.json"),
            message: "You cannot specify both StackPolicyURL and StackPolicyBody",
        },
    ]
}

/// `GetStackPolicy`'s document for one stack.
async fn stored_policy(
    router: &smithy_server_runtime::MultiServiceRouter,
    stack: &str,
) -> Option<String> {
    let (_, body) = call(router, "GetStackPolicy", &[member("StackName", stack)]).await;
    xml_text(&body, "StackPolicyBody")
}

#[tokio::test]
async fn a_stack_policy_stated_both_inline_and_by_reference_is_refused_in_awss_own_words() {
    let (router, engine) = router_with_engine();

    // The stack the rows that need one act on, carrying a policy no refusal may replace.
    let carried = no_deletes_policy();
    let (code, body) = create_stack(
        &router,
        LIVE_STACK,
        &template("v1"),
        &[member("StackPolicyBody", &carried)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case \"the stack the refusals act on\": expected it to be created, got {code} {body}"
    );
    settle_the_store(&router, &engine).await;

    for row in exclusion_rows() {
        let case = row.case;
        let mut members = row.head.clone();
        members.push(member(row.body_member, &row.body));
        members.push(member(row.url_member, &row.url));
        let (code, body) = call(&router, row.action, &members).await;
        assert_eq!(
            code, 400,
            "case {case:?}: {} must refuse the pair, got {code} {body}",
            row.action
        );
        let (error_code, message) = refusal(&body);
        assert_eq!(
            error_code, "ValidationError",
            "case {case:?}: expected a ValidationError, got {error_code:?} {body}"
        );
        assert_eq!(
            message, row.message,
            "case {case:?}: expected {:?}, got {message:?}",
            row.message
        );
        // The order the request itself states the two members in says nothing about the
        // order the sentence names them in.
        let mut reversed = row.head.clone();
        reversed.push(member(row.url_member, &row.url));
        reversed.push(member(row.body_member, &row.body));
        let (code, body) = call(&router, row.action, &reversed).await;
        assert_eq!(
            code, 400,
            "case {case:?}: the pair stated the other way round must be refused too, got \
             {code} {body}"
        );
        let (_, message) = refusal(&body);
        assert_eq!(
            message, row.message,
            "case {case:?}: the pair stated the other way round must answer {:?}, got \
             {message:?}",
            row.message
        );
    }

    // Nothing above changed anything: a refused pair writes no policy and mints no stack.
    let stored = stored_policy(&router, LIVE_STACK).await;
    assert_eq!(
        stored.as_deref(),
        Some(carried.as_str()),
        "case \"after the refusals\": the stack must keep the policy it carried, got {stored:?}"
    );
    let (code, body) = describe_stack(&router, NEVER_CREATED).await;
    assert_eq!(
        code, 400,
        "case \"after the refusals\": the refused create must have minted no stack, got {code} \
         {body}"
    );
}

#[tokio::test]
async fn stating_just_one_of_the_two_policy_sources_is_not_refused() {
    let (router, engine) = router_with_engine();
    let stack = "policy-source-exclusion-one-source";

    // The inline member alone on the CREATE: the stack carries exactly that document.
    let carried = no_deletes_policy();
    let (code, body) = create_stack(
        &router,
        stack,
        &template("v1"),
        &[member("StackPolicyBody", &carried)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case \"CreateStack(StackPolicyBody)\": expected it to be accepted, got {code} {body}"
    );
    settle_the_store(&router, &engine).await;
    let stored = stored_policy(&router, stack).await;
    assert_eq!(
        stored.as_deref(),
        Some(carried.as_str()),
        "case \"CreateStack(StackPolicyBody)\": expected the stated policy on the stack, got \
         {stored:?}"
    );

    // The override member alone on an UPDATE: accepted, and it is not what the stack keeps.
    let override_policy = permissive_policy();
    let (code, body) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", stack),
            member("TemplateBody", &template("v2")),
            member("StackPolicyDuringUpdateBody", &override_policy),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case \"UpdateStack(StackPolicyDuringUpdateBody)\": expected it to be accepted, got \
         {code} {body}"
    );
    settle_the_store(&router, &engine).await;
    let stored = stored_policy(&router, stack).await;
    assert_eq!(
        stored.as_deref(),
        Some(carried.as_str()),
        "case \"UpdateStack(StackPolicyDuringUpdateBody)\": the override must not become the \
         stored policy, got {stored:?}"
    );

    // And the inline member alone on `SetStackPolicy`: the stack carries the new document.
    let (code, body) = call(
        &router,
        "SetStackPolicy",
        &[
            member("StackName", stack),
            member("StackPolicyBody", &override_policy),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case \"SetStackPolicy(StackPolicyBody)\": expected it to be accepted, got {code} {body}"
    );
    let stored = stored_policy(&router, stack).await;
    assert_eq!(
        stored.as_deref(),
        Some(override_policy.as_str()),
        "case \"SetStackPolicy(StackPolicyBody)\": expected the stated policy on the stack, got \
         {stored:?}"
    );
}
