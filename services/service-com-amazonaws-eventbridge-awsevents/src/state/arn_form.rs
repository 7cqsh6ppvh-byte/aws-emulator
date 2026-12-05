// SPDX-License-Identifier: CC0-1.0

//! The FORM an ARN-valued member of a request has to hold, read BEFORE any lookup.
//!
//! RULE: a member this service documents as holding an ARN is judged on its form
//! first — the value has to be a well-formed ARN, and where the member documents
//! WHICH resource it names, the ARN's resource segment has to name a resource of
//! that kind carrying a name that resource's own modelled grammar admits. A value
//! that fails either half names no resource at all, in this account or any other,
//! so it is a bad REQUEST and is refused as one; it is never answered as a
//! resource that happens not to exist, which would tell a client to create or to
//! retry for a request it can only repair.
//!
//! The form is the SERVICE's check rather than the boundary's because the model
//! expresses almost none of it: `Arn`, `ResourceArn`, `TargetArn` and `RoleArn`
//! are plain `@length 1..1600` strings with no `@pattern` at all, and the one ARN
//! shape that carries a pattern — `EventBusArn`'s
//! `^arn:aws([a-z]|\-)*:events:([a-z]|\d|\-)*:([0-9]{12})?:.+\/.+$`
//! (`smithy_query(query="shape", shape="EventBusArn")`) — constrains neither the
//! resource type nor the length of the name after it, so a request carrying 1600
//! characters of text in such a member reaches a handler.
//!
//! Two refusal sentences, each the one the service states for that member class:
//!
//! * a member constrained by length alone states the family's ARN-format sentence
//!   with the submitted value echoed back
//!   ([`super::invalid_arn_violation`], the EventBridge family's wording, stated
//!   once for the family in `::service_common::arn::not_an_arn_refusal`);
//! * a member whose value is a well-formed ARN that simply addresses the wrong KIND of
//!   resource names the member and the requirement it failed
//!   ([`event_bus_arn_violation`], [`not_a_tagged_resource`]), because nothing about the
//!   value's form is wrong — what is wrong is the kind of ARN it is not.
//!
//! The resource-name grammars are the model's own, read here so that one ARN
//! resolves to one resource whichever member carried it: the name a bus or a rule
//! ARN carries is held to exactly what `CreateEventBus$Name` and `PutRule$Name`
//! would have been held to at the boundary.

/// Longest name an event bus can carry, in characters, and the characters its
/// name is written with.
///
/// `EventBusName` is `@length 1..256` with `@pattern ^[/\.\-_A-Za-z0-9]+$`
/// (`smithy_query(query="shape", shape="EventBusName")`), so no bus of any
/// account has a name outside that grammar and an ARN whose `event-bus/` segment
/// is outside it names no bus.
pub const MAX_EVENT_BUS_NAME_CHARS: usize = 256;

/// Whether `name` is a name an event bus can carry
/// ([`MAX_EVENT_BUS_NAME_CHARS`]).
pub fn is_event_bus_name(name: &str) -> bool {
    let length = name.chars().count();
    (1..=MAX_EVENT_BUS_NAME_CHARS).contains(&length)
        && name
            .chars()
            .all(|character| is_name_character(character) || character == '/')
}

/// Longest name a rule can carry, in characters.
///
/// `RuleName` is `@length 1..64` with `@pattern ^[\.\-_A-Za-z0-9]+$`
/// (`smithy_query(query="shape", shape="RuleName")`) — the same character set as
/// a bus name without the `/`, which is what lets a rule ARN carry its bus and
/// its rule in one resource segment.
pub const MAX_RULE_NAME_CHARS: usize = 64;

/// Whether `name` is a name a rule can carry ([`MAX_RULE_NAME_CHARS`]).
pub fn is_rule_name(name: &str) -> bool {
    let length = name.chars().count();
    (1..=MAX_RULE_NAME_CHARS).contains(&length) && name.chars().all(is_name_character)
}

/// Whether `character` is one the names of this service's resources are written
/// with: an ASCII alphanumeric, or one of the three punctuation characters both
/// name grammars admit.
fn is_name_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_')
}

/// The resource TYPE a rule's ARN names, with the separator its names follow:
/// `arn:…:events:…:rule/<name>` for a rule of the `default` bus and
/// `arn:…:events:…:rule/<bus>/<name>` for any other ([`super::rule_arn`] mints
/// both).
const RULE_RESOURCE: &str = "rule/";

/// Whether an `events` ARN's RESOURCE segment names a rule at all, whatever names
/// it carries.
///
/// The question that tells a rule ARN whose FORM is wrong from a well-formed ARN
/// addressing another resource kind, which this service refuses in different words
/// ([`not_a_tagged_resource`]) — so the two are asked separately, this one first.
pub fn names_a_rule(resource: &str) -> bool {
    resource.starts_with(RULE_RESOURCE)
}

/// The event bus and the rule an `events` ARN's RESOURCE segment names, or `None`
/// when it names no rule that any account could hold.
///
/// A rule name carries no `/` (`RuleName`'s pattern `^[\.\-_A-Za-z0-9]+$`) while a
/// bus name may (a partner bus), so the rule is the text after the LAST separator
/// and the bus is everything between the resource type and it; a resource naming no
/// bus at all is a rule of the account's `default` bus, which is the form this
/// service mints for one. Each half is held to the name its own resource's modelled
/// grammar admits ([`is_rule_name`], [`is_event_bus_name`]), for the reason the
/// module header states.
///
/// The ONE reading of that segment, shared by [`super::parse_tagged_resource`] and
/// so by [`super::rule_named_by_arn`], so no member carrying a rule ARN can admit
/// one another member refuses. Whether the rule EXISTS is the store's answer, never
/// this reading's.
pub fn rule_in_resource(resource: &str) -> Option<(&str, &str)> {
    let path = resource.strip_prefix(RULE_RESOURCE)?;
    let (event_bus_name, name) = match path.rsplit_once('/') {
        Some(split) => split,
        None => (super::DEFAULT_EVENT_BUS_NAME, path),
    };
    (is_event_bus_name(event_bus_name) && is_rule_name(name)).then_some((event_bus_name, name))
}

/// Why `value` is no ARN, or `None` when it is one.
///
/// For a member the model constrains by LENGTH alone: nothing about the resource
/// it names is documented beyond its being an ARN, so the form every ARN shares
/// is the whole check ([`is_well_formed_arn`]).
pub fn arn_form_violation(value: &str) -> Option<String> {
    (!is_well_formed_arn(value)).then(|| super::invalid_arn_violation(value))
}

/// Whether `value` is a well-formed ARN — in every FIELD it carries, not only in the
/// count of them.
///
/// The six fields are read through `::service_common::arn::parse`, this tree's one
/// parse of a caller-supplied ARN: the first field is literally `arn` and the
/// partition, the vendor and the resource are non-empty. The field that parse
/// deliberately leaves to its caller is the ACCOUNT one ([`is_arn_account`]), because
/// what a well-formed account field holds is fixed: an account ID, or nothing at all
/// for a resource no account owns. A value carrying anything else there — a wildcard,
/// a template that was never substituted, a partial id — names no resource of any
/// account, so it is no ARN and is refused as one rather than read as an ARN of some
/// OTHER account, which would answer a caller that mistyped a field with a verdict
/// about access it never asked for.
pub fn is_well_formed_arn(value: &str) -> bool {
    ::service_common::arn::parse(value).is_some_and(|arn| is_arn_account(arn.account))
}

/// Whether an ARN's ACCOUNT field names ONE account, or no account at all.
///
/// Every AWS account is identified by exactly twelve digits
/// (`::service_common::arn::is_account_id`, the one reading of that form), and an ARN
/// of a partition- or Region-global resource leaves the field empty
/// (`arn:aws:s3:::bucket`), which is well formed. Nothing else is a Region's, an
/// account's or a partition's identifier, so nothing else belongs in the field.
fn is_arn_account(account: &str) -> bool {
    account.is_empty() || ::service_common::arn::is_account_id(account)
}

/// What a refusal states for a member documented as the ARN of an EVENT BUS that
/// holds something else: the requirement the submitted value failed.
///
/// The value is not echoed — the member's own name is what a caller has to go
/// back to, and the requirement is the kind of ARN it has to hold.
const MUST_CONTAIN_EVENT_BUS_ARN: &str = "Must contain an event bus ARN.";

/// The whole refusal for such a member, naming the member the request got wrong.
///
/// Stated once and reached from every member documented that way, so
/// `CreateArchive$EventSourceArn` and `StartReplay`'s `ReplayDestination$Arn` —
/// "the ARN of the event bus that sends events to the archive" and "the ARN of
/// the event bus to replay event to" — are refused in the same words.
pub fn event_bus_arn_violation(member: &str) -> String {
    super::parameter_violation(member, MUST_CONTAIN_EVENT_BUS_ARN)
}

/// What a refusal states for a well-formed ARN that addresses no resource a tag of this
/// service can be written to: the member, and what it has to name.
///
/// "In EventBridge, rules and event buses can be tagged" (`TagResource`), so an ARN of
/// another service, or of another resource kind of this one, has nothing wrong with its
/// FORM — it names a resource, just not one of those two — and takes the member-named
/// template rather than the ARN-format one. Reached from the one place a tagging operation
/// reads a `ResourceARN` ([`super::parse_tagged_resource`]), so `TagResource`,
/// `UntagResource` and `ListTagsForResource` state it alike.
pub fn not_a_tagged_resource(arn: &str) -> String {
    super::parameter_violation(
        "ResourceARN",
        &format!("{arn:?} is not the ARN of an EventBridge rule or event bus."),
    )
}

#[cfg(test)]
mod tests {
    //! The two grammars and the ARN form, over a SET of values rather than one.
    //! The same rules are driven through real requests in
    //! `tests/all/malformed_input_refusals.rs`.

    use super::*;

    /// A bus name is admitted exactly within `EventBusName`'s grammar: the
    /// published maximum and one character past it, the published character set
    /// including the `/` a partner bus name is built from, and a character
    /// outside it.
    #[test]
    fn an_event_bus_name_is_the_modelled_grammar() {
        let longest = "b".repeat(MAX_EVENT_BUS_NAME_CHARS);
        let too_long = "b".repeat(MAX_EVENT_BUS_NAME_CHARS + 1);
        let rows: [(&str, &str, bool); 8] = [
            ("one character", "b", true),
            ("the published character set", "a.b-c_D9", true),
            ("a partner bus name", "aws.partner/example.com/1/stream", true),
            ("the published maximum", longest.as_str(), true),
            ("one character past the maximum", too_long.as_str(), false),
            ("the empty name", "", false),
            ("a character outside the set", "bus:one", false),
            ("a space", "bus one", false),
        ];
        for (case, name, expected) in rows {
            let admitted = is_event_bus_name(name);
            assert_eq!(
                admitted, expected,
                "case {case:?}: expected is_event_bus_name to be {expected}, got {admitted}"
            );
        }
    }

    /// A rule name is admitted exactly within `RuleName`'s grammar, which is
    /// shorter than a bus name's and admits no `/`.
    #[test]
    fn a_rule_name_is_the_modelled_grammar() {
        let longest = "r".repeat(MAX_RULE_NAME_CHARS);
        let too_long = "r".repeat(MAX_RULE_NAME_CHARS + 1);
        let rows: [(&str, &str, bool); 7] = [
            ("one character", "r", true),
            ("the published character set", "a.b-c_D9", true),
            ("the published maximum", longest.as_str(), true),
            ("one character past the maximum", too_long.as_str(), false),
            ("the empty name", "", false),
            ("a slash, which only a bus name admits", "bus/rule", false),
            ("a character outside the set", "rule!", false),
        ];
        for (case, name, expected) in rows {
            let admitted = is_rule_name(name);
            assert_eq!(
                admitted, expected,
                "case {case:?}: expected is_rule_name to be {expected}, got {admitted}"
            );
        }
    }

    /// The RESOURCE segment of a rule's ARN is read as exactly the two forms this
    /// service mints one in, each name held to its own grammar — and the bus a
    /// segment naming none is the account's `default` one.
    ///
    /// The whole ARN around it (its fields, its vendor) is the shared parse's, read
    /// through [`super::parse_tagged_resource`] and so through
    /// [`super::rule_named_by_arn`]; this is the segment half alone, which is this
    /// module's.
    #[test]
    fn a_rule_arn_is_the_minted_form() {
        let long_rule = "r".repeat(MAX_RULE_NAME_CHARS);
        let over_long_rule = "r".repeat(MAX_RULE_NAME_CHARS + 1);
        let on_default = format!("rule/{long_rule}");
        let past_the_name = format!("rule/{over_long_rule}");
        // (case, the resource segment, the bus and the rule it names)
        type Row<'r> = (&'r str, &'r str, Option<(&'r str, &'r str)>);
        let rows: [Row; 9] = [
            (
                "a rule of the default bus, which the segment names implicitly",
                "rule/a-rule",
                Some((super::super::DEFAULT_EVENT_BUS_NAME, "a-rule")),
            ),
            (
                "a rule of a named bus",
                "rule/a-bus/a-rule",
                Some(("a-bus", "a-rule")),
            ),
            (
                "a rule of a partner bus, whose name carries separators",
                "rule/aws.partner/example.com/1/a-rule",
                Some(("aws.partner/example.com/1", "a-rule")),
            ),
            (
                "the longest rule name",
                on_default.as_str(),
                Some((super::super::DEFAULT_EVENT_BUS_NAME, long_rule.as_str())),
            ),
            (
                "one character past the rule name's maximum",
                past_the_name.as_str(),
                None,
            ),
            ("an event bus's segment, which names no rule", "event-bus/a-bus", None),
            (
                "an empty bus segment, which no bus can be named",
                "rule//a-rule",
                None,
            ),
            ("the resource type with no name after it", "rule/", None),
            ("a bare rule name, which is no resource segment", "a-rule", None),
        ];
        for (case, resource, expected) in rows {
            let named = rule_in_resource(resource);
            assert_eq!(
                named, expected,
                "case {case:?}: expected rule_in_resource({resource:?}) to be {expected:?}, got \
                 {named:?}"
            );
            assert_eq!(
                names_a_rule(resource),
                resource.starts_with("rule/"),
                "case {case:?}: a segment opening with the rule resource type names a rule, \
                 whatever names it carries"
            );
        }
    }

    /// A member constrained by length alone admits every well-formed ARN and
    /// refuses everything else with the value echoed back.
    #[test]
    fn a_length_only_arn_member_states_the_family_sentence() {
        let admitted: [(&str, &str); 3] = [
            ("a queue", "arn:aws:sqs:eu-west-2:000000000000:q"),
            (
                "a function, whose resource field carries a colon",
                "arn:aws:lambda:us-east-1:000000000000:function:fn",
            ),
            (
                "a partition-global resource, with no Region or account",
                "arn:aws:s3:::bucket/key",
            ),
        ];
        for (case, value) in admitted {
            let refusal = arn_form_violation(value);
            assert!(
                refusal.is_none(),
                "case {case:?}: expected {value} admitted, got {refusal:?}"
            );
        }

        let refused: [(&str, &str); 8] = [
            ("text that is no ARN at all", "q"),
            ("the empty value", ""),
            ("too few fields", "arn:aws:events:us-west-2:000000000000"),
            ("no vendor", "arn:aws::us-west-2:000000000000:event-bus/b"),
            (
                "a wildcard where the account id belongs",
                "arn:aws:ssm:us-west-2:*:automation-definition/restart",
            ),
            (
                "an unsubstituted template where the account id belongs",
                "arn:aws:sqs:us-west-2:${AccountId}:orders",
            ),
            (
                "an account id one digit short",
                "arn:aws:sqs:us-west-2:00000000000:orders",
            ),
            (
                "an account field that is not digits at all",
                "arn:aws:sqs:us-west-2:my-account:orders",
            ),
        ];
        for (case, value) in refused {
            let refusal = arn_form_violation(value);
            assert_eq!(
                refusal.as_deref(),
                Some(super::super::invalid_arn_violation(value).as_str()),
                "case {case:?}: expected the family sentence, got {refusal:?}"
            );
        }
    }
}
