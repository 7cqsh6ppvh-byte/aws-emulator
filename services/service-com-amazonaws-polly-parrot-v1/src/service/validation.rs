// SPDX-License-Identifier: CC0-1.0

//! The accepted value set this service STATES when it refuses a value outside an
//! enumerated member — and, for the one member whose accepted domain is not that set, what
//! it accepts.
//!
//! RULE: a request-shape refusal states an enumerated member's accepted values as the
//! SERVICE publishes that enum's set — its own membership, in its own fixed order —
//! which is a property of the service and not of the order the model happens to
//! declare that enum's members in. The set is a per-service constant: nothing in the
//! request and nothing in the store varies it, and an enum is recognised by its value
//! SET rather than by the member that carried the rejected value, so every member
//! targeting one enum — of any operation, at any depth, body-bound, query-bound or
//! header-bound — states that enum's set alike.
//!
//! Only the DATA is this crate's: [`STATED_LANGUAGE_CODE_VALUES`],
//! [`STATED_TASK_STATUS_VALUES`] and the table they sit
//! in. The restatement itself, the clause and the envelope all come from the shared home
//! for boundary-refusal wording ([`service_common::validation_message`]) and from the
//! framework underneath it, so this service cannot word a constraint differently from
//! any other.
//!
//! Which values the service ACCEPTS is a different question: a set this service publishes
//! a statement of may list fewer values than the model declares — that is what Amazon
//! Polly's own refusal does — and listing a value is not what makes it acceptable. For
//! `LanguageCode` the accepted domain is WIDER than the model's enum as well, so the
//! member is judged here rather than by the boundary walk ([`accepts_language_code`] and
//! [`refused_language_code`], reached from every operation that takes the member).
//!
//! Two paths reach this module, so a header-bound member and a body member state one
//! enum's set identically — both from the VIOLATIONS the framework reports, never from a
//! sentence already written:
//!
//! * [`stated_refusal`], from [`crate::service::EmulatedService::override_refusal`] —
//!   every operation whose request the framework's own boundary walks; and
//! * [`stated_envelope`], from the one hand-authored operation, which reads its own
//!   request through the shared reader
//!   ([`service_common::event_stream::read_request`]) and is handed the same violations.

use service_common::validation_message::{in_stated_enum_order, StatedEnumValueSets};
use smithy_server_runtime::{Refusal, Refused, Violation, ViolationKind};

use crate::ops::types::{LANGUAGE_CODE_VALUES, TASK_STATUS_VALUES};

/// The error code this service answers a request-shape refusal with.
///
/// It is the code the framework's own boundary names for one, kept here so restating
/// the message cannot change the code a client branches on.
const REQUEST_VALIDATION_ERROR_CODE: &str = "ValidationException";

/// The accepted languages Amazon Polly STATES when it refuses a value outside the
/// `LanguageCode` enum, in the order it states them in.
///
/// OBSERVED: the bracketed list of the `ValidationException` a `LanguageCode` outside
/// the enum earns (recorded trace
/// `polly.synthesize-speech-language-not-supported-error`). It is the service's own
/// published set, so it is neither sorted nor in the model's declaration order, and it
/// is not the set the model declares: the model also declares `en-SG`
/// (`smithy_query(query="shape",shape="LanguageCode")`), which this message does not
/// list. Every value here IS one the model declares, which the suite checks — a
/// statement that advertised a value the member would refuse would be worse than the
/// declaration order it replaces.
pub const STATED_LANGUAGE_CODE_VALUES: [&str; 41] = [
    "en-IE", "ar-AE", "en-US", "fr-BE", "en-IN", "es-MX", "en-ZA", "tr-TR", "ru-RU", "ro-RO",
    "pt-PT", "pl-PL", "nl-NL", "it-IT", "is-IS", "fr-FR", "fi-FI", "es-ES", "de-DE", "yue-CN",
    "ko-KR", "en-NZ", "en-GB-WLS", "hi-IN", "de-CH", "arb", "nl-BE", "cy-GB", "cs-CZ", "cmn-CN",
    "da-DK", "en-AU", "pt-BR", "nb-NO", "sv-SE", "ja-JP", "es-US", "ca-ES", "fr-CA", "en-GB",
    "de-AT",
];

/// The task statuses Amazon Polly STATES when it refuses a value outside the
/// `TaskStatus` enum, in the order it states them in.
///
/// OBSERVED: the bracketed list of the `ValidationException` a synthesis-task `Status`
/// filter outside the enum earns (recorded traces
/// `polly-list-speech-synthesis-tasks-filter-rejected` and
/// `polly-list-speech-synthesis-tasks-paging-rejected`). Like every stated set it is the
/// service's own: neither sorted nor the order the model declares the enum in
/// (`smithy_query(query="shape", shape="TaskStatus")` declares
/// `scheduled, inProgress, completed, failed`), and every value in it is one the model
/// declares, which the suite checks.
pub const STATED_TASK_STATUS_VALUES: [&str; 4] = ["completed", "scheduled", "inProgress", "failed"];

/// Every enum this service publishes its own statement of the value set for, keyed by
/// the set the MODEL declares for that enum (`crate::ops::types::*_VALUES`).
///
/// One row per enum whose stated set is known to differ from the declared one. An enum
/// absent from this table is stated as the model declares it, because this service has
/// shown no other statement of it.
pub const STATED_ENUM_VALUE_SETS: &StatedEnumValueSets<'static> = &[
    (LANGUAGE_CODE_VALUES, &STATED_LANGUAGE_CODE_VALUES),
    (TASK_STATUS_VALUES, &STATED_TASK_STATUS_VALUES),
];

/// One violation as THIS SERVICE states it: an enum value set replaced by the service's
/// own statement of that set.
///
/// Every other violation kind — and an enum this service publishes no statement of —
/// comes back unchanged, which is what [`stated_refusal`] reads to decide whether to
/// reword at all.
pub fn as_this_service_states_it(violation: &Violation) -> Violation {
    in_stated_enum_order(violation, STATED_ENUM_VALUE_SETS)
}

/// How this service states a refusal the framework made before any handler ran, or
/// `None` when it states that refusal exactly as the framework already does.
///
/// Only the value set inside an enum clause moves; the code and the envelope are the
/// framework's, so a refusal this service does restate stays the same 400
/// `ValidationException` a client branches on.
pub fn stated_refusal(refusal: &Refusal) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    let stated: Vec<Violation> = violations.iter().map(as_this_service_states_it).collect();
    if stated == *violations {
        return None;
    }
    Some(Refused {
        code: REQUEST_VALIDATION_ERROR_CODE.to_string(),
        message: aws_smithy_schema_server::constraints::envelope(&stated)?,
    })
}

/// The same refusal the boundary states, over violations a HANDLER was handed rather
/// than ones the seam intercepted: every one of them stated as this service states it
/// ([`as_this_service_states_it`]), in the framework's own envelope.
///
/// For the hand-authored operation that reads its own request through the shared reader
/// ([`service_common::event_stream::read_request`]): the violations arrive in the same
/// form the seam gets them in, so that operation and the request boundary cannot disagree
/// about one enum. The reader reports a refusal only over a non-empty walk, so the
/// envelope is always there.
pub fn stated_envelope(violations: &[Violation]) -> String {
    let stated: Vec<Violation> = violations.iter().map(as_this_service_states_it).collect();
    aws_smithy_schema_server::constraints::envelope(&stated).unwrap_or_default()
}

/// The sentence a refusal of ONE member carries, for a rule of the SERVICE's own that
/// the model does not express — a member that must hold a particular value, or a group
/// of members that cannot all be set at once.
///
/// The envelope and the clause are the ones the request boundary words a single
/// violation with ([`aws_smithy_schema_server::constraints`]), so a caller cannot tell a
/// rule the service checks from a constraint the model states by the shape of the
/// sentence: only the REQUIREMENT inside it is the rule's own. `name` is the member's
/// path in the lowerCamel convention the boundary names members by, `value` is the value
/// the request carried (echoed, so the caller reads back what it sent) and `constraint`
/// states what that member must satisfy.
pub fn one_member_refusal(name: &str, value: &str, constraint: &str) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{name}' failed to satisfy \
         constraint: {constraint}"
    )
}

/// [`one_member_refusal`] for a member whose value must not be echoed.
///
/// The form the boundary itself takes for a `@sensitive` member: the path and the
/// requirement, and no value — which is also the only honest form for a member whose
/// value is a structure rather than a scalar.
pub fn one_unechoed_member_refusal(name: &str, constraint: &str) -> String {
    format!(
        "1 validation error detected: Value at '{name}' failed to satisfy constraint: \
         {constraint}"
    )
}

/// How the boundary walk names the `LanguageCode` member of a request, in the lowerCamel
/// convention it names members by — the same name whichever operation carries it and
/// whichever HTTP binding it arrives in.
const LANGUAGE_CODE_MEMBER: &str = "languageCode";

/// The language subtag of one language code: the part in front of its region, or the whole
/// code for a value that names a language without one.
fn language_subtag_of(code: &str) -> &str {
    match code.split_once('-') {
        Some((language, _)) => language,
        None => code,
    }
}

/// Whether `subtag` names a language THIS SERVICE SPEAKS — one the model's `LanguageCode`
/// enum declares a code for, in any region.
fn speaks_language(subtag: &str) -> bool {
    LANGUAGE_CODE_VALUES
        .iter()
        .any(|declared| language_subtag_of(declared) == subtag)
}

/// Whether `subtag` is a region subtag as a language tag writes one: two upper-case ASCII
/// letters.
fn is_region_subtag(subtag: &str) -> bool {
    subtag.len() == 2 && subtag.bytes().all(|byte| byte.is_ascii_uppercase())
}

/// Whether `value` is a `LanguageCode` this service ACCEPTS.
///
/// The accepted domain is wider than the model's `LanguageCode` enum and wider than the
/// set a refusal states ([`STATED_LANGUAGE_CODE_VALUES`]): what a request may name is a
/// language this service SPEAKS, in any region spelling of it, so a regional variant the
/// enum does not happen to declare is accepted and recorded as it was sent. OBSERVED:
/// `en-CA` — no value of the model's enum and of no stated set — is accepted, kept on the
/// task it starts and synthesized (recorded trace
/// `polly.start-speech-synthesis-task-unlisted-language-code-rejected`), while a value
/// naming no language at all is refused with the stated set (recorded trace
/// `polly.synthesize-speech-language-not-supported-error`). So the set drives the MESSAGE
/// and the language drives acceptance.
///
/// Compared exactly: a differently-cased spelling is a different value, and a code that is
/// not a language and a region is no language code at all.
#[must_use]
pub fn accepts_language_code(value: &str) -> bool {
    if LANGUAGE_CODE_VALUES.contains(&value) {
        return true;
    }
    let Some((language, region)) = value.split_once('-') else {
        return false;
    };
    speaks_language(language) && is_region_subtag(region)
}

/// The sentence a `LanguageCode` outside the accepted domain is refused with, or `None`
/// for a value this service accepts (and for a request that names no language at all,
/// which asks for the voice's own).
///
/// The member's constraint traits are off the boundary walk (`skip_validation` on every
/// input shape that carries it), so this is where such a value is refused — and it is
/// refused in the words that walk would have used: the violation this service states for
/// an enumerated member ([`stated_envelope`]), in the framework's own envelope, so one
/// rejected language code reads alike whichever layer refused it.
#[must_use]
pub fn refused_language_code(value: Option<&str>) -> Option<String> {
    let value = value?;
    if accepts_language_code(value) {
        return None;
    }
    let violation = Violation {
        path: LANGUAGE_CODE_MEMBER.to_string(),
        // The DECLARED set, which `stated_envelope` replaces with the set this service
        // publishes a statement of — the one path every other enum refusal takes.
        kind: ViolationKind::EnumValue(
            LANGUAGE_CODE_VALUES
                .iter()
                .map(|value| (*value).to_string())
                .collect(),
        ),
        value: Some(value.to_string()),
        sensitive: false,
    };
    Some(stated_envelope(std::slice::from_ref(&violation)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_smithy_schema_server::constraints::envelope;
    use smithy_server_runtime::ViolationKind;
    use std::collections::BTreeSet;

    /// A violation of `path` carrying `value`, outside the enum whose values are
    /// `declared` — the shape the framework hands this module.
    fn enum_violation(path: &str, value: &str, declared: &[&str]) -> Violation {
        Violation {
            path: path.to_string(),
            kind: ViolationKind::EnumValue(
                declared.iter().map(|value| (*value).to_string()).collect(),
            ),
            value: Some(value.to_string()),
            sensitive: false,
        }
    }

    /// A statement of a set may list fewer values than the model declares, but never a
    /// value the model does not declare: the member would refuse it.
    #[test]
    fn every_stated_value_is_one_the_model_declares() {
        for (modelled, stated) in STATED_ENUM_VALUE_SETS {
            for value in *stated {
                assert!(
                    modelled.contains(value),
                    "stated value {value:?} is not one the model declares ({modelled:?})"
                );
            }
            let unique: BTreeSet<&&str> = stated.iter().collect();
            assert_eq!(
                unique.len(),
                stated.len(),
                "a stated set lists no value twice, got {stated:?}"
            );
        }
    }

    /// A refusal naming the declared set is restated, in the order this service states
    /// that enum; one naming anything else keeps the framework's own rendering.
    #[test]
    fn only_a_published_set_is_restated() {
        let declared: Vec<&str> = LANGUAGE_CODE_VALUES.to_vec();
        let violation = enum_violation("languageCode", "xx-XX", &declared);
        let restated = as_this_service_states_it(&violation);
        assert_eq!(
            restated.kind,
            ViolationKind::EnumValue(
                STATED_LANGUAGE_CODE_VALUES
                    .iter()
                    .map(|value| (*value).to_string())
                    .collect()
            ),
            "the published statement must replace the declared set"
        );
        assert_eq!(
            (restated.path, restated.value),
            ("languageCode".to_string(), Some("xx-XX".to_string())),
            "restating the set changes nothing else about the violation"
        );

        let other = enum_violation("outputFormat", "flac", &["mp3", "pcm"]);
        assert_eq!(
            as_this_service_states_it(&other),
            other,
            "a set with no published statement is left alone"
        );
        assert_eq!(
            stated_refusal(&Refusal::Invalid(vec![other])),
            None,
            "a refusal this service states as the framework does is not reworded"
        );
        assert_eq!(
            stated_refusal(&Refusal::Unauthenticated),
            None,
            "an authentication refusal states no value set"
        );
    }

    /// Restating the violations a handler was handed produces exactly the sentence the
    /// refusal seam produces for the same violations.
    #[test]
    fn the_handler_path_and_the_seam_path_agree() {
        let declared: Vec<&str> = LANGUAGE_CODE_VALUES.to_vec();
        let violations = vec![
            enum_violation("languageCode", "xx-XX", &declared),
            enum_violation("outputFormat", "flac", &["mp3", "pcm"]),
        ];
        let seam = stated_refusal(&Refusal::Invalid(violations.clone()))
            .expect("a published set is restated");
        assert_eq!(
            stated_envelope(&violations),
            seam.message,
            "the two paths must word one refusal alike"
        );

        // Nothing to restate: the envelope is still the framework's, so a refusal with no
        // published set in it reads exactly as the framework words it.
        let other = vec![enum_violation("outputFormat", "flac", &["mp3", "pcm"])];
        assert_eq!(
            stated_envelope(&other),
            envelope(&other).expect("one violation"),
            "a refusal stating no published set must read as the framework words it"
        );
        assert_eq!(
            stated_envelope(&[]),
            String::new(),
            "no violation is no sentence"
        );
    }

    /// RULE: a language code is accepted when it names a language the service SPEAKS —
    /// one its enum declares a code for — in any two-letter region spelling of it, and
    /// refused otherwise; the refusal is the one sentence the boundary walk words for an
    /// enumerated member, with the set this service publishes in it.
    #[test]
    fn a_spoken_language_is_accepted_in_any_region_and_nothing_else_is() {
        // Every value the model declares is one the member accepts: widening a domain
        // cannot narrow it.
        for declared in LANGUAGE_CODE_VALUES {
            assert!(
                accepts_language_code(declared),
                "declared code {declared:?} must be accepted"
            );
        }

        // (case, value, accepted?) — the rows differ along the region spelling, the
        // language, the separator, the case and the number of subtags.
        let rows: [(&str, &str, bool); 12] = [
            ("a region the enum omits", "en-CA", true),
            ("another region of that language", "en-PH", true),
            ("a three-letter primary subtag", "yue-HK", true),
            ("a language with no region", "arb", true),
            ("an unassigned primary subtag", "xx-XX", false),
            ("an unassigned primary subtag in a real region", "zz-CA", false),
            ("the wrong separator", "en_CA", false),
            ("the wrong case in the language", "EN-CA", false),
            ("a lower-case region", "en-ca", false),
            ("a three-letter region", "en-CAN", false),
            ("a primary subtag alone", "en", false),
            ("a declared code with a suffix", "en-US-x", false),
        ];
        for (case, value, accepted) in rows {
            assert_eq!(
                accepts_language_code(value),
                accepted,
                "case {case:?} ({value:?}): expected accepted={accepted}"
            );
            let refusal = refused_language_code(Some(value));
            if accepted {
                assert_eq!(
                    refusal, None,
                    "case {case:?}: an accepted value is not refused, got {refusal:?}"
                );
            } else {
                let expected = stated_envelope(&[enum_violation(
                    "languageCode",
                    value,
                    LANGUAGE_CODE_VALUES,
                )]);
                assert_eq!(
                    refusal.as_deref(),
                    Some(expected.as_str()),
                    "case {case:?}: wrong refusal, got {refusal:?}"
                );
            }
        }

        // A request that names no language asks for the voice's own, so there is nothing
        // to refuse.
        assert_eq!(
            refused_language_code(None),
            None,
            "an absent language code is not a refusal"
        );
    }
}
