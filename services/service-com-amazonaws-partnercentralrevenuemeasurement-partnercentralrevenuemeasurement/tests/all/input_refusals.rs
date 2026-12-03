// SPDX-License-Identifier: CC0-1.0

//! How this service refuses an input it will not serve, driven over its own
//! `rpcv2Cbor` wire protocol through the same `MultiServiceRouter` the
//! production emulator dispatches with.
//!
//! Two rules are under test, each asserted over a SET of inputs rather than one
//! recorded call:
//!
//! 1. THE MEMBERS A WRITE MUST CARRY. This service requires the `ClientToken`
//!    idempotency token on a mutating request even though the model marks it
//!    optional, and says so in the refusal: the modelled `ValidationException`
//!    (`Reason` = `REQUEST_VALIDATION_FAILED`) with one `FieldList` entry per
//!    omitted member — `Code` = `REQUIRED_FIELD_MISSING`, `Name` the member as
//!    the wire spells it, `Message` = `<Name> is required for mutating
//!    operations`. The summary is the operation's own wording. A request that
//!    DOES carry the token is not refused for it, which is what makes the rule a
//!    rule about the member and not about the operation.
//!
//! 2. A VALUE OUTSIDE A MODELLED CONSTRAINT. The refusal is `400
//!    ValidationException` whose message is the AWS envelope `N validation
//!    error(s) detected: Value '<value>' at '<member path>' failed to satisfy
//!    constraint: <requirement>` — the member path in lowerCamel, the
//!    requirement stated from the trait the value broke, and a `@pattern`
//!    QUOTED WITHOUT the anchors the model wraps a whole-value match in. The
//!    rows span the constraint classes the rule generalises over (enum value
//!    set, `@range` maximum and minimum, `@pattern`, `@length` minimum, and two
//!    violations at once), each published bound is accepted and the value one
//!    past it refused.

use service_com_amazonaws_partnercentralrevenuemeasurement_partnercentralrevenuemeasurement as prm;

use crate::prm_calls::{Answer, Emulator};
use prm::ops::types::{
    CreateRevenueAttributionInput, GetRevenueAttributionInput, ListMarketplaceRevenueSharesInput,
    ListRevenueAttributionsInput, RevenueShareAllocation,
    StartRevenueAttributionAllocationsTaskInput, UpdateRevenueAttributionInput,
    CREATE_REVENUE_ATTRIBUTION_INPUT_SCHEMA,
    GET_REVENUE_ATTRIBUTION_INPUT_SCHEMA, LIST_MARKETPLACE_REVENUE_SHARES_INPUT_SCHEMA,
    LIST_REVENUE_ATTRIBUTIONS_INPUT_SCHEMA,
    START_REVENUE_ATTRIBUTION_ALLOCATIONS_TASK_INPUT_SCHEMA, UPDATE_REVENUE_ATTRIBUTION_INPUT_SCHEMA,
};

/// The catalog every call below works in.
const CATALOG: &str = "Sandbox";

/// A well-formed `RevenueAttributionIdentifier` no catalog holds: the required
/// members of a write are satisfied so the refusal is about the member under
/// test and nothing else.
const SOME_IDENTIFIER: &str = "ra-0f3ab9c7d5e21";

/// The `ValidationExceptionReason` every input refusal of this service carries.
const REQUEST_VALIDATION_FAILED: &str = "REQUEST_VALIDATION_FAILED";

/// The `FieldValidationCode` for a member a write left out.
const REQUIRED_FIELD_MISSING: &str = "REQUIRED_FIELD_MISSING";

/// One well-formed allocation change, so a `StartRevenueAttributionAllocationsTask`
/// request is refused for the member under test and not for its batch.
fn one_change() -> RevenueShareAllocation {
    RevenueShareAllocation {
        action: "CREATE".to_string(),
        entity_type: "OPPORTUNITY".to_string(),
        entity_identifier: "O-9183772".to_string(),
        customer_aws_account_id: "123456789012".to_string(),
        revenue_share_percent: "10.5".to_string(),
        effective_from: "2026-01-01".to_string(),
        effective_until: "2026-01-31".to_string(),
        ..Default::default()
    }
}

/// Assert the refusal a write that omitted `ClientToken` earns: the modelled
/// shape with `summary` as its message and one `FieldList` entry naming the
/// member.
///
/// The modelled error shapes carry no deserializer, so the body is read as the
/// text CBOR writes a string member's value as — which is enough to pin every
/// member of the shape, including the `Message` / `Reason` / `FieldList` keys a
/// client reads them by.
fn assert_client_token_required(answer: &Answer, case: &str, summary: Summary) {
    assert_eq!(
        answer.status, 400,
        "case {case:?}: expected HTTP 400 for a write with no idempotency token, got {} with body \
         {}",
        answer.status,
        answer.render()
    );
    answer.decodable_cbor(case);
    for expected in [
        "ValidationException",
        summary.sentence(),
        REQUEST_VALIDATION_FAILED,
        "Reason",
        "FieldList",
        "ClientToken",
        REQUIRED_FIELD_MISSING,
        "ClientToken is required for mutating operations",
    ] {
        assert!(
            answer.mentions(expected),
            "case {case:?}: expected {expected:?} in the refusal, got {}",
            answer.render()
        );
    }
    if summary == Summary::Bare {
        assert!(
            !answer.mentions("Request validation failed:"),
            "case {case:?}: this operation words the summary without a count, got {}",
            answer.render()
        );
    }
}

/// How an operation words the summary of a field-level refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Summary {
    /// The sentence with no count.
    Bare,
    /// The sentence that counts the `FieldList` entries — here, the one entry.
    OneFieldError,
}

impl Summary {
    fn sentence(self) -> &'static str {
        match self {
            Self::Bare => "Request validation failed",
            Self::OneFieldError => "Request validation failed: 1 field error(s)",
        }
    }
}

/// RULE 1: every mutating operation of the revenue-attribution plane refuses a
/// request that omits `ClientToken`, and none of them refuses one that carries
/// it.
#[tokio::test]
async fn a_write_without_its_idempotency_token_is_refused_naming_the_member() {
    let emulator = Emulator::new();

    // `CreateRevenueAttribution` words the summary without a count.
    let create = |token: Option<&str>| CreateRevenueAttributionInput {
        catalog: CATALOG.to_string(),
        client_token: token.map(str::to_string),
        name: "measured".to_string(),
        tenancy_model: "SINGLE_TENANT".to_string(),
        ..Default::default()
    };
    let answer = emulator
        .call(
            "CreateRevenueAttribution",
            CREATE_REVENUE_ATTRIBUTION_INPUT_SCHEMA,
            &create(None),
        )
        .await;
    assert_client_token_required(&answer, "CreateRevenueAttribution", Summary::Bare);

    // `UpdateRevenueAttribution`, the plane's other write of the resource
    // itself, words it the same way.
    let update = |token: Option<&str>| UpdateRevenueAttributionInput {
        catalog: CATALOG.to_string(),
        client_token: token.map(str::to_string),
        identifier: SOME_IDENTIFIER.to_string(),
        revision: "1".to_string(),
        description: Some("not written".to_string()),
        ..Default::default()
    };
    let answer = emulator
        .call(
            "UpdateRevenueAttribution",
            UPDATE_REVENUE_ATTRIBUTION_INPUT_SCHEMA,
            &update(None),
        )
        .await;
    assert_client_token_required(&answer, "UpdateRevenueAttribution", Summary::Bare);

    // `StartRevenueAttributionAllocationsTask` counts the field errors.
    let start = |token: Option<&str>| StartRevenueAttributionAllocationsTaskInput {
        catalog: CATALOG.to_string(),
        client_token: token.map(str::to_string),
        revenue_attribution_identifier: SOME_IDENTIFIER.to_string(),
        revenue_attribution_revision: "1".to_string(),
        revenue_share_allocations: vec![one_change()],
        ..Default::default()
    };
    let answer = emulator
        .call(
            "StartRevenueAttributionAllocationsTask",
            START_REVENUE_ATTRIBUTION_ALLOCATIONS_TASK_INPUT_SCHEMA,
            &start(None),
        )
        .await;
    assert_client_token_required(
        &answer,
        "StartRevenueAttributionAllocationsTask",
        Summary::OneFieldError,
    );

    // The control: the same three requests WITH the token are not refused for
    // it. Two of them name an attribution the store does not hold, so they are
    // refused `404` instead — which is the point: the write got past the token
    // check.
    let answer = emulator
        .call(
            "CreateRevenueAttribution",
            CREATE_REVENUE_ATTRIBUTION_INPUT_SCHEMA,
            &create(Some("token-create")),
        )
        .await;
    assert_eq!(
        answer.status, 200,
        "case \"CreateRevenueAttribution with a token\": expected the create to be served, got {} \
         with body {}",
        answer.status,
        answer.render()
    );
    for (case, answer) in [
        (
            "UpdateRevenueAttribution with a token",
            emulator
                .call(
                    "UpdateRevenueAttribution",
                    UPDATE_REVENUE_ATTRIBUTION_INPUT_SCHEMA,
                    &update(Some("token-update")),
                )
                .await,
        ),
        (
            "StartRevenueAttributionAllocationsTask with a token",
            emulator
                .call(
                    "StartRevenueAttributionAllocationsTask",
                    START_REVENUE_ATTRIBUTION_ALLOCATIONS_TASK_INPUT_SCHEMA,
                    &start(Some("token-start")),
                )
                .await,
        ),
    ] {
        assert_eq!(
            answer.status, 404,
            "case {case:?}: expected the write to get past the token check and be refused for the \
             attribution it names, got {} with body {}",
            answer.status,
            answer.render()
        );
        assert!(
            !answer.mentions("is required for mutating operations"),
            "case {case:?}: a request carrying the token must not be refused for it, got {}",
            answer.render()
        );
    }
}

/// One clause of the AWS envelope: the value as sent, the member path in
/// lowerCamel, and the requirement the value broke.
fn clause(value: &str, member: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{member}' failed to satisfy constraint: {requirement}")
}

/// Assert a constraint refusal: `400`, the `ValidationException` code, and the
/// whole AWS envelope for one violated constraint.
fn assert_one_violation(answer: &Answer, case: &str, expected_clause: &str) {
    assert_eq!(
        answer.status, 400,
        "case {case:?}: expected HTTP 400 for a value outside its modelled constraint, got {} \
         with body {}",
        answer.status,
        answer.render()
    );
    answer.decodable_cbor(case);
    assert!(
        answer.mentions("ValidationException"),
        "case {case:?}: expected the ValidationException code, got {}",
        answer.render()
    );
    let expected = format!("1 validation error detected: {expected_clause}");
    assert!(
        answer.mentions(&expected),
        "case {case:?}: expected the message {expected:?}, got {}",
        answer.render()
    );
}

/// RULE 2: a value outside a modelled constraint is refused with the AWS
/// envelope, one row per constraint class.
#[tokio::test]
async fn a_value_outside_its_modelled_constraint_is_refused_with_the_aws_envelope() {
    let emulator = Emulator::new();

    // An enum value set, listed in the order this SERVICE publishes it: the
    // recorded refusal lists `SINGLE_TENANT` first where the schema presents
    // `MULTI_TENANT` first (`smithy_query(query="shape", shape="TenancyModel")`
    // -> [MULTI_TENANT, SINGLE_TENANT]).
    let answer = emulator
        .call(
            "CreateRevenueAttribution",
            CREATE_REVENUE_ATTRIBUTION_INPUT_SCHEMA,
            &CreateRevenueAttributionInput {
                catalog: CATALOG.to_string(),
                client_token: Some("token-enum".to_string()),
                name: "measured".to_string(),
                tenancy_model: "SHARED_TENANT".to_string(),
                ..Default::default()
            },
        )
        .await;
    assert_one_violation(
        &answer,
        "TenancyModel outside its value set",
        &clause(
            "SHARED_TENANT",
            "tenancyModel",
            "Member must satisfy enum value set: [SINGLE_TENANT, MULTI_TENANT]",
        ),
    );

    // The same class on a member the issue did not cite: `Catalog`, whose enum
    // declares [AWS, Sandbox].
    let answer = emulator
        .call(
            "ListRevenueAttributions",
            LIST_REVENUE_ATTRIBUTIONS_INPUT_SCHEMA,
            &ListRevenueAttributionsInput {
                catalog: "Playground".to_string(),
                ..Default::default()
            },
        )
        .await;
    assert_one_violation(
        &answer,
        "Catalog outside its value set",
        &clause(
            "Playground",
            "catalog",
            "Member must satisfy enum value set: [AWS, Sandbox]",
        ),
    );

    // A `@pattern`, quoted WITHOUT the anchors the model wraps it in
    // (`RevisionToken`: `^[1-9][0-9]*$`).
    let answer = emulator
        .call(
            "StartRevenueAttributionAllocationsTask",
            START_REVENUE_ATTRIBUTION_ALLOCATIONS_TASK_INPUT_SCHEMA,
            &StartRevenueAttributionAllocationsTaskInput {
                catalog: CATALOG.to_string(),
                client_token: Some("token-pattern".to_string()),
                revenue_attribution_identifier: SOME_IDENTIFIER.to_string(),
                revenue_attribution_revision: "0".to_string(),
                revenue_share_allocations: vec![one_change()],
                ..Default::default()
            },
        )
        .await;
    assert_one_violation(
        &answer,
        "RevenueAttributionRevision outside its pattern",
        &clause(
            "0",
            "revenueAttributionRevision",
            "Member must satisfy regular expression pattern: [1-9][0-9]*",
        ),
    );
    assert!(
        !answer.mentions("^[1-9][0-9]*$"),
        "case \"RevenueAttributionRevision outside its pattern\": the quoted pattern must carry \
         no anchors, got {}",
        answer.render()
    );
}

/// RULE 2, the bound half: `MaxResults` is accepted at each published bound and
/// refused one past it, on BOTH paginated list operations that declare the same
/// `@range(min: 1, max: 100)` (`smithy_query(query="operation",
/// operation="ListRevenueAttributions,ListMarketplaceRevenueShares")`).
#[tokio::test]
async fn a_page_size_is_accepted_at_its_bounds_and_refused_past_them() {
    let emulator = Emulator::new();
    // (the value, the requirement it breaks, or None when it is inside the range)
    let rows: [(i32, Option<&str>); 4] = [
        (1, None),
        (100, None),
        (0, Some("Member must have value greater than or equal to 1")),
        (101, Some("Member must have value less than or equal to 100")),
    ];
    for (requested, requirement) in rows {
        let attributions = emulator
            .call(
                "ListRevenueAttributions",
                LIST_REVENUE_ATTRIBUTIONS_INPUT_SCHEMA,
                &ListRevenueAttributionsInput {
                    catalog: CATALOG.to_string(),
                    max_results: Some(requested),
                    ..Default::default()
                },
            )
            .await;
        let shares = emulator
            .call(
                "ListMarketplaceRevenueShares",
                LIST_MARKETPLACE_REVENUE_SHARES_INPUT_SCHEMA,
                &ListMarketplaceRevenueSharesInput {
                    catalog: CATALOG.to_string(),
                    max_results: Some(requested),
                    ..Default::default()
                },
            )
            .await;
        for (operation, answer) in [
            ("ListRevenueAttributions", &attributions),
            ("ListMarketplaceRevenueShares", &shares),
        ] {
            let case = format!("{operation} with MaxResults {requested}");
            match requirement {
                None => {
                    assert_eq!(
                        answer.status, 200,
                        "case {case:?}: a page size at a published bound is served, got {} with \
                         body {}",
                        answer.status,
                        answer.render()
                    );
                }
                Some(requirement) => assert_one_violation(
                    answer,
                    &case,
                    &clause(&requested.to_string(), "maxResults", requirement),
                ),
            }
        }
    }
}

/// RULE 2, the several-violations half: a value that breaks TWO of one member's
/// constraints is stated as both clauses under the counted prefix. The two
/// clauses are reported in either order, so only their presence is asserted.
#[tokio::test]
async fn a_value_breaking_two_constraints_states_both_clauses() {
    let emulator = Emulator::new();
    // 15 characters, so it breaks `RevenueAttributionIdentifier`'s `@length`
    // minimum of 16 as well as its `@pattern`.
    let malformed = "ra-NOT-VALID-ID";
    let answer = emulator
        .call(
            "GetRevenueAttribution",
            GET_REVENUE_ATTRIBUTION_INPUT_SCHEMA,
            &GetRevenueAttributionInput {
                catalog: CATALOG.to_string(),
                identifier: malformed.to_string(),
                ..Default::default()
            },
        )
        .await;
    let case = "an identifier that is both too short and off-pattern";
    assert_eq!(
        answer.status, 400,
        "case {case:?}: expected HTTP 400, got {} with body {}",
        answer.status,
        answer.render()
    );
    answer.decodable_cbor(case);
    assert!(
        answer.mentions("2 validation errors detected: "),
        "case {case:?}: expected the counted prefix for two violations, got {}",
        answer.render()
    );
    for requirement in [
        "Member must have length greater than or equal to 16",
        "Member must satisfy regular expression pattern: (arn:[a-z-]+:partnercentral:[a-z0-9-]+:\
         [0-9]{12}:catalog/[a-zA-Z]+/revenue-attribution/ra-[a-z0-9]{13}|ra-[a-z0-9]{13})",
    ] {
        let expected = clause(malformed, "identifier", requirement);
        assert!(
            answer.mentions(&expected),
            "case {case:?}: expected the clause {expected:?}, got {}",
            answer.render()
        );
    }
}
