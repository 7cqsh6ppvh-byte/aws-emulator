// SPDX-License-Identifier: CC0-1.0

//! Whether a context key the simulated request supplies NO value for is one the simulation
//! reports as MISSING, over the condition operators that settle a clause on the absence
//! itself.
//!
//! RULE: `MissingContextValues` names "a list of context keys that are required by the
//! included input policies but that were not provided by one of the input parameters"
//! (`EvaluationResult$MissingContextValues`, and the same sentence on
//! `ResourceSpecificResult$MissingContextValues`) — so a key the request left out is reported
//! only while a VALUE for it is what the simulation still wants: a clause the absence itself
//! settles required nothing and names no key, whereas one the absence falsifies, and one no
//! value settles at all, both do. IAM's own readings of a key with no value are what settles
//! which is which: "if the condition key is present in the request context, process the key
//! as specified in the policy; if the key is not present, evaluate the condition element as
//! true" (every `…IfExists` spelling), "if the key is not present … a negated condition
//! operator returns true" (the `…Not…` spellings, where the positive sibling is false),
//! `ForAllValues:` "returns true if there are no request values" while `ForAnyValue:` returns
//! false, and `Null` asking whether the key is present at all.
//!
//! The suite is a TABLE whose rows differ along what the rule generalises over: the operator
//! FAMILY the clause is written in (string, ARN, numeric, date, address, boolean, existence),
//! whether that operator is the negated or the positive spelling of its comparison, whether
//! it carries IAM's `IfExists` suffix, which set qualifier it is written under, whether this
//! evaluation decides the operator at all, and whether the request supplies a value for the
//! key — in which case the comparison, and not the absence, settles the clause. The operator
//! names are AWS's published condition operators (IAM User Guide,
//! `reference_policies_elements_condition_operators`); the recorded case is one row of the
//! first group.
//!
//! Each row's `Deny` is read beside an unconditioned `Allow` of the same pair, so the
//! clause's reading is visible in the decision as well as in the report: the deny applies
//! exactly where the clause holds.
//!
//! The awsQuery harness is `tests/all/user_lifecycle.rs`'s, the request builder and the
//! decision values are `tests/all/policy_simulation.rs`'s, the split of a result into its own
//! members and its per-resource ones `tests/all/simulated_resource_policy.rs`'s and the
//! reader of a reported key list `tests/all/simulated_required_context_keys.rs`'s, so every
//! simulation suite reads a report one way.

use crate::policy_simulation::{principal, simulate, ALLOWED, EXPLICIT_DENY};
use crate::simulated_required_context_keys::missing_keys;
use crate::simulated_resource_policy::parts;
use crate::user_lifecycle::{element, router};

/// The action every row simulates — a read of one S3 object, which IS published with a
/// resource type, so a pair naming one object is a request that action could have been made
/// as.
const ACTION: &str = "s3:GetObject";

/// The resource every row simulates that action on. "You can simulate resources that don't
/// exist in your account" (`SimulatePrincipalPolicy`), so it is never created anywhere.
const RESOURCE: &str = "arn:aws:s3:::audit-reports/q1.csv";

/// The keys the clauses below test, one per operator family, none of which a simulation
/// carries a value for unless its `ContextEntries` supply one.
const VPCE_KEY: &str = "aws:SourceVpce";
const ACCESS_POINT_KEY: &str = "s3:DataAccessPointArn";
const MAX_KEYS_KEY: &str = "s3:max-keys";
const TIME_KEY: &str = "aws:CurrentTime";
const ADDRESS_KEY: &str = "aws:SourceIp";
const TRANSPORT_KEY: &str = "aws:SecureTransport";

/// The value the string clauses state for [`VPCE_KEY`].
const VPCE_VALUE: &str = "vpce-0abc";

/// One row: the `Condition` the `Deny` carries, the value the request supplies for the key
/// that clause tests, the decision the pair must be reported with and the keys the report
/// must name.
struct Clause {
    case: &'static str,
    /// The `Condition` element of the `Deny` on the simulated pair.
    condition: &'static str,
    /// The `(key, value)` the request supplies in `ContextEntries`, when it supplies one.
    supplied: Option<(&'static str, &'static str)>,
    /// The decision reported for the simulated pair: the deny applies exactly where its
    /// clause holds, and stands where nothing could decide the clause.
    decision: &'static str,
    /// The keys the report must name — the ones a value is still wanted for.
    missing: &'static [&'static str],
}

const CLAUSES: &[Clause] = &[
    // The absence SATISFIES the clause: the deny applies, and nothing was missing to decide
    // it.
    Clause {
        case: "a negated string comparison",
        condition: r#"{"StringNotEquals":{"aws:SourceVpce":"vpce-0abc"}}"#,
        supplied: None,
        decision: EXPLICIT_DENY,
        missing: &[],
    },
    Clause {
        case: "a negated case-insensitive string comparison",
        condition: r#"{"StringNotEqualsIgnoreCase":{"aws:SourceVpce":"VPCE-0ABC"}}"#,
        supplied: None,
        decision: EXPLICIT_DENY,
        missing: &[],
    },
    Clause {
        case: "a negated string pattern",
        condition: r#"{"StringNotLike":{"aws:SourceVpce":"vpce-0*"}}"#,
        supplied: None,
        decision: EXPLICIT_DENY,
        missing: &[],
    },
    Clause {
        case: "a negated ARN comparison",
        condition: r#"{"ArnNotEquals":{"s3:DataAccessPointArn":"arn:aws:s3:us-west-2:000000000000:accesspoint/reports"}}"#,
        supplied: None,
        decision: EXPLICIT_DENY,
        missing: &[],
    },
    Clause {
        case: "a negated ARN pattern",
        condition: r#"{"ArnNotLike":{"s3:DataAccessPointArn":"arn:aws:s3:*:*:accesspoint/*"}}"#,
        supplied: None,
        decision: EXPLICIT_DENY,
        missing: &[],
    },
    Clause {
        case: "a negated numeric comparison",
        condition: r#"{"NumericNotEquals":{"s3:max-keys":"100"}}"#,
        supplied: None,
        decision: EXPLICIT_DENY,
        missing: &[],
    },
    Clause {
        case: "a negated date comparison",
        condition: r#"{"DateNotEquals":{"aws:CurrentTime":"2026-01-01T00:00:00Z"}}"#,
        supplied: None,
        decision: EXPLICIT_DENY,
        missing: &[],
    },
    Clause {
        case: "a negated address comparison",
        condition: r#"{"NotIpAddress":{"aws:SourceIp":"10.0.0.0/8"}}"#,
        supplied: None,
        decision: EXPLICIT_DENY,
        missing: &[],
    },
    Clause {
        case: "a positive string comparison under the IfExists suffix",
        condition: r#"{"StringEqualsIfExists":{"aws:SourceVpce":"vpce-0abc"}}"#,
        supplied: None,
        decision: EXPLICIT_DENY,
        missing: &[],
    },
    Clause {
        case: "a boolean comparison under the IfExists suffix",
        condition: r#"{"BoolIfExists":{"aws:SecureTransport":"true"}}"#,
        supplied: None,
        decision: EXPLICIT_DENY,
        missing: &[],
    },
    Clause {
        case: "a numeric comparison under the IfExists suffix",
        condition: r#"{"NumericLessThanIfExists":{"s3:max-keys":"100"}}"#,
        supplied: None,
        decision: EXPLICIT_DENY,
        missing: &[],
    },
    Clause {
        case: "an existence clause asserting the key is absent",
        condition: r#"{"Null":{"aws:SourceVpce":"true"}}"#,
        supplied: None,
        decision: EXPLICIT_DENY,
        missing: &[],
    },
    Clause {
        case: "a comparison over every value of the key, of which there are none",
        condition: r#"{"ForAllValues:StringEquals":{"aws:SourceVpce":"vpce-0abc"}}"#,
        supplied: None,
        decision: EXPLICIT_DENY,
        missing: &[],
    },
    // The absence FALSIFIES the clause: the deny does not apply, and a value is what would
    // have settled the clause the other way.
    Clause {
        case: "a positive string comparison",
        condition: r#"{"StringEquals":{"aws:SourceVpce":"vpce-0abc"}}"#,
        supplied: None,
        decision: ALLOWED,
        missing: &[VPCE_KEY],
    },
    Clause {
        case: "a positive string pattern",
        condition: r#"{"StringLike":{"aws:SourceVpce":"vpce-0*"}}"#,
        supplied: None,
        decision: ALLOWED,
        missing: &[VPCE_KEY],
    },
    Clause {
        case: "a positive ARN comparison",
        condition: r#"{"ArnEquals":{"s3:DataAccessPointArn":"arn:aws:s3:us-west-2:000000000000:accesspoint/reports"}}"#,
        supplied: None,
        decision: ALLOWED,
        missing: &[ACCESS_POINT_KEY],
    },
    Clause {
        case: "a positive numeric comparison",
        condition: r#"{"NumericEquals":{"s3:max-keys":"100"}}"#,
        supplied: None,
        decision: ALLOWED,
        missing: &[MAX_KEYS_KEY],
    },
    Clause {
        case: "a positive date comparison",
        condition: r#"{"DateGreaterThan":{"aws:CurrentTime":"2026-01-01T00:00:00Z"}}"#,
        supplied: None,
        decision: ALLOWED,
        missing: &[TIME_KEY],
    },
    Clause {
        case: "a positive address comparison",
        condition: r#"{"IpAddress":{"aws:SourceIp":"10.0.0.0/8"}}"#,
        supplied: None,
        decision: ALLOWED,
        missing: &[ADDRESS_KEY],
    },
    Clause {
        case: "a positive boolean comparison",
        condition: r#"{"Bool":{"aws:SecureTransport":"true"}}"#,
        supplied: None,
        decision: ALLOWED,
        missing: &[TRANSPORT_KEY],
    },
    Clause {
        case: "an existence clause asserting the key is present",
        condition: r#"{"Null":{"aws:SourceVpce":"false"}}"#,
        supplied: None,
        decision: ALLOWED,
        missing: &[VPCE_KEY],
    },
    Clause {
        case: "a comparison over any value of the key, of which there are none",
        condition: r#"{"ForAnyValue:StringEquals":{"aws:SourceVpce":"vpce-0abc"}}"#,
        supplied: None,
        decision: ALLOWED,
        missing: &[VPCE_KEY],
    },
    // The absence settles NOTHING, because no reading of the operator is available: the deny
    // stands, and the value remains one the simulation wants.
    Clause {
        case: "an operator this evaluation does not decide",
        condition: r#"{"BinaryEquals":{"aws:SourceVpce":"dnBjZS0wYWJj"}}"#,
        supplied: None,
        decision: EXPLICIT_DENY,
        missing: &[VPCE_KEY],
    },
    Clause {
        case: "the one suffix spelling that names no operator",
        condition: r#"{"NullIfExists":{"aws:SourceVpce":"true"}}"#,
        supplied: None,
        decision: EXPLICIT_DENY,
        missing: &[VPCE_KEY],
    },
    // A value SUPPLIED: the comparison settles the clause, so the absence rule decides
    // nothing and no key is wanted whichever way the comparison goes.
    Clause {
        case: "a negated comparison with the value it names supplied",
        condition: r#"{"StringNotEquals":{"aws:SourceVpce":"vpce-0abc"}}"#,
        supplied: Some((VPCE_KEY, VPCE_VALUE)),
        decision: ALLOWED,
        missing: &[],
    },
    Clause {
        case: "a positive comparison with the value it names supplied",
        condition: r#"{"StringEquals":{"aws:SourceVpce":"vpce-0abc"}}"#,
        supplied: Some((VPCE_KEY, VPCE_VALUE)),
        decision: EXPLICIT_DENY,
        missing: &[],
    },
    Clause {
        case: "a positive comparison with another value supplied",
        condition: r#"{"StringEquals":{"aws:SourceVpce":"vpce-0abc"}}"#,
        supplied: Some((VPCE_KEY, "vpce-0def")),
        decision: ALLOWED,
        missing: &[],
    },
];

/// RULE: a key the request supplies no value for is reported as missing only where a value is
/// still wanted — the clause testing it is one the absence falsifies, or one nothing can
/// decide — and never where the absence itself settled the clause, whichever operator family
/// that clause is written in.
#[tokio::test]
async fn a_key_whose_absence_settled_its_clause_is_not_reported_missing() {
    let router = router();

    for (row, case) in CLAUSES.iter().enumerate() {
        let allow = format!(
            r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"Allow","Action":"{ACTION}","Resource":"{RESOURCE}"}}]}}"#
        );
        let deny = format!(
            r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"Deny","Action":"{ACTION}","Resource":"{RESOURCE}","Condition":{}}}]}}"#,
            case.condition
        );
        let arn = principal(
            &router,
            case.case,
            &format!("absent-key-{row}"),
            &[("allow", allow.as_str()), ("deny-conditioned", deny.as_str())],
        )
        .await;

        let mut extra: Vec<(String, String)> = Vec::new();
        if let Some((key, value)) = case.supplied {
            extra.push((
                "ContextEntries.member.1.ContextKeyName".to_string(),
                key.to_string(),
            ));
            extra.push((
                "ContextEntries.member.1.ContextKeyValues.member.1".to_string(),
                value.to_string(),
            ));
            extra.push((
                "ContextEntries.member.1.ContextKeyType".to_string(),
                "string".to_string(),
            ));
        }
        let (status, body) = simulate(&router, &arn, &[ACTION], &[RESOURCE], &extra).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected 200, got {status}: {body}",
            case.case
        );
        let (own, per_resource) = parts(&body);
        assert_eq!(
            element(own, "EvalDecision"),
            case.decision,
            "case {:?}: expected the decision {:?}, got {body}",
            case.case,
            case.decision
        );
        let expected: Vec<String> = case.missing.iter().map(|key| (*key).to_string()).collect();
        let reported = missing_keys(per_resource);
        assert_eq!(
            reported, expected,
            "case {:?}: expected the resource's own result to name {expected:?}, got \
             {reported:?}: {body}",
            case.case
        );
        // The action's own result names the keys its decision still wants, so a pair the
        // documents granted names none there.
        let expected_own: Vec<String> = if case.decision == ALLOWED {
            Vec::new()
        } else {
            expected.clone()
        };
        let reported_own = missing_keys(own);
        assert_eq!(
            reported_own, expected_own,
            "case {:?}: expected the action's own result to name {expected_own:?}, got \
             {reported_own:?}: {body}",
            case.case
        );
    }
}
