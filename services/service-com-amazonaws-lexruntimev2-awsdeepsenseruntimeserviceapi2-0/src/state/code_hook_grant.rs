// SPDX-License-Identifier: CC0-1.0

//! Whether the FUNCTION a bot alias names lets that alias invoke it.
//!
//! Amazon Lex V2 invokes a code hook as its OWN SERVICE PRINCIPAL on behalf of
//! the bot alias the turn was addressed to — the alias is what names the function
//! (`BotAliasLocaleSettings$codeHookSpecification`) and nothing of the caller's
//! identity reaches the invocation — so what admits it is the function's own
//! RESOURCE-BASED policy: the document AWS Lambda's `AddPermission` writes and
//! `GetPolicy` reports, evaluated for [`LEX_SERVICE_PRINCIPAL`] on
//! [`INVOKE_FUNCTION_ACTION`] over that function, with the invoking alias's own
//! ARN as the `aws:SourceArn` such a grant is narrowed by. So a permission added
//! for one alias admits that alias's turns and no other's, a permission naming
//! another service principal admits none, and a function carrying no policy at
//! all admits none either — the turn is then refused rather than served by a
//! function AWS would never have run for this bot.
//!
//! The policy is read FROM AWS LAMBDA ITSELF rather than held a second time here,
//! so a permission added or removed there takes effect on the next turn; and the
//! decision is [`::service_common::iam_authorization`], the tree's one evaluation
//! of policy documents, so this service and every other one handed the same
//! document decide alike.
//!
//! What a read establishes is one of three things, and only the middle one
//! refuses: the policy admits this alias (the function is invoked); AWS Lambda
//! ANSWERED that the function holds no policy, or one that admits this alias
//! nothing (the turn is refused); or nothing answered at all — no AWS Lambda is
//! mounted to ask, or the call could not be dispatched — in which case nothing
//! about the grant is established and the invocation is left to answer for
//! itself, since refusing on evidence this emulator does not have would deny what
//! AWS permits.
//!
//! The hop is the SAME in-process client the invocation itself is made with
//! ([`super::code_hook::lambda_client`]): it opens no socket and cannot leave this
//! process, so the policy read is of a function this emulator holds.

use ::service_common::iam_authorization::{resource_decision, Decision, Request};

use super::code_hook::{lambda_client, CodeHook};

/// The service principal Amazon Lex V2 invokes a code hook as, which is the
/// principal a function's resource policy names to admit it ("the service
/// principal of the AWS service", `AddPermission$Principal`).
pub const LEX_SERVICE_PRINCIPAL: &str = "lexv2.amazonaws.com";

/// The action an invocation is performed under: the API reference documents an
/// invocation as needing "permission for the `lambda:InvokeFunction` action", and
/// that is the action a grant for a code hook carries.
pub const INVOKE_FUNCTION_ACTION: &str = "lambda:InvokeFunction";

/// The global condition key a grant to a service principal is narrowed by —
/// "specify the ARN of the associated resource as the `SourceArn`"
/// (`AddPermission`) — whose value for a code-hook invocation is the ARN of the
/// bot alias the turn was addressed to.
const SOURCE_ARN_KEY: &str = "aws:SourceArn";

/// The other key such a grant is narrowed by: the account the invoking resource
/// belongs to.
const SOURCE_ACCOUNT_KEY: &str = "aws:SourceAccount";

/// The `aws.api#service$arnNamespace` of the Amazon Lex V2 control plane, which
/// is the service segment of a bot alias's ARN.
const LEX_ARN_NAMESPACE: &str = "lex";

/// The resource-type segment of a bot alias's ARN:
/// `arn:aws:lex:<region>:<account>:bot-alias/<botId>/<botAliasId>`.
const BOT_ALIAS_ARN_PREFIX: &str = "bot-alias";

/// The ARN of the bot alias `bot_alias_id` of `bot_id` in `region`, which is the
/// resource a code-hook invocation is made on behalf of.
#[must_use]
pub fn bot_alias_arn(region: &str, bot_id: &str, bot_alias_id: &str) -> String {
    ::engine::emulator_arn(
        LEX_ARN_NAMESPACE,
        region,
        &format!("{BOT_ALIAS_ARN_PREFIX}/{bot_id}/{bot_alias_id}"),
    )
}

/// What reading the function's grant of this alias's invocation established.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InvocationGrant {
    /// The function's resource policy admits this alias's invocation of it.
    Admitted,
    /// AWS Lambda ANSWERED that the function holds no resource policy, or one
    /// that admits this alias nothing.
    Denied,
    /// Nothing answered, so nothing about the grant was established.
    Unanswered,
}

/// Why the function `hook` names may not be invoked for the alias that names it,
/// or `None` where the invocation is admitted — and where nothing could be
/// established about it at all.
///
/// The sentence is Amazon Lex V2's own for a bot whose function does not admit
/// it, and its two variable parts are the function the ADDRESSED ALIAS names and
/// that alias's own ARN: the request and this emulator's state, nothing of one
/// run.
///
/// Call it BEFORE the function is invoked, so a turn the function does not admit
/// runs nothing.
pub async fn invocation_refused(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    hook: &CodeHook,
    region: &str,
) -> Option<String> {
    let alias_arn = bot_alias_arn(region, &hook.bot_id, &hook.bot_alias_id);
    match invocation_grant(ctx, hook, &alias_arn).await {
        InvocationGrant::Admitted | InvocationGrant::Unanswered => None,
        InvocationGrant::Denied => Some(format!(
            "Invalid Bot Configuration: Access denied while invoking lambda function {} from \
             {alias_arn}. Please check the policy on this function.",
            hook.lambda_arn
        )),
    }
}

/// Read what AWS Lambda says about the function `hook` names for an invocation
/// made on behalf of the alias `alias_arn`.
async fn invocation_grant(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    hook: &CodeHook,
    alias_arn: &str,
) -> InvocationGrant {
    let client = lambda_client(ctx, &hook.lambda_arn);
    let document = match client
        .get_policy()
        .function_name(&hook.lambda_arn)
        .send()
        .await
    {
        Ok(reported) => reported.policy.unwrap_or_default(),
        // "There is no resource policy for the function": the function admits
        // this alias nothing, which IS an answer about the grant.
        Err(error)
            if error.as_service_error().is_some_and(
                ::aws_sdk_lambda::operation::get_policy::GetPolicyError::is_resource_not_found_exception,
            ) =>
        {
            String::new()
        }
        Err(error) => {
            ::tracing::warn!(
                function = %hook.lambda_arn,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "nothing answered about the resource policy of the Lambda function a bot \
                 alias names; its grant is left unread"
            );
            return InvocationGrant::Unanswered;
        }
    };
    // The keys the invocation would carry are stated, so a grant narrowed to one
    // bot alias admits that alias's turns and no other's.
    let principals = [LEX_SERVICE_PRINCIPAL.to_string()];
    let context = [
        (SOURCE_ARN_KEY.to_string(), alias_arn.to_string()),
        (
            SOURCE_ACCOUNT_KEY.to_string(),
            ::engine::emulator_account_id().to_string(),
        ),
    ];
    let request = Request::new(INVOKE_FUNCTION_ACTION, &hook.lambda_arn, &principals)
        .with_context(&context)
        .with_published_keys(&[SOURCE_ARN_KEY, SOURCE_ACCOUNT_KEY]);
    if resource_decision(&document, &request) == Decision::Allowed {
        InvocationGrant::Admitted
    } else {
        InvocationGrant::Denied
    }
}

#[cfg(test)]
mod tests {
    //! The ARN an invocation is made on behalf of, and what a function's own
    //! policy says about it. The read itself is driven end to end against a real
    //! function in `core/router/tests/all/lexv2_runtime_code_hook_refusals.rs`,
    //! where AWS Lambda is mounted on the same engine.

    use super::*;

    /// RULE: the resource a code-hook invocation is made on behalf of is the ARN
    /// of the ADDRESSED alias, in the Region the turn is served in.
    #[test]
    fn the_invoking_resource_is_the_addressed_alias() {
        // (case, the Region, the bot, the alias)
        let rows = [
            (
                "the default Region",
                "us-east-1",
                "BOTIDAAAAA",
                "ALIASAAAAA",
                "arn:aws:lex:us-east-1:000000000000:bot-alias/BOTIDAAAAA/ALIASAAAAA",
            ),
            (
                "another Region, and another alias of the same bot",
                "eu-west-2",
                "BOTIDAAAAA",
                "ALIASBBBBB",
                "arn:aws:lex:eu-west-2:000000000000:bot-alias/BOTIDAAAAA/ALIASBBBBB",
            ),
            (
                "the alias every bot starts with",
                "ap-south-1",
                "BOTIDCCCCC",
                "TSTALIASID",
                "arn:aws:lex:ap-south-1:000000000000:bot-alias/BOTIDCCCCC/TSTALIASID",
            ),
        ];

        for (case, region, bot_id, alias_id, expected) in rows {
            let built = bot_alias_arn(region, bot_id, alias_id);
            assert_eq!(
                built, expected,
                "case {case:?}: expected {expected:?}, got {built:?}"
            );
        }
    }

    /// The function a row's policy is written for.
    const FUNCTION: &str = "arn:aws:lambda:us-east-1:000000000000:function:lex-hook";

    /// The alias the invocation is made on behalf of.
    const ALIAS: &str = "arn:aws:lex:us-east-1:000000000000:bot-alias/BOTIDAAAAA/ALIASAAAAA";

    /// One statement of a function's resource policy, as `AddPermission` writes
    /// it.
    fn policy(principal: &str, action: &str, source_arn: Option<&str>) -> String {
        let condition = source_arn.map_or_else(String::new, |arn| {
            format!(",\"Condition\":{{\"ArnLike\":{{\"aws:SourceArn\":\"{arn}\"}}}}")
        });
        format!(
            "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Sid\":\"lex\",\"Effect\":\
             \"Allow\",\"Principal\":{{\"Service\":\"{principal}\"}},\"Action\":\"{action}\",\
             \"Resource\":\"{FUNCTION}\"{condition}}}]}}"
        )
    }

    /// RULE: a function admits a code-hook invocation only where its own policy
    /// allows this service's principal the invoke action on it, for the alias the
    /// turn was addressed to.
    #[test]
    fn only_a_policy_that_names_this_service_and_this_alias_admits_the_turn() {
        // (case, the document, whether it admits the invocation)
        let rows = [
            (
                "a grant to this service, unnarrowed",
                policy(LEX_SERVICE_PRINCIPAL, INVOKE_FUNCTION_ACTION, None),
                true,
            ),
            (
                "a grant narrowed to this very alias",
                policy(LEX_SERVICE_PRINCIPAL, INVOKE_FUNCTION_ACTION, Some(ALIAS)),
                true,
            ),
            (
                "a grant narrowed to every alias of this bot",
                policy(
                    LEX_SERVICE_PRINCIPAL,
                    INVOKE_FUNCTION_ACTION,
                    Some("arn:aws:lex:us-east-1:000000000000:bot-alias/BOTIDAAAAA/*"),
                ),
                true,
            ),
            (
                "a grant narrowed to ANOTHER alias",
                policy(
                    LEX_SERVICE_PRINCIPAL,
                    INVOKE_FUNCTION_ACTION,
                    Some("arn:aws:lex:us-east-1:000000000000:bot-alias/BOTIDAAAAA/ALIASZZZZZ"),
                ),
                false,
            ),
            (
                "a grant to another service principal",
                policy("lex.amazonaws.com", INVOKE_FUNCTION_ACTION, None),
                false,
            ),
            (
                "a grant of another action",
                policy(LEX_SERVICE_PRINCIPAL, "lambda:GetFunction", None),
                false,
            ),
            ("no policy at all", String::new(), false),
        ];

        let principals = [LEX_SERVICE_PRINCIPAL.to_string()];
        let context = [
            (SOURCE_ARN_KEY.to_string(), ALIAS.to_string()),
            (
                SOURCE_ACCOUNT_KEY.to_string(),
                ::engine::emulator_account_id().to_string(),
            ),
        ];
        for (case, document, admitted) in rows {
            let request = Request::new(INVOKE_FUNCTION_ACTION, FUNCTION, &principals)
                .with_context(&context)
                .with_published_keys(&[SOURCE_ARN_KEY, SOURCE_ACCOUNT_KEY]);
            let decided = resource_decision(&document, &request) == Decision::Allowed;
            assert_eq!(
                decided, admitted,
                "case {case:?}: expected admitted={admitted}, got {decided} for {document}"
            );
        }
    }
}
