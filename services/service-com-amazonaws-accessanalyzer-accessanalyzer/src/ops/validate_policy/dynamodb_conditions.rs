// SPDX-License-Identifier: CC0-1.0

//! The policy checks over DynamoDB's attribute-level condition keys.
//!
//! A condition key narrows a request only where that request CARRIES a value for the key,
//! and only to the values the key can hold — so a statement is read against the ACTIONS it
//! names, not on its own. These checks are that reading for the condition keys DynamoDB's
//! fine-grained access control defines over an item's attributes: `dynamodb:Attributes`
//! (the attribute names a call touches), `dynamodb:Select` (which attributes a READ asks
//! for) and `dynamodb:ReturnValues` (what a WRITE hands back).
//!
//! Four checks, each decided from [`FINE_GRAINED_ACTIONS`] and the statement's own text:
//!
//! * a key tested against a value OUTSIDE the set it can hold matches no request at all,
//!   so the statement is dead — reported as an `ERROR`;
//! * a key tested on an action whose request never carries it never applies to that action
//!   — a `WARNING`;
//! * an attribute list written about an action that replaces the WHOLE item cannot narrow
//!   what that action touches — a `WARNING`;
//! * a GRANT that restricts the attributes without bounding what the operation RETURNS
//!   hands back attributes outside the list — a `SECURITY_WARNING`.
//!
//! What these checks deliberately do NOT cover, so that silence here is not read as a
//! pass: the other DynamoDB condition keys (`dynamodb:LeadingKeys`,
//! `dynamodb:EnclosingOperation`, `dynamodb:FullTableScan`, the `Return*` keys that are
//! not about attributes) draw no finding, and no check decides whether the attribute NAMES
//! a statement lists exist in a table — a policy is validated without reading any table.
//!
//! The table below is the same reading of DynamoDB's fine-grained access control that this
//! emulator's own DynamoDB data plane publishes its request context from (see that crate's
//! `state::authorization`): a read states the selection it asks for and the attributes it
//! projects, a write states the attributes it stores and asks for no selection.

use super::*;

use crate::ops::check_no_new_access::policy::Operator;

/// The condition key whose values are the top-level attribute names a DynamoDB call
/// touches — what a statement restricting access to some of an item's attributes tests.
const ATTRIBUTES_KEY: &str = "dynamodb:Attributes";

// ---------------------------------------------------------------------------
// The issue codes these checks report, each named after the check that reports it.
// ---------------------------------------------------------------------------

/// `dynamodb:Select` is compared against something that is not a selection DynamoDB
/// defines, so no request can ever satisfy the condition.
const DYNAMODB_INVALID_SELECT_VALUE: &str = "DYNAMODB_INVALID_SELECT_VALUE";
/// The same defect on `dynamodb:ReturnValues`, reported under its own code because the
/// finding names the key whose value list the value is outside of.
const DYNAMODB_INVALID_RETURN_VALUES_VALUE: &str = "DYNAMODB_INVALID_RETURN_VALUES_VALUE";
/// A condition key is tested on an action whose request never carries that key: a read key
/// on a write action, or a write key on a read action.
const DYNAMODB_WRONG_CONDITION_FOR_ACTION: &str = "DYNAMODB_WRONG_CONDITION_FOR_ACTION";
/// `dynamodb:Attributes` restricts an action that replaces the entire item, which an
/// attribute list cannot narrow.
const DYNAMODB_REPLACE_OPERATION_WITH_ATTRIBUTES: &str =
    "DYNAMODB_REPLACE_OPERATION_WITH_ATTRIBUTES";
/// An attribute-restricted READ grant leaves `dynamodb:Select` unrestricted, so the read
/// may still ask for the whole item.
const DYNAMODB_ATTRIBUTES_WITHOUT_SELECT: &str = "DYNAMODB_ATTRIBUTES_WITHOUT_SELECT";
/// An attribute-restricted WRITE grant leaves `dynamodb:ReturnValues` unrestricted, so the
/// write may still hand the whole item back.
const DYNAMODB_ATTRIBUTES_WITHOUT_RETURN_VALUES: &str = "DYNAMODB_ATTRIBUTES_WITHOUT_RETURN_VALUES";

/// One DynamoDB action that takes the fine-grained condition keys, and which of them the
/// request it makes carries a value for.
///
/// From DynamoDB's documentation of fine-grained access control, which lists for each API
/// operation the condition keys it supports: a read states the selection it asks for
/// (`Select`) and the attributes it projects (`Attributes`), a single-item write states the
/// attributes it stores (`Attributes`) and what it hands back (`ReturnValues`), and a batch
/// write states its attributes but has no `ReturnValues` member at all.
#[derive(Debug)]
struct FineGrainedAction {
    /// The IAM action, `dynamodb:` prefix included.
    action: &'static str,
    /// Whether the request carries `dynamodb:Select`.
    select: bool,
    /// Whether the request carries `dynamodb:Attributes`.
    attributes: bool,
    /// Whether the request carries `dynamodb:ReturnValues`.
    return_values: bool,
    /// Whether the action writes the WHOLE item, so an attribute list cannot narrow what
    /// it touches: a put replaces the item it stores, attributes outside the list
    /// included. An update, which writes only the attributes its expression names, does
    /// not.
    replaces_item: bool,
}

/// The actions the checks are written against.
const FINE_GRAINED_ACTIONS: &[FineGrainedAction] = &[
    FineGrainedAction {
        action: "dynamodb:BatchGetItem",
        select: true,
        attributes: true,
        return_values: false,
        replaces_item: false,
    },
    FineGrainedAction {
        action: "dynamodb:BatchWriteItem",
        select: false,
        attributes: true,
        return_values: false,
        replaces_item: true,
    },
    FineGrainedAction {
        // A delete names the key attributes of the item it removes, and hands back what
        // its ReturnValues asks for. It is NOT a replace: it stores no attributes, so an
        // attribute list has nothing to narrow there and the replace check — whose
        // guidance is about writing attributes — does not apply; what a delete can still
        // expose is the item it hands back, which the ReturnValues pairing check reports.
        action: "dynamodb:DeleteItem",
        select: false,
        attributes: true,
        return_values: true,
        replaces_item: false,
    },
    FineGrainedAction {
        action: "dynamodb:GetItem",
        select: true,
        attributes: true,
        return_values: false,
        replaces_item: false,
    },
    FineGrainedAction {
        action: "dynamodb:PutItem",
        select: false,
        attributes: true,
        return_values: true,
        replaces_item: true,
    },
    FineGrainedAction {
        action: "dynamodb:Query",
        select: true,
        attributes: true,
        return_values: false,
        replaces_item: false,
    },
    FineGrainedAction {
        action: "dynamodb:Scan",
        select: true,
        attributes: true,
        return_values: false,
        replaces_item: false,
    },
    FineGrainedAction {
        action: "dynamodb:UpdateItem",
        select: false,
        attributes: true,
        return_values: true,
        replaces_item: false,
    },
];

/// The two condition keys that bound WHAT a call hands back: one for the reads, one for the
/// writes. They are the keys an attribute restriction has to be paired with, and the keys
/// whose values are an enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProjectionKey {
    /// `dynamodb:Select`: which attributes a READ asks for.
    Select,
    /// `dynamodb:ReturnValues`: what a WRITE hands back.
    ReturnValues,
}

impl ProjectionKey {
    /// Both of them, in the order their findings are reported.
    const ALL: &'static [Self] = &[Self::Select, Self::ReturnValues];

    /// The condition key's name.
    fn key(self) -> &'static str {
        match self {
            Self::Select => "dynamodb:Select",
            Self::ReturnValues => "dynamodb:ReturnValues",
        }
    }

    /// The values the key can hold, in the order the API enum that supplies them declares
    /// them: DynamoDB's own `Select` enum for the selection a read asks for, and its
    /// `ReturnValue` enum for what a write hands back.
    fn values(self) -> &'static [&'static str] {
        match self {
            Self::Select => &[
                "ALL_ATTRIBUTES",
                "ALL_PROJECTED_ATTRIBUTES",
                "SPECIFIC_ATTRIBUTES",
                "COUNT",
            ],
            Self::ReturnValues => &[
                "NONE",
                "ALL_OLD",
                "UPDATED_OLD",
                "ALL_NEW",
                "UPDATED_NEW",
            ],
        }
    }

    /// Whether `action`'s request carries this key.
    fn carried_by(self, action: &FineGrainedAction) -> bool {
        match self {
            Self::Select => action.select,
            Self::ReturnValues => action.return_values,
        }
    }

    /// The check reporting a value outside [`ProjectionKey::values`].
    fn invalid_value_code(self) -> &'static str {
        match self {
            Self::Select => DYNAMODB_INVALID_SELECT_VALUE,
            Self::ReturnValues => DYNAMODB_INVALID_RETURN_VALUES_VALUE,
        }
    }

    /// The check reporting an attribute restriction this key is not paired with.
    fn pairing_code(self) -> &'static str {
        match self {
            Self::Select => DYNAMODB_ATTRIBUTES_WITHOUT_SELECT,
            Self::ReturnValues => DYNAMODB_ATTRIBUTES_WITHOUT_RETURN_VALUES,
        }
    }

    /// The class of operation whose request carries this key, as the pairing finding
    /// names it: the reads state a selection, the writes state what they hand back.
    fn operations(self) -> &'static str {
        match self {
            Self::Select => "read",
            Self::ReturnValues => "write",
        }
    }

    /// The values of this key that bound what the operation hands back to the attributes
    /// the list allows, which is what the pairing finding recommends: for a read, the
    /// selection that returns only the attributes it names; for a write, the values that
    /// hand back nothing or only what the write itself set.
    fn safe_values(self) -> &'static [&'static str] {
        match self {
            Self::Select => &["SPECIFIC_ATTRIBUTES"],
            Self::ReturnValues => &["NONE", "UPDATED_OLD", "UPDATED_NEW"],
        }
    }

    /// What the pairing finding tells the author: ONE sentence pair for the check — what
    /// the unpaired restriction still allows, then the values to bound the missing key to
    /// — with the key, the operations whose request carries it and those values filled in.
    ///
    /// One wording for both sides of the pair, so the finding about a read and the finding
    /// about a write are the same sentence with their own key and values, not two
    /// sentences that could drift apart.
    fn pairing_details(self) -> String {
        format!(
            "Restricting {ATTRIBUTES_KEY} without limiting {key} allows {operations} operations to return the entire item, which can expose attributes outside the allowed list. We recommend that you restrict {key} to {values}.",
            key = self.key(),
            operations = self.operations(),
            values = or_list(self.safe_values()),
        )
    }
}

/// A condition operator, parsed by the crate's own policy engine
/// ([`crate::ops::check_no_new_access::policy::parse_operator`]) rather than by a second
/// list of operator names here: the comparison it performs, whether it is negated and
/// whether it carries the `IfExists` suffix. The set qualifier is removed first, which that
/// engine does not model.
fn parsed_operator(operator: &str) -> Option<(Operator, bool, bool)> {
    crate::ops::check_no_new_access::policy::parse_operator(condition_operator(operator))
}

/// Whether the operator compares the key against the VALUES the clause lists, as opposed
/// to reading whether the key is present at all: only a string comparison can name a value
/// outside the key's set. The comparison ITSELF is the policy engine's
/// ([`Operator::satisfied_by`]), so a string is compared one way in this crate.
fn compares_values(operator: Operator) -> bool {
    matches!(
        operator,
        Operator::StringEquals { .. } | Operator::StringLike
    )
}

/// Whether the clause NAMES values for the key: a comparison that is neither a negation
/// nor a presence test, against at least one value that is not the bare wildcard.
///
/// The `IfExists` spelling still names them — it decides only whether a request carrying
/// nothing for the key is tested at all ([`ConditionTest::requires_the_key`]) — so a
/// restriction written that way is read as the restriction its author meant.
fn bounds_the_key(operator: &str, value: &JsonValue<'_>) -> bool {
    let Some((operator, negated, _)) = parsed_operator(operator) else {
        return false;
    };
    !negated && !matches!(operator, Operator::Null) && narrows_the_value(value)
}

/// A list of values as a sentence names them: `a`, `a or b`, `a, b, or c`.
fn or_list(values: &[&str]) -> String {
    let Some((last, head)) = values.split_last() else {
        return String::new();
    };
    match head {
        [] => (*last).to_string(),
        [only] => format!("{only} or {last}"),
        _ => format!("{}, or {last}", head.join(", ")),
    }
}

/// One string a condition clause lists, with where it is in the document.
#[derive(Debug)]
struct ValueTest {
    value: String,
    location: Location,
}

/// One condition clause: a key tested by an operator against the values it lists.
#[derive(Debug)]
struct ConditionTest {
    /// The condition key as the document spells it. IAM resolves a condition key without
    /// regard to case, so it is compared that way.
    key: String,
    /// The operator as the document spells it, set qualifier and `IfExists` suffix
    /// included.
    operator: String,
    /// The key's own property: what a finding about this clause points at.
    location: Location,
    /// Every string the clause lists. A non-string value lists no string, so it is checked
    /// against no value set.
    values: Vec<ValueTest>,
    /// Whether the clause NAMES values for the key ([`bounds_the_key`]), so it is the
    /// restriction its author meant to write.
    bounds: bool,
}

impl ConditionTest {
    /// Whether this clause tests `key`.
    fn tests(&self, key: &str) -> bool {
        self.key.eq_ignore_ascii_case(key)
    }

    /// Whether the clause is met only by a request that CARRIES the key.
    ///
    /// A plain value comparison is: a request with no value for the key fails it. The
    /// three forms that a request carrying nothing MEETS are not — an `IfExists` operator,
    /// which is skipped entirely when the key is absent, a negated (`…Not…`) comparison,
    /// which a missing key satisfies, and a presence test asking whether the key is absent
    /// (`"true"`). A presence test asking the other way (`"false"`) demands the key like
    /// any comparison does.
    fn requires_the_key(&self) -> bool {
        let Some((operator, negated, if_exists)) = parsed_operator(&self.operator) else {
            // An operator the policy engine does not model says nothing about whether the
            // request has to carry the key, so nothing is reported about it.
            return false;
        };
        if matches!(operator, Operator::Null) {
            return !self.values.is_empty()
                && self
                    .values
                    .iter()
                    .all(|listed| listed.value.trim().eq_ignore_ascii_case(NULL_PRESENT));
        }
        !negated && !if_exists
    }
}

/// The value a presence test carries to demand the key: `{"Null": {"<key>": "false"}}` is
/// met only by a request that carries a value for the key, and `"true"` only by one that
/// carries none.
const NULL_PRESENT: &str = "false";

/// Whether some clause BINDS `key`: names values for it, with an operator every request
/// has to meet — which is what answers a pairing check, since an `IfExists` clause leaves
/// a request carrying no value for the key unbounded.
fn binds(tests: &[ConditionTest], key: &str) -> bool {
    tests
        .iter()
        .any(|test| test.tests(key) && test.bounds && test.requires_the_key())
}

/// The clause that RESTRICTS `key`: names values for it, however the operator treats a
/// request that carries none. This is the restriction a check is written ABOUT, as opposed
/// to the one that answers it.
fn restriction<'t>(tests: &'t [ConditionTest], key: &str) -> Option<&'t ConditionTest> {
    tests.iter().find(|test| test.tests(key) && test.bounds)
}

/// The fine-grained actions one `Action` entry names: every entry of the table its pattern
/// matches, so a wildcard (`dynamodb:*`, `*`) names all of them and a literal action names
/// one.
fn named_actions(entry: &Entry) -> Vec<&'static FineGrainedAction> {
    FINE_GRAINED_ACTIONS
        .iter()
        .filter(|candidate| action_matches(&entry.value, candidate.action))
        .collect()
}

impl Linter<'_> {
    /// Every check over the DynamoDB attribute-level condition keys, for one statement.
    pub(super) fn lint_dynamodb_conditions(
        &mut self,
        statement: &JsonObject<'_>,
        path: &[PathElement],
        effect: Option<&str>,
        actions: &[Entry],
    ) {
        let tests = self.dynamodb_condition_tests(statement, path);
        if tests.is_empty() {
            return;
        }
        self.lint_dynamodb_condition_values(&tests);
        self.lint_dynamodb_condition_actions(&tests, actions);
        self.lint_dynamodb_replace_with_attributes(&tests, actions);
        self.lint_dynamodb_attribute_pairing(&tests, actions, effect);
    }

    /// The statement's condition clauses over the keys these checks are about, each with
    /// its location and the values it lists.
    ///
    /// Only the DynamoDB keys the checks read are collected, so a statement conditioned on
    /// anything else costs one pass over its `Condition` and nothing more. The walk is
    /// held to the same budget as every other loop over the document.
    fn dynamodb_condition_tests(
        &mut self,
        statement: &JsonObject<'_>,
        path: &[PathElement],
    ) -> Vec<ConditionTest> {
        let Some(property) = element(statement, "Condition") else {
            return Vec::new();
        };
        let JsonValue::Object(condition) = &property.value else {
            return Vec::new();
        };
        let doc = self.doc;
        let condition_path = child(path, key("Condition"));
        let mut tests = Vec::new();
        for operator in &condition.properties {
            if !self.keep_going() {
                break;
            }
            let JsonValue::Object(keys) = &operator.value else {
                continue;
            };
            let operator_path = child(&condition_path, key(operator.name.as_str()));
            for clause in &keys.properties {
                if !self.keep_going() {
                    break;
                }
                let name = clause.name.as_str();
                let checked = std::iter::once(ATTRIBUTES_KEY)
                    .chain(ProjectionKey::ALL.iter().map(|pair| pair.key()))
                    .any(|known| name.eq_ignore_ascii_case(known));
                if !checked {
                    continue;
                }
                let clause_path = child(&operator_path, key(name));
                tests.push(ConditionTest {
                    key: name.to_string(),
                    operator: operator.name.as_str().to_string(),
                    location: doc.location(clause_path.clone(), clause.range()),
                    values: self.listed_values(&clause.value, &clause_path),
                    bounds: bounds_the_key(operator.name.as_str(), &clause.value),
                });
            }
        }
        tests
    }

    /// The strings one clause lists, with the location of each: the value itself when the
    /// clause holds a single string, its string elements when it holds an array.
    fn listed_values(&mut self, value: &JsonValue<'_>, path: &[PathElement]) -> Vec<ValueTest> {
        let doc = self.doc;
        match value {
            JsonValue::StringLit(literal) => vec![ValueTest {
                value: literal.value.to_string(),
                location: doc.location(path.to_vec(), value.range()),
            }],
            JsonValue::Array(values) => {
                let mut listed = Vec::new();
                for (position, item) in values.elements.iter().enumerate() {
                    if !self.keep_going() {
                        break;
                    }
                    if let JsonValue::StringLit(literal) = item {
                        listed.push(ValueTest {
                            value: literal.value.to_string(),
                            location: doc.location(child(path, index(position)), item.range()),
                        });
                    }
                }
                listed
            }
            _ => Vec::new(),
        }
    }

    /// A key compared against a value it cannot hold: the condition matches no request, so
    /// the statement it is written in is dead.
    fn lint_dynamodb_condition_values(&mut self, tests: &[ConditionTest]) {
        for test in tests {
            if !self.keep_going() {
                return;
            }
            let Some(pair) = ProjectionKey::ALL
                .iter()
                .find(|pair| test.tests(pair.key()))
                .copied()
            else {
                continue;
            };
            let Some((operator, _, _)) = parsed_operator(&test.operator) else {
                continue;
            };
            // A presence test, or a numeric or date comparison, puts no value of the key
            // against its set: there is nothing to check.
            if !compares_values(operator) {
                continue;
            }
            for listed in &test.values {
                if !self.keep_going() {
                    return;
                }
                // The comparison DIRECTION does not matter here: the finding is about the
                // value, which is not one the key can hold, so no request can carry it —
                // naming it in an allow list admits nothing and naming it in a deny list
                // excludes nothing. The typo is the defect either way.
                if pair
                    .values()
                    .iter()
                    .any(|known| operator.satisfied_by(&listed.value, known))
                {
                    continue;
                }
                self.flag(
                    FINDING_TYPE_ERROR,
                    pair.invalid_value_code(),
                    format!(
                        "The value for {} is not valid. Update {} to one of {}.",
                        pair.key(),
                        listed.value,
                        or_list(pair.values())
                    ),
                    vec![listed.location.clone()],
                );
            }
        }
    }

    /// A key tested on an action whose request never carries it: the clause is never met,
    /// so the statement never applies to that action — a grant that admits nothing and a
    /// deny that blocks nothing.
    fn lint_dynamodb_condition_actions(&mut self, tests: &[ConditionTest], actions: &[Entry]) {
        let doc = self.doc;
        for pair in ProjectionKey::ALL {
            // Only a clause a request has to CARRY the key to meet goes dead when the
            // action never carries it: one that is skipped, or met, by a request without
            // the key is as true there as anywhere.
            let Some(test) = tests
                .iter()
                .find(|test| test.tests(pair.key()) && test.requires_the_key())
            else {
                continue;
            };
            for action in actions {
                if !self.keep_going() {
                    return;
                }
                let named = named_actions(action);
                // An entry that names no fine-grained action at all says nothing about
                // this key: the action may be one of another service's, or one DynamoDB
                // takes no fine-grained condition on.
                if named.is_empty() || named.iter().any(|carrier| pair.carried_by(carrier)) {
                    continue;
                }
                self.flag(
                    FINDING_TYPE_WARNING,
                    DYNAMODB_WRONG_CONDITION_FOR_ACTION,
                    format!(
                        "The {} action does not provide a value for {}, so the condition is never met and the statement has no effect. Use dynamodb:Select with read actions and dynamodb:ReturnValues with write actions.",
                        action.value,
                        pair.key()
                    ),
                    vec![
                        test.location.clone(),
                        doc.location(action.path.clone(), action.range),
                    ],
                );
            }
        }
    }

    /// An attribute list written about an action that replaces the entire item: the list
    /// cannot narrow what such a write touches, so the restriction does nothing.
    fn lint_dynamodb_replace_with_attributes(
        &mut self,
        tests: &[ConditionTest],
        actions: &[Entry],
    ) {
        let doc = self.doc;
        let Some(test) = restriction(tests, ATTRIBUTES_KEY) else {
            return;
        };
        for action in actions {
            if !self.keep_going() {
                return;
            }
            if !named_actions(action)
                .iter()
                .any(|named| named.replaces_item && named.attributes)
            {
                continue;
            }
            self.flag(
                FINDING_TYPE_WARNING,
                DYNAMODB_REPLACE_OPERATION_WITH_ATTRIBUTES,
                format!(
                    "The {} action replaces the entire item, so {ATTRIBUTES_KEY} cannot restrict access at the attribute level. That condition only applies to UpdateItem; use dynamodb:UpdateItem for attribute-level access control.",
                    action.value
                ),
                vec![
                    test.location.clone(),
                    doc.location(action.path.clone(), action.range),
                ],
            );
        }
    }

    /// A GRANT that restricts the attributes without bounding what the operation hands
    /// back: the call stays inside the attribute list, and still returns the whole item
    /// through the member the unpaired key would have bounded.
    fn lint_dynamodb_attribute_pairing(
        &mut self,
        tests: &[ConditionTest],
        actions: &[Entry],
        effect: Option<&str>,
    ) {
        let doc = self.doc;
        if effect != Some(EFFECT_ALLOW) {
            // A deny that restricts the attributes hands nothing back; only a grant can
            // expose an attribute outside the list.
            return;
        }
        let Some(test) = restriction(tests, ATTRIBUTES_KEY) else {
            return;
        };
        let attributes = test.location.clone();
        for pair in ProjectionKey::ALL {
            if !self.keep_going() {
                return;
            }
            // A clause the paired key is BOUND by answers the check; one that leaves a
            // request carrying no value for the key unbounded does not.
            if binds(tests, pair.key()) {
                continue;
            }
            // The actions the statement grants whose request carries BOTH the attribute
            // key and the key that bounds what they hand back: those are the calls the
            // unpaired restriction leaves wide.
            let mut locations = vec![attributes.clone()];
            for action in actions {
                if !self.keep_going() {
                    return;
                }
                if named_actions(action)
                    .iter()
                    .any(|named| named.attributes && pair.carried_by(named))
                {
                    locations.push(doc.location(action.path.clone(), action.range));
                }
            }
            if locations.len() == 1 {
                continue;
            }
            self.flag(
                FINDING_TYPE_SECURITY_WARNING,
                pair.pairing_code(),
                pair.pairing_details(),
                locations,
            );
        }
    }
}
