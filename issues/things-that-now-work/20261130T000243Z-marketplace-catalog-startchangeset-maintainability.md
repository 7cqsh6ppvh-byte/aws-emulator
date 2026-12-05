Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: ea703292553ebadae1657edb64184dda9e3baf6e

# DetailSyntax::Digits discards its digit count, duplicating the 12-digit rule in DetailContract::length

_Filed: 2026-11-30T00:02:43Z_
_Operation: StartChangeSet | Class: maintainability_

> _Note: this issue was identified against the code base at commit `ea703292553ebadae1657edb64184dda9e3baf6e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The details-member contract machinery states the account-id rule twice, and one of the two copies is dead.

`DetailContract` judges a submitted details value with two independent halves: `length: (min, max)` (checked in `admits_text`) and `syntax: &[DetailSyntax]` (each form's `admits`). For account-id members the crate declares BOTH halves from the same constant `ACCOUNT_ID_DIGITS = 12`: `length: (ACCOUNT_ID_DIGITS, ACCOUNT_ID_DIGITS)` and `syntax: &[DetailSyntax::Digits(ACCOUNT_ID_DIGITS)]`.

But `DetailSyntax::admits` destructures the variant as `Digits(_)` and throws the count away: it accepts ANY non-empty run of ASCII digits. So the "exactly twelve digits" half of the rule is enforced only by `length`, while `DetailSyntax::pattern()` still renders `^\d{12}$` into the refusal message that quotes the rule back to the caller. The two copies have therefore already drifted: the variant carries a parameter that only the message uses, never the check.

There is no behavioural impact today, because `ACCOUNT_ID` is the only contract that uses `Digits` and its `length` pair restates the same 12. That is exactly what makes this a maintainability defect rather than a behaviour one: the count can be changed in one copy (or a new contract can pair `Digits(n)` with a wider `length`) and the predicate will silently stop enforcing the pattern it advertises.

Fix direction: have `Digits(count)` enforce its own count in `admits` (or drop the parameter and let `pattern()` read the length), leaving every response and every existing test unchanged.

## Evidence

The rule the variant claims to implement — services/service-com-amazonaws-marketplacecatalog-awsmpseymour/src/state.rs:2868-2870:

    /// `^\d{12}$`, the pattern of every account-id member: exactly that many
    /// digits, the count being the `@length` of the shape that declares it.
    Digits(usize),

The code under that comment — state.rs:2888-2892:

    fn admits(self, value: &str) -> bool {
        match self {
            Self::OneLine => !value.is_empty() && !value.chars().any(is_line_break),
            Self::NonBlankStart => value.chars().next().is_some_and(|c| !c.is_whitespace()),
            Self::Digits(_) => !value.is_empty() && value.chars().all(|c| c.is_ascii_digit()),

The count IS used where the rule is only QUOTED, not checked — state.rs:2911:

            Self::Digits(count) => format!(r"^\d{{{count}}}$"),

The second, live copy of the same 12 — state.rs:3104-3115:

    /// The contract of a member targeting an account id: `@length(12, 12)` and
    /// `^\d{12}$`.
    const ACCOUNT_ID: DetailContract = DetailContract {
        values: &[],
        length: (ACCOUNT_ID_DIGITS, ACCOUNT_ID_DIGITS),
        syntax: &[DetailSyntax::Digits(ACCOUNT_ID_DIGITS)],
        items: None,
    };
    /// The `@length(12, 12)` of every account-id member, which is also the count
    /// its `^\d{12}$` states.
    const ACCOUNT_ID_DIGITS: usize = 12;

...and the only place the count can still bite — state.rs:2997-3003:

    fn admits_text(&self, value: &str) -> bool {
        ...
        let (min, max) = self.length;
        (min..=max).contains(&value.chars().count())
            && self.syntax.iter().all(|form| form.admits(value))

The model confirms the two halves are one rule: `smithy_query(query="shape", shape="ResaleAuthorizationSummary")` gives `ManufacturerAccountId` / `ResellerAccountID` / `IssuerAccountId` as `"length": {"min": 12, "max": 12}, "pattern": "^\\d{12}$"`.

Existing coverage that must stay green and proves the fix is behaviour-preserving:
- services/service-com-amazonaws-marketplacecatalog-awsmpseymour/tests/all/summary_member_contracts.rs:517-534 — "a manufacturer account id of 11 digits", "a reseller account id of 13 digits", "an issuer account id that is not all digits" (the 11/13-digit rows are caught today by `length` alone).
- summary_member_contracts.rs:735-766 — "every member of a resale authorization's summary" accepts and reports the 12-digit values `"111122223333"` / `"444455556666"` / `"777788889999"`.
- tests/all/entity_type_projections.rs:983-1009 — the same 12-digit values reported through `ListEntities`.

## Steps to Reproduce

1. Read services/service-com-amazonaws-marketplacecatalog-awsmpseymour/src/state.rs:2868-2870 — the `Digits(usize)` variant documents "exactly that many digits".
2. Read state.rs:2892 — `Self::Digits(_)` drops the count and admits any non-empty digit run, so the variant enforces nothing about the count.
3. Read state.rs:2911 — `pattern()` DOES use the count, so a refusal quotes `^\d{12}$` as the rule the predicate never checked.
4. Read state.rs:3106-3115 — `ACCOUNT_ID` passes the same `ACCOUNT_ID_DIGITS` to BOTH `length` and `Digits`, so the count is stated twice and enforced once (state.rs:3001-3003 shows `length` is the half that still enforces it).
5. Confirm no response changes when the count is enforced in `Digits::admits`: summary_member_contracts.rs:517-534 already refuses 11- and 13-digit values, and summary_member_contracts.rs:741-751 / entity_type_projections.rs:983-993 submit only 12-digit values.
