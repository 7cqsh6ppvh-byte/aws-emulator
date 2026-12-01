// SPDX-License-Identifier: CC0-1.0

//! The admission rules for the one-time passcode request parameters, and the sentences
//! this service refuses a parameter outside them with.
//!
//! `SendOTPMessage` and `VerifyOTPMessage` both take their parameters in one nested
//! structure, and the model declares no `@range` or `@length` on any member of either:
//! every bound below is the SERVICE's own, applied before a code is minted or a
//! challenge is looked up. Both operations admit a parameter through this one module, so
//! the pair cannot drift into admitting the same value differently or wording the same
//! refusal two ways.
//!
//! A refusal states a FIXED sentence: it names the parameter and the service's bounds for
//! it and never the value the request sent, so every refusal of one class reads exactly
//! the same whatever was asked for.
//!
//! A request is admitted in the order the rules narrow: a required member nothing was
//! supplied for is reported first (nothing can be checked about a value that is not
//! there), then the length of what was supplied, then the ranges of the numbers.

/// The number of digits a minted one-time passcode carries when the request names no
/// `CodeLength` ("the number of characters in the generated OTP").
pub const DEFAULT_CODE_LENGTH: i32 = 6;

/// The fewest digits a one-time passcode can be asked for.
pub const MIN_CODE_LENGTH: usize = 5;

/// The most digits a one-time passcode can be asked for, which also bounds the work one
/// send costs and the state it leaves behind.
pub const MAX_CODE_LENGTH: usize = 8;

/// The verifications one challenge answers when the request names no `AllowedAttempts`
/// ("the attempts allowed to validate an OTP").
pub const DEFAULT_ALLOWED_ATTEMPTS: i32 = 5;

/// The fewest verifications one challenge can be asked to answer: a challenge nothing
/// may be tried against could never be spent.
pub const MIN_ALLOWED_ATTEMPTS: i32 = 1;

/// The most verifications one challenge can be asked to answer.
pub const MAX_ALLOWED_ATTEMPTS: i32 = 5;

/// The minutes a minted code stays valid for when the request names no `ValidityPeriod`
/// ("the time in minutes before the OTP is no longer valid").
pub const DEFAULT_VALIDITY_PERIOD_MINUTES: i32 = 30;

/// The shortest validity period a request may ask for.
pub const MIN_VALIDITY_PERIOD_MINUTES: i32 = 5;

/// The longest validity period a request may ask for: one hour, past which this service
/// holds no challenge.
pub const MAX_VALIDITY_PERIOD_MINUTES: i32 = 60;

/// The fewest characters a `BrandName` may carry — "the brand name that will be
/// substituted into the OTP message body", which is text a recipient reads, so a name too
/// short to read is not one this service substitutes.
pub const MIN_BRAND_NAME_LENGTH: usize = 2;

/// The most characters a `BrandName` may carry.
pub const MAX_BRAND_NAME_LENGTH: usize = 20;

/// The fewest characters of a `BrandName` that must be something other than whitespace:
/// a name padded out to length with blanks reads as no name at all.
pub const MIN_BRAND_NAME_NON_WHITESPACE: usize = 2;

/// The fewest characters a `ReferenceId` may carry. A reference identifier nothing was
/// supplied for at all is reported as the required member it is, so this floor bounds
/// only a value that was supplied.
pub const MIN_REFERENCE_ID_LENGTH: usize = 1;

/// The most characters a `ReferenceId` may carry — the correlation key both operations
/// match a challenge on, so the same bound admits it on the send and on the
/// verification.
pub const MAX_REFERENCE_ID_LENGTH: usize = 48;

/// The sentence this service refuses a numeric OTP parameter outside its range with.
///
/// Fixed text: `member` and the two bounds are the service's own, and the value the
/// request asked for is NOT part of it.
pub fn out_of_range_message(
    member: &str,
    min: impl std::fmt::Display,
    max: impl std::fmt::Display,
) -> String {
    format!("Invalid {member} value for OTP. The {member} must be between {min} and {max}.")
}

/// The sentence this service refuses an OTP parameter whose LENGTH is outside its range
/// with — the character-count counterpart of [`out_of_range_message`], and fixed for the
/// same reason.
pub fn length_out_of_range_message(member: &str, min: usize, max: usize) -> String {
    format!("{member} length must be between {min} and {max} characters.")
}

/// The sentence this service refuses a request that supplies no value for a required
/// member with. The member name is the only variable part.
pub fn required_value_message(member: &str) -> String {
    format!("{member} is a required value.")
}

/// The digits to mint a code with for a request that asked for `requested`, or the
/// refusal sentence for a length outside the service's range.
pub fn admit_code_length(requested: Option<i32>) -> Result<usize, String> {
    let requested = requested.unwrap_or(DEFAULT_CODE_LENGTH);
    usize::try_from(requested)
        .ok()
        .filter(|length| (MIN_CODE_LENGTH..=MAX_CODE_LENGTH).contains(length))
        .ok_or_else(|| out_of_range_message("CodeLength", MIN_CODE_LENGTH, MAX_CODE_LENGTH))
}

/// The attempt budget to hold the challenge for, or the refusal sentence for a budget
/// outside the service's range.
pub fn admit_allowed_attempts(requested: Option<i32>) -> Result<i32, String> {
    let requested = requested.unwrap_or(DEFAULT_ALLOWED_ATTEMPTS);
    if (MIN_ALLOWED_ATTEMPTS..=MAX_ALLOWED_ATTEMPTS).contains(&requested) {
        Ok(requested)
    } else {
        Err(out_of_range_message(
            "AllowedAttempts",
            MIN_ALLOWED_ATTEMPTS,
            MAX_ALLOWED_ATTEMPTS,
        ))
    }
}

/// The minutes to hold the challenge for, or the refusal sentence for a period outside
/// the service's range.
pub fn admit_validity_period(requested: Option<i32>) -> Result<u64, String> {
    let requested = requested.unwrap_or(DEFAULT_VALIDITY_PERIOD_MINUTES);
    if (MIN_VALIDITY_PERIOD_MINUTES..=MAX_VALIDITY_PERIOD_MINUTES).contains(&requested) {
        Ok(u64::try_from(requested).unwrap_or(0))
    } else {
        Err(out_of_range_message(
            "ValidityPeriod",
            MIN_VALIDITY_PERIOD_MINUTES,
            MAX_VALIDITY_PERIOD_MINUTES,
        ))
    }
}

/// The channel an OTP message is sent over, as `Channel` names it —
/// `SendOTPMessageRequestParameters$Channel` is "channel type for the OTP message.
/// Supported values: [SMS]" — or the fixed sentence this service refuses any other with.
/// The sentence lists the channels that are valid and says nothing about the one the
/// request named.
pub fn admit_channel(channel: &str) -> Result<(), String> {
    if channel.eq_ignore_ascii_case(super::CHANNEL_TYPE_SMS) {
        Ok(())
    } else {
        Err(format!(
            "Unsupported channel. Valid channels are: [{}]",
            super::CHANNEL_TYPE_SMS
        ))
    }
}

/// `Ok` when `brand_name` is a name this service can substitute into an OTP message
/// body, else the refusal sentence for it: the bound is on the characters it carries AND
/// on how many of them are not whitespace, and the sentence states both.
pub fn admit_brand_name(brand_name: &str) -> Result<(), String> {
    let length = brand_name.chars().count();
    let readable = brand_name.chars().filter(|c| !c.is_whitespace()).count();
    if (MIN_BRAND_NAME_LENGTH..=MAX_BRAND_NAME_LENGTH).contains(&length)
        && readable >= MIN_BRAND_NAME_NON_WHITESPACE
    {
        Ok(())
    } else {
        Err(format!(
            "BrandName length must be between {MIN_BRAND_NAME_LENGTH} and {MAX_BRAND_NAME_LENGTH} characters, and contain at least {MIN_BRAND_NAME_NON_WHITESPACE} non-whitespace character."
        ))
    }
}

/// The languages an OTP message body may be worded in, in the order this service lists
/// them in the refusal of any other.
///
/// The model gives `SendOTPMessageRequestParameters$Language` ("the language to be used
/// for the outgoing message body containing the OTP") no enumeration at all, so the set
/// is the service's own, published only in the sentence it refuses an unlisted language
/// with — which is why it is written out here and listed in that sentence from this one
/// array.
pub const OTP_LANGUAGES: [&str; 14] = [
    "de-DE", "en-GB", "en-US", "es-419", "es-ES", "fr-CA", "fr-FR", "it-IT", "ja-JP", "ko-KR",
    "kr-KR", "pt-BR", "zh-CN", "zh-TW",
];

/// `Ok` when `language` is one of [`OTP_LANGUAGES`], else the fixed sentence this service
/// refuses any other with, which lists the languages that are valid and says nothing
/// about the one the request named.
pub fn admit_language(language: &str) -> Result<(), String> {
    if OTP_LANGUAGES.contains(&language) {
        Ok(())
    } else {
        Err(format!(
            "Invalid Language. Please specify a language from [{}].",
            OTP_LANGUAGES.join(", ")
        ))
    }
}

/// `Ok` when `reference_id` is a correlation key this service can hold a challenge
/// under, else the refusal sentence for its length. Counted in characters, which is what
/// the bound is expressed in.
pub fn admit_reference_id(reference_id: &str) -> Result<(), String> {
    let length = reference_id.chars().count();
    if (MIN_REFERENCE_ID_LENGTH..=MAX_REFERENCE_ID_LENGTH).contains(&length) {
        Ok(())
    } else {
        Err(length_out_of_range_message(
            "ReferenceId",
            MIN_REFERENCE_ID_LENGTH,
            MAX_REFERENCE_ID_LENGTH,
        ))
    }
}

/// `Ok` when `value` supplies the required member `member`, else the refusal sentence
/// for a required member nothing was supplied for: a value of whitespace alone names
/// nothing, so it is no more a value than an absent member is.
pub fn admit_required(member: &str, value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        Err(required_value_message(member))
    } else {
        Ok(())
    }
}
