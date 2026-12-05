// SPDX-License-Identifier: CC0-1.0

//! The members this service refuses with the CONSTRAINT REPORT rather than with a sentence
//! of its own, and the checks their handlers need in order to state it.
//!
//! Most members of this service answer a broken `@length`, `@range` or `@pattern` with a
//! sentence AppSync words itself (`crate::state::free_text`,
//! `crate::service::member_refusal`). Some do not: their refusal is the generic report the
//! validation layer in front of the service builds — `N validation error(s) detected:
//! Value at '<member path>' failed to satisfy constraint: <requirement>` — naming the
//! member and the requirement it broke and quoting no submitted value.
//!
//! WHICH of the two a member takes is a property of the member AND of the operation
//! carrying it, not of the constraint class: `code` is `Code`, `@length` 1..32768, on both
//! the operations that STORE a definition and on the one that EVALUATES one, and only the
//! second states the report (the first names the ceiling in the service's own words,
//! `crate::service::code_length_refusal`). The same holds for `maxResults`, which every
//! list operation carries off the one `MaxResults` shape: the `/v2/apis…` surface states
//! the report where the v1 control plane states its own page-size sentence.
//!
//! The ERROR the report travels under is the same per-operation reading: the `/v2/apis…`
//! surface answers it under the validation layer's own `ValidationException` (400,
//! `crate::scaffolded::Scaffolded::validation`) — what the recorded refusals of that
//! surface's members carry, `crate::state::api_name_refusal` included — while the v1
//! data-plane operations that EVALUATE a definition or a template state the same report
//! under their own modelled `BadRequestException` (400), the one client error they declare.
//!
//! That is why these checks run HERE and in the handler rather than at the request
//! boundary (`skip_validation` in `src/ops/types/`, the same split
//! [`crate::state::api_name_refusal`] is there for): the seam that words a boundary
//! refusal (`smithy_server_runtime::Service::override_refusal`) is handed the broken
//! clauses alone, with no operation to key on, so the operation's own handler is the one
//! place the choice can be made for the operation that makes it.
//!
//! The REPORT itself is nobody's invention here: it is the tree's one statement of the
//! framework's own (`service_common::validation_message`), with the value half dropped
//! from every clause — which is what the recorded refusals of these members carry, and
//! what keeps a caller's oversized submission out of the message it is refused with. A
//! `@pattern` requirement is published as the expression the model's whole-value anchors
//! wrap rather than as the model writes it, which is the other half of that rendering.

use ::aws_smithy_schema_server::constraints::{Violation, ViolationKind};
use ::smithy_server_runtime::Refusal;

/// `Code`'s modelled minimum length: a definition is at least one character long
/// (`smithy_query(query="shape", shape="Code")`).
pub const CODE_MIN_LEN: usize = 1;

/// `Code`'s modelled maximum length.
pub const CODE_MAX_LEN: usize = 32_768;

/// The member a request carries the code to evaluate on: `EvaluateCodeRequest$code`, "the
/// code definition to be evaluated", spelled as the framework's validating walk spells a
/// member of an operation's input, because that is the member path the clause reports.
pub const CODE_MEMBER: &str = "code";

/// `Context`'s modelled minimum length: the shortest value is two characters, the shortest
/// text that can be a map at all (`smithy_query(query="shape", shape="Context")`).
pub const CONTEXT_MIN_LEN: usize = 2;

/// `Context`'s modelled maximum length.
pub const CONTEXT_MAX_LEN: usize = 28_000;

/// The member a request carries the contextual information for the evaluation on:
/// `EvaluateCodeRequest$context`.
pub const CONTEXT_MEMBER: &str = "context";

/// `MaxResults`'s modelled bounds (`@range` 0..25,
/// `smithy_query(query="shape", shape="MaxResults")`): a page size of `0` is the member's
/// own default, i.e. "unspecified", and is a value the range admits.
pub const MAX_RESULTS_MIN: i64 = 0;

/// `MaxResults`'s modelled maximum ([`MAX_RESULTS_MIN`]).
pub const MAX_RESULTS_MAX: i64 = 25;

/// The member a list operation carries its page size on.
pub const MAX_RESULTS_MEMBER: &str = "maxResults";

/// `Namespace`'s modelled minimum length: a channel namespace's name is at least one
/// character long (`smithy_query(query="shape", shape="Namespace")`).
pub const NAMESPACE_MIN_LEN: usize = 1;

/// `Namespace`'s modelled maximum length.
pub const NAMESPACE_MAX_LEN: usize = 50;

/// `Namespace`'s modelled `@pattern`, as the model writes it — anchored at both ends, so
/// the expression has to admit the WHOLE name. The clause a refusal states quotes the
/// expression those anchors wrap rather than this text
/// (`service_common::validation::unanchored`).
pub const NAMESPACE_PATTERN: &str = r"^([A-Za-z0-9](?:[A-Za-z0-9\-]{0,48}[A-Za-z0-9])?)$";

/// The member every channel-namespace operation carries the namespace's name on:
/// `name` -> `Namespace`, `@required` on each of them — in the body of the create and as
/// an `@httpLabel` on the read, the update and the delete
/// (`smithy_query(query="operation", operation="CreateChannelNamespace,GetChannelNamespace,
/// UpdateChannelNamespace,DeleteChannelNamespace")`) — spelled as the framework's
/// validating walk spells a member of an operation's input, because that is the member path
/// the clause reports.
pub const NAMESPACE_MEMBER: &str = "name";

/// The member a channel namespace's create and update carry its handler module on:
/// `codeHandlers` -> `Code`, "the event handler functions that run custom business logic to
/// process published events and subscribe requests".
pub const CODE_HANDLERS_MEMBER: &str = "codeHandlers";

/// `Template`'s modelled minimum length: the shortest value is two characters
/// (`smithy_query(query="shape", shape="Template")`).
pub const EVALUATED_TEMPLATE_MIN_LEN: usize = 2;

/// `Template`'s modelled maximum length.
pub const EVALUATED_TEMPLATE_MAX_LEN: usize = 65_536;

/// The member a request carries the template to evaluate on:
/// `EvaluateMappingTemplateRequest$template`, "the mapping template; this can be a request
/// or response template".
pub const TEMPLATE_MEMBER: &str = "template";

/// [`NAMESPACE_PATTERN`] compiled, which is how it is EVALUATED: see
/// [`super::declared_pattern`] for the one reading of a `@pattern` a handler checks itself.
static NAMESPACE_REGEX: super::declared_pattern::CompiledPattern =
    ::std::sync::LazyLock::new(|| ::regex::Regex::new(NAMESPACE_PATTERN).ok());

/// The constraint report for `violations`, or `None` when there are none.
///
/// One rendering for every member in this module: the clauses and the envelope are the
/// framework's, stated through the tree's one copy of that rendering, with the value half
/// dropped from each clause.
fn constraint_report(violations: Vec<Violation>) -> Option<String> {
    if violations.is_empty() {
        return None;
    }
    ::service_common::validation_message::aws_validation_refusal_withholding_violations(
        &Refusal::Invalid(violations),
        |_| true,
    )
    .map(|refused| refused.message)
}

/// The `@length` bound `value` crosses, as the framework's own walk reports it: the one
/// bound that was crossed, with no value carried (the report states none for these
/// members).
///
/// The length is counted in CHARACTERS, which is what Smithy's `@length` bounds on a
/// string, so a multi-byte value is measured the way the model measures it.
fn length_violation(member: &str, value: &str, min: usize, max: usize) -> Vec<Violation> {
    let length = value.chars().count();
    let kind = if length < min {
        ViolationKind::MinLength(min as i64)
    } else if length > max {
        ViolationKind::MaxLength(max as i64)
    } else {
        return Vec::new();
    };
    vec![Violation {
        path: member.to_string(),
        kind,
        // No value: the report this is rendered through states none for these members, so
        // there is nothing to quote and nothing of a caller's bytes is copied to be
        // dropped again. The CHECK above was made against the whole submitted value.
        value: None,
        sensitive: false,
    }]
}

/// The constraint report for a `code` outside `Code`'s modelled `@length`, or `None` for one
/// inside it.
///
/// The refusal is carried by the evaluating operation's own modelled `BadRequestException`
/// (400) — the one client error it declares — with this message, which is the answer its
/// recordings show for this member.
pub fn evaluated_code_refusal(code: &str) -> Option<String> {
    constraint_report(length_violation(
        CODE_MEMBER,
        code,
        CODE_MIN_LEN,
        CODE_MAX_LEN,
    ))
}

/// The constraint report for a `context` outside `Context`'s modelled `@length`, or `None`
/// for one inside it.
///
/// Only the `@length`: `Context`'s `@pattern` is `^[\s\S]*$`, which every value it can hold
/// satisfies (`crate::state::free_text` states that reading), so there is no form left to
/// refuse a context for beyond its size.
pub fn evaluated_context_refusal(context: &str) -> Option<String> {
    constraint_report(length_violation(
        CONTEXT_MEMBER,
        context,
        CONTEXT_MIN_LEN,
        CONTEXT_MAX_LEN,
    ))
}

/// The constraint report for a `maxResults` outside `MaxResults`'s modelled `@range`, or
/// `None` for one inside it — each published bound included.
///
/// Stated by the `/v2/apis…` surface, whose recordings show the framework-level constraint
/// error for this member (400 `ValidationException`,
/// `crate::scaffolded::Scaffolded::validation`) where the v1 control plane states its own
/// page-size sentence (`crate::service::RANGED_MEMBERS`).
pub fn page_size_refusal(max_results: i64) -> Option<String> {
    let kind = if max_results < MAX_RESULTS_MIN {
        ViolationKind::MinValue(MAX_RESULTS_MIN.to_string())
    } else if max_results > MAX_RESULTS_MAX {
        ViolationKind::MaxValue(MAX_RESULTS_MAX.to_string())
    } else {
        return None;
    };
    constraint_report(vec![Violation {
        path: MAX_RESULTS_MEMBER.to_string(),
        kind,
        value: None,
        sensitive: false,
    }])
}

/// The sentence AppSync's v1 control plane states a page size outside `MaxResults`'s
/// modelled `@range` in, naming the member by `label` and both bounds.
///
/// The service's own vocabulary for THIS limit (it words a batch size and an API-level
/// limit differently, see `crate::service`), kept here so the one wording serves both the
/// boundary refusal that wording states and the operations that weigh the member
/// themselves.
pub fn page_size_range_message(label: &str, min: i64, max: i64) -> String {
    format!("{label} must be greater than {min} and less than or equal to {max}.")
}

/// The v1 control plane's refusal text for a `max_results` outside `MaxResults`'s modelled
/// `@range`, or `None` for one inside it — both published bounds included.
///
/// Carried by the operation's own modelled `BadRequestException` (400). It is the sentence
/// [`page_size_range_message`] states, for an operation that weighs the member ITSELF
/// because something else is resolved first: `GetDataSourceIntrospection` answers the
/// absent introspection its label addresses before it reads the page size at all.
pub fn page_size_range_refusal(max_results: i64) -> Option<String> {
    (!(MAX_RESULTS_MIN..=MAX_RESULTS_MAX).contains(&max_results))
        .then(|| page_size_range_message(MAX_RESULTS_MEMBER, MAX_RESULTS_MIN, MAX_RESULTS_MAX))
}

/// Every constraint of `Namespace` that `name` breaks, in the order the framework's own
/// constraint walk checks them: the `@length` bound first — the one bound that was crossed,
/// as that walk reports it — and then the `@pattern`.
fn namespace_violations(name: &str) -> Vec<Violation> {
    let mut violations = length_violation(
        NAMESPACE_MEMBER,
        name,
        NAMESPACE_MIN_LEN,
        NAMESPACE_MAX_LEN,
    );
    if !super::declared_pattern::matches_declared_pattern(&NAMESPACE_REGEX, name) {
        violations.push(Violation {
            path: NAMESPACE_MEMBER.to_string(),
            // Carried as the model WRITES it: the rendering that drops the whole-value
            // anchors belongs to the report, not to the constraint.
            kind: ViolationKind::Pattern(NAMESPACE_PATTERN.to_string()),
            value: None,
            sensitive: false,
        });
    }
    violations
}

/// The constraint report for a channel namespace addressed or defined outside the form its
/// members declare — `name` against `Namespace` and, for the operations that carry them,
/// `codeHandlers` against `Code` — or `None` when both are inside it.
///
/// One report for the whole request, with the clauses in the order the input shape declares
/// those members, because that is the order the framework's own walk reports them in: a
/// request that gets both wrong is answered with every clause rather than with the first.
/// `code_handlers` is `None` for an operation that carries no such member, and for a request
/// that carries none — the member is optional, and a request that sets no handlers breaks no
/// bound on them.
///
/// The refusal is carried by the validation layer's own error — HTTP 400
/// `ValidationException`, `crate::scaffolded::Scaffolded::validation` — which is the answer
/// this surface's recordings show for these members (see the module docs), and the reason
/// every operation that takes them checks them in its own handler.
pub fn channel_namespace_form_refusal(name: &str, code_handlers: Option<&str>) -> Option<String> {
    let mut violations = namespace_violations(name);
    if let Some(code_handlers) = code_handlers {
        violations.extend(length_violation(
            CODE_HANDLERS_MEMBER,
            code_handlers,
            CODE_MIN_LEN,
            CODE_MAX_LEN,
        ));
    }
    constraint_report(violations)
}

/// The constraint report for a `template` outside `Template`'s modelled `@length`, or
/// `None` for one inside it.
///
/// Only the `@length`: `Template`'s `@pattern` is `^[\s\S]*$`, which every value it can hold
/// satisfies (`crate::state::free_text` states that reading), so there is no form left to
/// refuse a template for beyond its size.
///
/// Carried by the evaluating operation's own modelled `BadRequestException` (400), the way
/// the APPSYNC_JS half of the same sandbox carries it ([`evaluated_code_refusal`]).
pub fn evaluated_template_refusal(template: &str) -> Option<String> {
    constraint_report(length_violation(
        TEMPLATE_MEMBER,
        template,
        EVALUATED_TEMPLATE_MIN_LEN,
        EVALUATED_TEMPLATE_MAX_LEN,
    ))
}

/// The member path a refusal of an API's own user-pool configuration's default action is
/// reported at: `userPoolConfig.defaultAction`, spelled as the framework's validating walk
/// spells a member of a nested structure.
pub const USER_POOL_DEFAULT_ACTION_MEMBER: &str = "userPoolConfig.defaultAction";

/// The values `DefaultAction` declares — "the action that you want your GraphQL API to take
/// when a request that uses Amazon Cognito user pool authentication doesn't match the Amazon
/// Cognito user pool configuration" (`smithy_query(query="shape",
/// shape="DefaultAction,UserPoolConfig")`) — in the order the model declares them, which is
/// the order a report recites them in.
pub const USER_POOL_DEFAULT_ACTIONS: &[&str] = &["ALLOW", "DENY"];

/// The constraint report for a `userPoolConfig.defaultAction` outside the value set
/// `DefaultAction` declares, or `None` for a value inside it.
///
/// The check runs in the handler (`UserPoolConfig$defaultAction` carries `skip_validation`
/// in `src/ops/types/shared_types.rs`) because WHETHER it runs at all depends on another
/// member: the configuration configures the `AMAZON_COGNITO_USER_POOLS` authentication type,
/// and an API that does not authenticate with that type is not judged on it — the
/// configuration is neither validated nor stored (see `crate::ops::create_graphql_api`),
/// which the boundary's walk cannot express.
///
/// The REPORT is the one the validating layer builds for a value outside an enumerated set,
/// with the rejected value withheld — it is precisely the value the set does not contain —
/// under the code that layer answers with, which is what this member's refusals carry.
pub fn user_pool_default_action_refusal(action: &str) -> Option<String> {
    if USER_POOL_DEFAULT_ACTIONS.contains(&action) {
        return None;
    }
    constraint_report(vec![Violation {
        path: USER_POOL_DEFAULT_ACTION_MEMBER.to_string(),
        kind: ViolationKind::EnumValue(
            USER_POOL_DEFAULT_ACTIONS
                .iter()
                .map(|value| (*value).to_string())
                .collect(),
        ),
        value: None,
        sensitive: false,
    }])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The report a refusal of `member` states for `requirement`.
    fn expected(member: &str, requirement: &str) -> String {
        format!(
            "1 validation error detected: Value at '{member}' failed to satisfy constraint: \
             {requirement}"
        )
    }

    /// RULE: a value inside a member's modelled bounds — each published bound included — is
    /// not refused.
    #[test]
    fn a_value_inside_the_modelled_bounds_is_not_refused() {
        for (case, refusal) in [
            (
                "the shortest code the bound admits",
                evaluated_code_refusal(&"c".repeat(CODE_MIN_LEN)),
            ),
            (
                "the longest code the bound admits",
                evaluated_code_refusal(&"c".repeat(CODE_MAX_LEN)),
            ),
            (
                "the shortest context the bound admits",
                evaluated_context_refusal(&"{}".repeat(CONTEXT_MIN_LEN / 2)),
            ),
            (
                "the longest context the bound admits",
                evaluated_context_refusal(&"c".repeat(CONTEXT_MAX_LEN)),
            ),
            (
                "a page size of the modelled minimum",
                page_size_refusal(MAX_RESULTS_MIN),
            ),
            (
                "a page size of the modelled maximum",
                page_size_refusal(MAX_RESULTS_MAX),
            ),
            (
                "the shortest namespace name the bound admits",
                channel_namespace_form_refusal(&"n".repeat(NAMESPACE_MIN_LEN), None),
            ),
            (
                "the longest namespace name the bound admits",
                channel_namespace_form_refusal(&"n".repeat(NAMESPACE_MAX_LEN), None),
            ),
            (
                "a namespace name carrying the separator the expression admits inside it",
                channel_namespace_form_refusal("orders-2026", None),
            ),
            (
                "the longest code handlers the bound admits",
                channel_namespace_form_refusal("orders", Some(&"c".repeat(CODE_MAX_LEN))),
            ),
            (
                "the shortest template the bound admits",
                evaluated_template_refusal(&"t".repeat(EVALUATED_TEMPLATE_MIN_LEN)),
            ),
            (
                "the longest template the bound admits",
                evaluated_template_refusal(&"t".repeat(EVALUATED_TEMPLATE_MAX_LEN)),
            ),
        ] {
            assert!(
                refusal.is_none(),
                "case {case:?}: expected no refusal, got {refusal:?}"
            );
        }
    }

    /// RULE: a value outside those bounds states the report, naming the member and the
    /// bound it crossed and quoting nothing of the submitted value.
    #[test]
    fn a_value_outside_the_modelled_bounds_states_the_report() {
        let over_long_code = "c".repeat(CODE_MAX_LEN + 1);
        let over_long_context = "c".repeat(CONTEXT_MAX_LEN + 1);
        let cases: Vec<(&str, Option<String>, String)> = vec![
            (
                "a code one character past the maximum",
                evaluated_code_refusal(&over_long_code),
                expected(
                    CODE_MEMBER,
                    &format!("Member must have length less than or equal to {CODE_MAX_LEN}"),
                ),
            ),
            (
                "an empty code",
                evaluated_code_refusal(""),
                expected(
                    CODE_MEMBER,
                    &format!("Member must have length greater than or equal to {CODE_MIN_LEN}"),
                ),
            ),
            (
                "a context one character short of the minimum",
                evaluated_context_refusal("{"),
                expected(
                    CONTEXT_MEMBER,
                    &format!("Member must have length greater than or equal to {CONTEXT_MIN_LEN}"),
                ),
            ),
            (
                "a context one character past the maximum",
                evaluated_context_refusal(&over_long_context),
                expected(
                    CONTEXT_MEMBER,
                    &format!("Member must have length less than or equal to {CONTEXT_MAX_LEN}"),
                ),
            ),
            (
                "a page size one past the maximum",
                page_size_refusal(MAX_RESULTS_MAX + 1),
                expected(
                    MAX_RESULTS_MEMBER,
                    &format!("Member must have value less than or equal to {MAX_RESULTS_MAX}"),
                ),
            ),
            (
                "a page size one below the minimum",
                page_size_refusal(MAX_RESULTS_MIN - 1),
                expected(
                    MAX_RESULTS_MEMBER,
                    &format!("Member must have value greater than or equal to {MAX_RESULTS_MIN}"),
                ),
            ),
            (
                "a namespace name outside the expression",
                channel_namespace_form_refusal("-orders", None),
                expected(
                    NAMESPACE_MEMBER,
                    &format!(
                        "Member must satisfy regular expression pattern: {STATED_NAMESPACE_EXPRESSION}"
                    ),
                ),
            ),
            (
                "code handlers one character past the maximum",
                channel_namespace_form_refusal("orders", Some(&"c".repeat(CODE_MAX_LEN + 1))),
                expected(
                    CODE_HANDLERS_MEMBER,
                    &format!("Member must have length less than or equal to {CODE_MAX_LEN}"),
                ),
            ),
            (
                "a template one character short of the minimum",
                evaluated_template_refusal("x"),
                expected(
                    TEMPLATE_MEMBER,
                    &format!(
                        "Member must have length greater than or equal to \
                         {EVALUATED_TEMPLATE_MIN_LEN}"
                    ),
                ),
            ),
            (
                "a template one character past the maximum",
                evaluated_template_refusal(&"t".repeat(EVALUATED_TEMPLATE_MAX_LEN + 1)),
                expected(
                    TEMPLATE_MEMBER,
                    &format!(
                        "Member must have length less than or equal to \
                         {EVALUATED_TEMPLATE_MAX_LEN}"
                    ),
                ),
            ),
        ];
        for (case, refusal, expected) in cases {
            assert_eq!(
                refusal.as_deref(),
                Some(expected.as_str()),
                "case {case:?}: expected {expected:?}, got {refusal:?}"
            );
        }
    }

    /// `Namespace`'s modelled expression without the whole-value anchors the model wraps it
    /// in, transcribed rather than computed so the cases state the published expression
    /// independently of the code that strips them.
    const STATED_NAMESPACE_EXPRESSION: &str = r"([A-Za-z0-9](?:[A-Za-z0-9\-]{0,48}[A-Za-z0-9])?)";

    /// RULE: a request that breaks SEVERAL of these members' requirements states every
    /// clause, in the order the input shape declares the members, and within one member the
    /// bound it crossed before the expression it missed.
    #[test]
    fn every_broken_requirement_is_recited_in_the_walks_order() {
        let over_long_name = format!("{}-", "n".repeat(NAMESPACE_MAX_LEN));
        let refusal = channel_namespace_form_refusal(
            &over_long_name,
            Some(&"c".repeat(CODE_MAX_LEN + 1)),
        )
        .unwrap_or_default();
        let clauses = [
            format!(
                "Value at '{NAMESPACE_MEMBER}' failed to satisfy constraint: Member must have \
                 length less than or equal to {NAMESPACE_MAX_LEN}"
            ),
            format!(
                "Value at '{NAMESPACE_MEMBER}' failed to satisfy constraint: Member must satisfy \
                 regular expression pattern: {STATED_NAMESPACE_EXPRESSION}"
            ),
            format!(
                "Value at '{CODE_HANDLERS_MEMBER}' failed to satisfy constraint: Member must have \
                 length less than or equal to {CODE_MAX_LEN}"
            ),
        ];
        let expected = format!("3 validation errors detected: {}", clauses.join("; "));
        assert_eq!(
            refusal, expected,
            "case \"a name past its bound and outside its expression with over-long handlers\": \
             expected {expected:?}, got {refusal:?}"
        );
    }

    /// RULE: no clause of these members quotes the submitted value, however short it is,
    /// and no `@pattern` clause publishes the whole-value anchors the model wraps.
    #[test]
    fn no_clause_quotes_the_submitted_value() {
        for (case, value, refusal) in [
            ("an empty code", "", evaluated_code_refusal("")),
            ("a one-character context", "{", evaluated_context_refusal("{")),
            ("a one-character template", "x", evaluated_template_refusal("x")),
            (
                "a namespace name outside the expression",
                "-orders",
                channel_namespace_form_refusal("-orders", None),
            ),
            (
                "a namespace name past its bound",
                "n",
                channel_namespace_form_refusal(&"n".repeat(NAMESPACE_MAX_LEN + 1), None),
            ),
        ] {
            let message = refusal.unwrap_or_default();
            assert!(
                !message.contains(&format!("Value '{value}'")) && !message.contains("Value null"),
                "case {case:?}: expected no value quoted back, got {message:?}"
            );
            assert!(
                !message.contains(NAMESPACE_PATTERN),
                "case {case:?}: expected no expression carrying its whole-value anchors, got \
                 {message:?}"
            );
        }
    }
}
