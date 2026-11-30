// SPDX-License-Identifier: CC0-1.0

//! The FORM and the SIZE of an identifier a request carries, where the service enforces
//! one.
//!
//! Most identifying members of this API are keys the caller chooses (a queue's, a preset's
//! or a job template's `Name`) or references resolved by lookup (a job's ARN, a jobs
//! query's id), and neither has a form to check: a value that identifies nothing is
//! answered by the blank refusal ([`super::blank_member_message`]) or by the lookup that
//! resolves nothing ([`super::not_found_message`]). A member that identifies a resource by
//! a PUBLISHED resource id is different: the id has a form, a value of another form
//! identifies nothing, and the service refuses it as a problem in the request naming the
//! member it arrived in and the form that member takes ([`invalid_resource_id_message`])
//! rather than accepting it and looking up a value nothing could be stored under.
//!
//! Two such members of this API are:
//!
//! * the `{Id}` of a JOB — `CancelJob$Id` and `GetJob$Id`, both "The Job ID" of a job —
//!   whose form is [`JOB_ID_FORMAT`] and whose test is [`is_job_id`];
//! * `CreateResourceShare$SupportCaseId` — "AWS Support case identifier" — whose form is
//!   [`SUPPORT_CASE_ID_FORMAT`] and whose test is [`is_support_case_id`].
//!
//! A member that offers the ARN form BESIDE an id (`CreateResourceShare$JobId`: "Specify
//! MediaConvert Job ID or ARN to share") carries no single form, so it stays a reference
//! resolved by lookup.
//!
//! SIZE is the other half, and it applies to every member that carries a resource id,
//! whichever resource it names: a value longer than [`MAX_RESOURCE_ID_LENGTH`] is longer
//! than any id this service mints, so it is refused as a problem in the request stating the
//! length it carried and the maximum ([`resource_id_too_long_message`]) rather than looked
//! up. Both tests live in [`resource_id_problem`] and [`job_id_problem`], so no door that
//! reads such a member can disagree with another about which values could be ids at all.

/// The form of an AWS Support case identifier, as the service states it in its own
/// refusal of a value that is not one: [`SUPPORT_CASE_ID_DIGITS`] decimal digits and
/// nothing else.
///
/// Carried as the pattern it is so the refusal and the test applied to a value cannot
/// drift from each other: this string is what [`invalid_resource_id_message`] renders, and
/// [`is_support_case_id`] is what it means.
pub const SUPPORT_CASE_ID_FORMAT: &str = r"^\d{15}$";

/// How many digits a support case identifier carries — the count
/// [`SUPPORT_CASE_ID_FORMAT`] states.
const SUPPORT_CASE_ID_DIGITS: usize = 15;

/// Whether `value` is an AWS Support case identifier, i.e. matches
/// [`SUPPORT_CASE_ID_FORMAT`].
///
/// Only ASCII decimal digits count, and exactly as many as the form states: a value with
/// a prefix, a separator, a space, a sign or any other character is not one, and neither
/// is a shorter or a longer run of digits. Byte length is the digit count because every
/// admitted byte is one ASCII digit.
pub fn is_support_case_id(value: &str) -> bool {
    value.len() == SUPPORT_CASE_ID_DIGITS && value.bytes().all(|byte| byte.is_ascii_digit())
}

/// The form of a MediaConvert JOB ID, as the service states it in its own refusal of a
/// value that is not one: the instant the job was submitted in epoch milliseconds, a
/// hyphen, then a short suffix.
///
/// Carried as the pattern it is, exactly as [`SUPPORT_CASE_ID_FORMAT`] is, so the refusal
/// and the test applied to a value cannot drift from each other: this string is what
/// [`invalid_resource_id_message`] renders for a job id, and [`is_job_id`] is what it
/// means. It is also the form every id this service MINTS takes (see `super::mint_id`), so
/// no id a caller was handed is turned away by it.
pub const JOB_ID_FORMAT: &str = r"\d{13}-\w{6}";

/// How many digits the first half of a job id carries — the count [`JOB_ID_FORMAT`]
/// states, which is what an instant in epoch milliseconds takes.
const JOB_ID_DIGITS: usize = 13;

/// How many characters the suffix of a job id carries — the count [`JOB_ID_FORMAT`]
/// states.
const JOB_ID_SUFFIX_LENGTH: usize = 6;

/// Whether `value` is a MediaConvert job id, i.e. matches [`JOB_ID_FORMAT`] whole.
///
/// The halves are counted separately because the form states a count for each: exactly
/// [`JOB_ID_DIGITS`] ASCII decimal digits, one hyphen, then exactly
/// [`JOB_ID_SUFFIX_LENGTH`] word characters, which `\w` means — an ASCII letter, an ASCII
/// digit or an underscore. A value with a prefix, a suffix, a second hyphen, a space or any
/// other character is not one, and neither is a shorter or a longer half. Byte length is
/// the character count in both halves because every admitted byte is one ASCII character.
pub fn is_job_id(value: &str) -> bool {
    let Some((instant, suffix)) = value.split_once('-') else {
        return false;
    };
    instant.len() == JOB_ID_DIGITS
        && instant.bytes().all(|byte| byte.is_ascii_digit())
        && suffix.len() == JOB_ID_SUFFIX_LENGTH
        && suffix
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// How many characters a resource id a request carries may have.
///
/// A cap on the CALLER's value, not on the ids this service mints — every one of those is
/// of [`JOB_ID_FORMAT`]'s length, well inside it. A longer value is longer than any id the
/// service ever issued, so it names no resource and is refused as a problem in the request
/// ([`resource_id_too_long_message`]) rather than looked up.
pub const MAX_RESOURCE_ID_LENGTH: usize = 80;

/// How this service words the refusal of an identifier whose value is not of the form the
/// service enforces for that member.
///
/// The sentence names the REQUEST MEMBER the value arrived in, in the model's wire
/// spelling, and the form that member's resource id takes — never the value the caller
/// sent, which is one request's and no part of the rule. One sentence for every member
/// with a published resource-id form, as [`super::not_found_message`] is the one sentence
/// for every reference that resolves to nothing.
pub fn invalid_resource_id_message(member: &str, format: &str) -> String {
    format!(
        "You specified an invalid value for {member}. The resource ID must match the \
         format '{format}'."
    )
}

/// How this service words the refusal of a resource id longer than it accepts.
///
/// The sentence names the REQUEST MEMBER the value arrived in, in the model's wire
/// spelling, the number of characters that value carried, and the maximum the service
/// accepts — three values read off the request and the service's own limit, never a value
/// quoted back from the request.
pub fn resource_id_too_long_message(member: &str, length: usize, maximum: usize) -> String {
    format!(
        "The resource ID in the value you entered for {member} is too long: \
         length={length}. The maximum length is {maximum}."
    )
}

/// Why the value a request carried in `member` is no resource id of this service at all,
/// or `None` when it could be one.
///
/// The SIZE half of the rule, which every member carrying a resource id takes — a job's
/// `{Id}`, a jobs query's `{Id}` — whatever form that id has: a value past
/// [`MAX_RESOURCE_ID_LENGTH`] is refused stating its length, because the service bounds
/// the id it will look up rather than probing the store with a value nothing could be
/// stored under. Length is counted in CHARACTERS, since that is what the caller wrote.
pub fn resource_id_problem(member: &str, value: &str) -> Option<String> {
    let length = value.chars().count();
    (length > MAX_RESOURCE_ID_LENGTH)
        .then(|| resource_id_too_long_message(member, length, MAX_RESOURCE_ID_LENGTH))
}

/// Why the value a request carried in `member` is no JOB ID, or `None` when it is one.
///
/// Both halves of the rule for a member whose value IS a job id, in the order the service
/// reports them: the size every resource id takes ([`resource_id_problem`]) first, since a
/// value past the cap is a problem of size however it is shaped, and then the form
/// [`JOB_ID_FORMAT`] states. ONE function for every door that reads such a member, so none
/// of them can disagree about which values are job ids.
pub fn job_id_problem(member: &str, value: &str) -> Option<String> {
    resource_id_problem(member, value).or_else(|| {
        (!is_job_id(value)).then(|| invalid_resource_id_message(member, JOB_ID_FORMAT))
    })
}
