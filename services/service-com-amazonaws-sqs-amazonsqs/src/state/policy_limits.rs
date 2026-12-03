// SPDX-License-Identifier: CC0-1.0

//! The published ceilings a submitted `Policy` document is held to, and the wording of the
//! refusal each one answers with.
//!
//! A queue policy is bounded as a DOCUMENT as well as by what its statements say: "the
//! maximum limit is 8,192 bytes, 20 statements, 50 principals, or 10 conditions" (the
//! `Policy` queue attribute's published quota — the same ceilings a generated grant is held
//! to, [`super::MAX_POLICY_STATEMENTS`] and [`super::MAX_PRINCIPALS_PER_STATEMENT`]). The
//! byte ceiling belongs to the attribute's own form rules ([`super::validate_attributes`]);
//! the three COUNTS are read off the document here, before anything is stored, so a document
//! AWS would not take never becomes the policy in force — on the create and on the later
//! write alike, since both upload the same attribute.
//!
//! Each count is stated in its own sentence, carrying the count the document holds and the
//! ceiling it passed, and nothing else: the pair of numbers is the whole of what the caller
//! has to fix the document from. Which ERROR CLASS carries the sentence is the operation's,
//! not this module's ([`PolicyLimitRefusal`]).

use super::*;

/// How many `Condition` comparisons one statement may carry, from the published quota above.
///
/// A statement's `Condition` block is a map of operator to a map of condition key to
/// values, so what is counted is one comparison per (operator, key) pair: that pair is what
/// the policy language calls a condition, and counting it reads the same number whether a
/// document writes ten keys under one operator or one key under each of ten operators.
pub const MAX_CONDITIONS_PER_STATEMENT: usize = 10;

/// Why a submitted `Policy` document is past one of its published ceilings.
///
/// The two kinds answer under different error classes, which is why they are told apart
/// here rather than in a handler: Amazon SQS refuses a statement naming too many principals
/// as the ATTRIBUTE VALUE it supplied, and a document past the statement or condition
/// ceiling as a LIMIT — which each operation reports as the class its own model declares for
/// one (`CreateQueue` models no `OverLimit`, so it answers the parameter-value class its
/// documentation carries; `SetQueueAttributes` models `OverLimit` and answers it).
#[derive(Debug)]
pub enum PolicyLimitRefusal {
    /// A statement names more principals than one may, refused as the value supplied for
    /// the attribute.
    AttributeValue(InvalidAttributeValue),
    /// The document holds more statements, or one of its statements more conditions, than
    /// the published quota allows.
    Limit(String),
}

/// How a refusal states a count of statements past the ceiling one document may hold: the
/// count the SUBMITTED document holds and the published ceiling.
///
/// RECORDED: the sentence carries no terminal period and names neither the queue nor the
/// attribute — the pair of numbers is the whole diagnosis.
pub fn policy_document_statement_limit_message(were_found: usize) -> String {
    format!(
        "{were_found} statements were found in the submitted policy, max allowed is \
         {MAX_POLICY_STATEMENTS}"
    )
}

/// The same sentence for the conditions ONE statement carries, which is why it names the
/// statement the count was taken in.
pub fn policy_statement_condition_limit_message(were_found: usize) -> String {
    format!(
        "{were_found} conditions were found in a statement from the submitted policy, max \
         allowed is {MAX_CONDITIONS_PER_STATEMENT}"
    )
}

/// How a refusal states that one statement names more principals than one may.
///
/// RECORDED: this count is refused as the attribute's VALUE, in the sentence this service
/// words a refused attribute value in ([`super::invalid_value_message`]) with the whole
/// count-and-ceiling clause standing where the parameter is named.
pub fn policy_statement_principal_limit_message(were_found: usize) -> String {
    invalid_value_message(&format!(
        "{were_found} principals were found in a statement from the submitted policy, max \
         allowed is {MAX_PRINCIPALS_PER_STATEMENT}"
    ))
}

/// Why `document` cannot be stored as a queue policy, or `None` when every published count
/// it holds is inside its ceiling.
///
/// A value that is not a JSON document at all, and a document whose `Statement` element
/// states nothing, hold no count past any ceiling: what such a value IS, as a policy, is
/// judged by the attribute's own form rules and by
/// [`super::authorization::policy_refusal`].
///
/// The document is read before its statements, so a document past two ceilings at once is
/// always refused for the same one.
pub fn policy_limit_refusal(document: &str) -> Option<PolicyLimitRefusal> {
    let parsed: ::serde_json::Value = ::serde_json::from_str(document).ok()?;
    let statements = policy_statements(&parsed);
    if statements.len() > MAX_POLICY_STATEMENTS {
        return Some(PolicyLimitRefusal::Limit(
            policy_document_statement_limit_message(statements.len()),
        ));
    }
    for statement in &statements {
        let principals = distinct_statement_principals(statement).len();
        if principals > MAX_PRINCIPALS_PER_STATEMENT {
            return Some(PolicyLimitRefusal::AttributeValue(InvalidAttributeValue {
                message: Some(policy_statement_principal_limit_message(principals)),
            }));
        }
    }
    for statement in &statements {
        let conditions = statement_conditions(statement);
        if conditions > MAX_CONDITIONS_PER_STATEMENT {
            return Some(PolicyLimitRefusal::Limit(
                policy_statement_condition_limit_message(conditions),
            ));
        }
    }
    None
}

/// The statements of `document`, which "can be a single statement or an array of
/// statements" — and none at all for a document stating none.
fn policy_statements(document: &::serde_json::Value) -> Vec<&::serde_json::Value> {
    match document.get(POLICY_STATEMENT_MEMBER) {
        Some(::serde_json::Value::Array(statements)) => statements.iter().collect(),
        Some(statement) => vec![statement],
        None => Vec::new(),
    }
}

/// The DISTINCT principals one statement names, across `Principal` and `NotPrincipal` and
/// every principal type either of them keys.
///
/// The count is of distinct principals, not of entries: two entries naming one principal
/// name one principal, which is also why the stored document holds it once
/// ([`super::authorization::normalised_policy`]). The values are compared in the spelling
/// this service stores them in, so a bare account id and that account's root ARN are the one
/// principal they both name.
fn distinct_statement_principals(statement: &::serde_json::Value) -> BTreeSet<String> {
    ["Principal", "NotPrincipal"]
        .into_iter()
        .filter_map(|element| statement.get(element))
        .flat_map(named_principals)
        .map(|named| authorization::stored_principal(&named))
        .collect()
}

/// The principal values one `Principal`/`NotPrincipal` element names: the whole-element
/// wildcard, or every value under each principal type the element keys (`AWS`, `Service`,
/// `Federated`, `CanonicalUser`), each "either one string or a list of them".
fn named_principals(element: &::serde_json::Value) -> Vec<String> {
    match element {
        ::serde_json::Value::Object(map) => map.values().flat_map(element_values).collect(),
        value => element_values(value),
    }
}

/// One policy element's values: a string alone, or the strings of a list.
fn element_values(value: &::serde_json::Value) -> Vec<String> {
    match value {
        ::serde_json::Value::String(named) => vec![named.clone()],
        ::serde_json::Value::Array(values) => values
            .iter()
            .filter_map(|value| value.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

/// How many conditions one statement carries: one per (operator, condition key) pair of its
/// `Condition` block (see [`MAX_CONDITIONS_PER_STATEMENT`]). A statement stating no
/// `Condition`, or one whose block is not the map the grammar gives it, carries none.
fn statement_conditions(statement: &::serde_json::Value) -> usize {
    let Some(::serde_json::Value::Object(block)) = statement.get("Condition") else {
        return 0;
    };
    block
        .values()
        .map(|comparison| match comparison {
            ::serde_json::Value::Object(keys) => keys.len(),
            // An operator whose value is not the key map the grammar gives it states one
            // comparison all the same: the operator is written, so it is a condition the
            // statement carries.
            _ => 1,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A document holding `statements` statements, each naming one principal.
    fn with_statements(statements: usize) -> String {
        let statements: Vec<::serde_json::Value> = (0..statements)
            .map(|index| {
                ::serde_json::json!({
                    "Sid": format!("s{index}"),
                    "Effect": "Allow",
                    "Principal": {"AWS": "*"},
                    "Action": "sqs:SendMessage",
                })
            })
            .collect();
        ::serde_json::json!({"Statement": statements}).to_string()
    }

    /// RULE: a document is refused for the first published count it passes, and accepted at
    /// the ceiling itself.
    #[test]
    fn a_count_at_its_ceiling_is_accepted_and_one_past_it_is_refused() {
        // (case, the document, the message the refusal carries)
        let rows: Vec<(&str, String, Option<String>)> = vec![
            ("no statement at all", "{}".to_string(), None),
            ("a statement count at the ceiling", with_statements(20), None),
            (
                "one statement past the ceiling",
                with_statements(21),
                Some(policy_document_statement_limit_message(21)),
            ),
            (
                "far past the ceiling",
                with_statements(40),
                Some(policy_document_statement_limit_message(40)),
            ),
            (
                "a value that is not JSON",
                "not a policy".to_string(),
                None,
            ),
        ];
        for (case, document, expected) in rows {
            let actual = policy_limit_refusal(&document).map(|refusal| match refusal {
                PolicyLimitRefusal::Limit(message) => message,
                PolicyLimitRefusal::AttributeValue(error) => error.message.unwrap_or_default(),
            });
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the principal count is of DISTINCT principals, in the spelling they are stored
    /// in, so entries naming one principal twice name it once.
    #[test]
    fn the_principal_count_is_of_distinct_principals() {
        let account = ::engine::emulator_account_id();
        let root = authorization::account_root_arn(account);
        // (case, the principals one statement names, how many distinct ones that is)
        let rows: Vec<(&str, Vec<String>, usize)> = vec![
            ("one principal named once", vec![root.clone()], 1),
            (
                "the same account in both spellings, sixty times over",
                (0..30)
                    .flat_map(|_| [root.clone(), account.to_string()])
                    .collect(),
                1,
            ),
            (
                "fifty distinct principals, which is the ceiling",
                (0..50).map(|index| format!("{root}/{index}")).collect(),
                50,
            ),
        ];
        for (case, principals, expected) in rows {
            let statement = ::serde_json::json!({"Principal": {"AWS": principals}});
            let actual = distinct_statement_principals(&statement).len();
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected} distinct principals, got {actual}"
            );
        }
    }

    /// RULE: one condition per (operator, key) pair, however the document spreads them.
    #[test]
    fn a_statements_conditions_are_counted_per_operator_and_key() {
        // (case, the Condition block, how many conditions it carries)
        let rows: Vec<(&str, ::serde_json::Value, usize)> = vec![
            ("no block at all", ::serde_json::Value::Null, 0),
            (
                "two keys under one operator",
                ::serde_json::json!({"StringEquals": {"aws:PrincipalAccount": "1", "aws:username": "u"}}),
                2,
            ),
            (
                "one key under each of two operators",
                ::serde_json::json!({
                    "StringEquals": {"aws:PrincipalAccount": "1"},
                    "Bool": {"aws:SecureTransport": "true"},
                }),
                2,
            ),
            (
                "an operator whose value is not a key map",
                ::serde_json::json!({"StringEquals": "aws:PrincipalAccount"}),
                1,
            ),
        ];
        for (case, block, expected) in rows {
            let statement = match block {
                ::serde_json::Value::Null => ::serde_json::json!({"Effect": "Allow"}),
                block => ::serde_json::json!({"Effect": "Allow", "Condition": block}),
            };
            let actual = statement_conditions(&statement);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected} conditions, got {actual}"
            );
        }
    }
}
