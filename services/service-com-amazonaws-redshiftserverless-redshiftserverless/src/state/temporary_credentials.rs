// SPDX-License-Identifier: CC0-1.0

//! The temporary database credentials `GetCredentials` issues for a workgroup, and the
//! input rules that operation applies ITSELF rather than at the request boundary.
//!
//! `GetCredentials` "returns a database user name and temporary password with temporary
//! authorization to log in to Amazon Redshift Serverless", so what it answers with is a
//! LOGIN: the pair it hands back is held against the workgroup it was issued for
//! ([`IssuedDatabaseCredential`]) and the endpoint that workgroup publishes authenticates
//! it until it expires ([`super::workgroup_data_plane`]). The password itself is minted by
//! the emulator's credential store — the one component that generates secrets — and never
//! derived from the request.
//!
//! The input rules live here beside it because the operation's two lookup keys carry
//! `skip_validation` (see `crate::ops::types::get_credentials_types`): the boundary walk
//! no longer judges them, so the judging that IS correct for them happens here.

use std::time::{Duration, Instant, SystemTime};

/// How long the credentials a request that names no `durationSeconds` last.
///
/// Source: `smithy_query(query="operation", operation="GetCredentials")` — "By default,
/// the temporary credentials expire in 900 seconds. You can optionally specify a duration
/// between 900 seconds (15 minutes) and 3600 seconds (60 minutes)." A documented duration,
/// so these are Amazon Redshift Serverless's numbers rather than this emulator's choice.
pub const CREDENTIAL_DURATION_DEFAULT_SECONDS: i32 = 900;

/// The smallest `durationSeconds` a request may name. See
/// [`CREDENTIAL_DURATION_DEFAULT_SECONDS`].
pub const CREDENTIAL_DURATION_MIN_SECONDS: i32 = 900;

/// The largest `durationSeconds` a request may name. See
/// [`CREDENTIAL_DURATION_DEFAULT_SECONDS`].
pub const CREDENTIAL_DURATION_MAX_SECONDS: i32 = 3600;

/// The inclusive length bounds the model puts on a custom domain name.
///
/// Source: `smithy_query(query="shape", shape="CustomDomainName")` — `@length(min: 1, max:
/// 253)`, the bounds `GetCredentialsRequest$customDomainName` inherits from the shape it
/// targets. They are the bounds the refusal below REPORTS, so they are stated once here;
/// `tests/all/get_credentials.rs` re-derives them from the model snapshot.
pub const CUSTOM_DOMAIN_NAME_MIN_LENGTH: usize = 1;

/// See [`CUSTOM_DOMAIN_NAME_MIN_LENGTH`].
pub const CUSTOM_DOMAIN_NAME_MAX_LENGTH: usize = 253;

/// The inclusive length bounds this API accepts for the database a credential authorises
/// logging on to.
///
/// Source: `smithy_query(query="doc", shape="GetCredentialsRequest", member="dbName")` —
/// "Constraints: Must be 1 to 64 alphanumeric characters or hyphens." The model puts no
/// `@length` on the member, so the bound is the documented one; it is reported by the same
/// refusal every other parameter length is ([`invalid_parameter_length`]).
pub const DB_NAME_MIN_LENGTH: usize = 1;

/// See [`DB_NAME_MIN_LENGTH`].
pub const DB_NAME_MAX_LENGTH: usize = 64;

/// The member name a `dbName` refusal names, as the API spells it.
pub const DB_NAME_MEMBER: &str = "dbName";

/// The name the GRAMMAR refusal of a database name spells that same member under.
///
/// AWS words the two classes of refusal with two namings of one member: the length refusal
/// names the member as the wire spells it ([`DB_NAME_MEMBER`]), while the sentence that
/// states the whole documented grammar names the parameter in the API's own capitalisation,
/// the way the rest of the Amazon Redshift family states that class for a database object
/// name. The message is what a caller matches on, so the naming is stated once here.
pub const DB_NAME_PARAMETER: &str = "DbName";

/// The characters the documented database-name grammar admits beside letters and digits.
///
/// Source: `smithy_query(query="doc", shape="GetCredentialsRequest", member="dbName")` —
/// "Must contain only uppercase or lowercase letters, numbers, underscore, plus sign,
/// period (dot), at symbol (@), or hyphen." The admitted set is the WHOLE of what the
/// documentation allows, so the colon and the slash it calls out separately cannot pass it
/// either.
const DB_NAME_PUNCTUATION: [char; 5] = ['_', '+', '.', '@', '-'];

/// The member name a `customDomainName` refusal names, as the API spells it.
pub const CUSTOM_DOMAIN_NAME_MEMBER: &str = "customDomainName";

/// The expression the model requires a custom domain name to satisfy.
///
/// Source: `smithy_query(query="shape", shape="CustomDomainName")` — the `@pattern` of the
/// shape `GetCredentialsRequest$customDomainName` targets, as the model spells it, anchors
/// included: it is the expression the refusal below QUOTES, so the text here is the model's
/// own and `tests/all/get_credentials.rs` re-derives it from the model snapshot.
pub const CUSTOM_DOMAIN_NAME_PATTERN: &str =
    r"^(((?!-)[A-Za-z0-9-]{0,62}[A-Za-z0-9])\.)+((?!-)[A-Za-z0-9-]{1,62}[A-Za-z0-9])$";

/// How the workgroup name of a request that carries NONE is rendered in the refusal that
/// reports that workgroup missing.
///
/// A request naming neither member says which workgroup to issue credentials for with no
/// value at all, and the recorded service answers it exactly as it answers a name it holds no
/// workgroup under: the workgroup-not-found sentence
/// ([`crate::state::workgroup_not_found`]) with the absent value rendered where the name
/// goes. So the lookup runs whatever the request carried, and this is the one place that
/// rendering is stated.
pub const ABSENT_WORKGROUP_NAME: &str = "null";

/// What a request scoped to a custom domain name NO workgroup of this account serves is
/// refused with.
///
/// The credentials are issued for the database of the workgroup that SERVES the domain name
/// the request scopes them to (`Workgroup$customDomainName`, "the custom domain name
/// associated with the workgroup"), so a name no workgroup is associated with scopes them to
/// nothing: the resource the request addressed — a workgroup reached by its domain name — is
/// not there, which is the modelled `ResourceNotFoundException`.
///
/// The sentence is entirely FIXED text, as AWS words this refusal: it names the kind of value
/// the request carried and no part of the value itself, so a caller matching on it sees the
/// same sentence whatever domain name it sent. The `resourceName` member is left unset for a
/// related reason — the request named no workgroup for the refusal to name back.
pub const CUSTOM_DOMAIN_NOT_LINKED: &str = "Custom domain name is not linked to a workgroup.";

/// How many temporary credentials one workgroup holds at a time.
///
/// A client may mint credentials as often as it likes, and each is a promise that lasts
/// until it expires; this bounds what the store keeps for one workgroup so a client minting
/// in a loop cannot grow it without end. The oldest-expiring record is the one dropped
/// ([`issue_against`]), because it is the one with the least left to promise.
pub const ISSUED_CREDENTIALS_PER_WORKGROUP: usize = 64;

/// How long the credentials a request asks for last, or why its `durationSeconds` is
/// outside the documented window.
///
/// The window is the documented one ([`CREDENTIAL_DURATION_DEFAULT_SECONDS`]); the model
/// puts no `@range` on the member, so this rule is the operation's rather than the
/// boundary walk's.
pub fn credential_duration(requested: Option<i32>) -> Result<Duration, String> {
    let seconds = requested.unwrap_or(CREDENTIAL_DURATION_DEFAULT_SECONDS);
    if !(CREDENTIAL_DURATION_MIN_SECONDS..=CREDENTIAL_DURATION_MAX_SECONDS).contains(&seconds) {
        return Err(credential_duration_out_of_range_message());
    }
    Ok(Duration::from_secs(seconds.unsigned_abs().into()))
}

/// Why a `durationSeconds` outside the documented window is refused.
///
/// The wording is Amazon Redshift's for this error class across the get-credentials family
/// — `Token duration must be between <min> and <max> seconds` — whose only variable parts
/// are the two documented bounds, both constants: the refusal does not echo the value the
/// request asked for.
pub fn credential_duration_out_of_range_message() -> String {
    format!(
        "Token duration must be between {CREDENTIAL_DURATION_MIN_SECONDS} and \
         {CREDENTIAL_DURATION_MAX_SECONDS} seconds"
    )
}

/// Why `value` is not a length this API accepts for the parameter `member`, or `None` when
/// it is.
///
/// The one place this refusal is worded. AWS states a parameter whose value is outside the
/// length it accepts as `Invalid length for parameter <member>, value: <length>, valid min
/// length: <min>, valid max length: <max>`: the fixed text around the member the value
/// arrived on, the LENGTH of what was submitted — never the value itself, which a caller
/// controls the size of — and the two bounds the member's `@length` declares.
///
/// The length is counted in CHARACTERS, as `@length` counts a string's.
pub fn invalid_parameter_length(
    member: &str,
    value: &str,
    min: usize,
    max: usize,
) -> Option<String> {
    let length = value.chars().count();
    if (min..=max).contains(&length) {
        return None;
    }
    Some(format!(
        "Invalid length for parameter {member}, value: {length}, valid min length: {min}, \
         valid max length: {max}"
    ))
}

/// Why the `customDomainName` a request carried is not one this API accepts, or `None` when
/// it is: [`invalid_parameter_length`] over the bounds the model declares for it.
pub fn custom_domain_name_length_refusal(value: &str) -> Option<String> {
    invalid_parameter_length(
        CUSTOM_DOMAIN_NAME_MEMBER,
        value,
        CUSTOM_DOMAIN_NAME_MIN_LENGTH,
        CUSTOM_DOMAIN_NAME_MAX_LENGTH,
    )
}

/// Why the `dbName` a request carried is not a length this API accepts, or `None` when it
/// is: [`invalid_parameter_length`] over the bounds the member's own documentation states.
///
/// Only the LENGTH is judged here, because AWS judges it first and words it as it words
/// every other parameter length. What the value is MADE of is the grammar's business
/// ([`db_name_grammar_holds`]), and [`db_name_refusal`] applies the two in that order.
pub fn db_name_length_refusal(value: &str) -> Option<String> {
    invalid_parameter_length(
        DB_NAME_MEMBER,
        value,
        DB_NAME_MIN_LENGTH,
        DB_NAME_MAX_LENGTH,
    )
}

/// Whether `value` satisfies the grammar this API documents for the database a credential
/// authorises logging on to.
///
/// Source: `smithy_query(query="doc", shape="GetCredentialsRequest", member="dbName")` —
/// "Must contain only uppercase or lowercase letters, numbers, underscore, plus sign, period
/// (dot), at symbol (@), or hyphen", "The first character must be a letter" and "Must not
/// contain a colon ( : ) or slash ( / )": the admitted alphabet
/// ([`DB_NAME_PUNCTUATION`]) is the whole of what is allowed, so the colon and the slash are
/// outside it as well. The length is judged by [`db_name_length_refusal`] and the remaining
/// documented constraint — the name cannot be a reserved word — is a list published in the
/// Amazon Redshift Database Developer Guide rather than anything this API carries, so
/// neither is judged here.
pub fn db_name_grammar_holds(value: &str) -> bool {
    let admitted = |character: char| {
        character.is_ascii_alphanumeric() || DB_NAME_PUNCTUATION.contains(&character)
    };
    value
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_alphabetic())
        && value.chars().all(admitted)
}

/// What a database name outside its documented grammar is refused with.
///
/// One sentence stating the WHOLE grammar, whatever part of it the value broke, as AWS words
/// this class for a database object name: it names the parameter
/// ([`DB_NAME_PARAMETER`]) and the rule, and interpolates nothing from the request — the
/// submitted value is not echoed, so a caller matching the sentence sees the same one
/// whatever it sent. Its only other number is the documented length bound, a constant of
/// this API ([`DB_NAME_MAX_LENGTH`]).
///
/// The sentence reads as excluding that bound ("less than") while the documented constraint
/// is "Must be 1 to 64", so a name of exactly [`DB_NAME_MAX_LENGTH`] characters is ADMITTED:
/// the bound this API enforces is the documented inclusive one and the wording is its own,
/// which is why [`db_name_refusal`] admits what this sentence reads as excluding.
pub fn db_name_grammar_refusal_message() -> String {
    format!(
        "The {DB_NAME_PARAMETER} parameter must begin with a letter, contain only alphanumeric \
         characters, underscore ('_'), plus sign ('+'), dot ('.'), at ('@'), or hyphen ('-'), \
         and be less than {DB_NAME_MAX_LENGTH} characters."
    )
}

/// Why the `dbName` a request carried is not one this API accepts, or `None` when it is.
///
/// Both documented constraints of the member, in the order AWS applies them: the LENGTH
/// first — a value of the wrong length is reported as that, with the length and the bounds —
/// and then the grammar ([`db_name_grammar_holds`]), which a value of accepted length is
/// held to whatever else the request names.
pub fn db_name_refusal(value: &str) -> Option<String> {
    db_name_length_refusal(value)
        .or_else(|| (!db_name_grammar_holds(value)).then(db_name_grammar_refusal_message))
}

/// The instant a response's two `Timestamp` members are measured from: now, at the
/// whole-second resolution this API reports them in.
///
/// `GetCredentialsResponse$expiration` and `$nextRefreshTime` both target `Timestamp` with
/// no `@timestampFormat` of their own (`smithy_query(query="operation",
/// operation="GetCredentials")`), so this service's awsJson1_1 wire carries each as an
/// epoch-SECONDS number, and the recorded response carries both at whole-second resolution:
/// a sub-second fraction is a shape this API does not emit. Dropping the fraction therefore
/// belongs to the ISSUANCE reading both members are derived from, rather than to one of
/// them, so the two can never disagree about which second the authorization belongs to.
pub fn issuance_instant() -> SystemTime {
    let now = SystemTime::now();
    match now.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(since_epoch) => SystemTime::UNIX_EPOCH + Duration::from_secs(since_epoch.as_secs()),
        // A clock reading before the epoch has no whole second to truncate towards; nothing
        // is invented for it.
        Err(_) => now,
    }
}

/// Why `value` is not a value the modelled expression `pattern` admits for the parameter
/// `member`, or `None` when it is.
///
/// The second half of the one wording: AWS states a parameter whose value its expression does
/// not admit as `Parameter <member> failed to satisfy constraint: Member must satisfy regular
/// expression pattern: <expression>` — the member the value arrived on and the expression the
/// model declares for it, and again nothing of the value itself.
///
/// Whether the value satisfies the expression is decided by the workspace's one reading of a
/// modelled `@pattern` ([`service_common::unapplied_patterns::modelled_pattern_admits`]),
/// which evaluates the model's own text: the expression this member carries uses look-around,
/// which the engine the request boundary compiles with cannot read at all.
pub fn invalid_parameter_pattern(
    member: &str,
    value: &str,
    pattern: &'static str,
) -> Option<String> {
    if ::service_common::unapplied_patterns::modelled_pattern_admits(pattern, value) {
        return None;
    }
    Some(format!(
        "Parameter {member} failed to satisfy constraint: Member must satisfy regular \
         expression pattern: {pattern}"
    ))
}

/// Why the `customDomainName` a request carried is not one this API accepts, or `None` when
/// it is.
///
/// Both modelled constraints of the member, in the order AWS applies them: the LENGTH first
/// — a value of the wrong length is reported as that and not as an expression it could never
/// satisfy — and then the expression.
pub fn custom_domain_name_refusal(value: &str) -> Option<String> {
    custom_domain_name_length_refusal(value).or_else(|| {
        invalid_parameter_pattern(
            CUSTOM_DOMAIN_NAME_MEMBER,
            value,
            CUSTOM_DOMAIN_NAME_PATTERN,
        )
    })
}

/// The database user the credentials are issued for: the one the IAM identity the request
/// speaks for is mapped to.
///
/// "Returns a database user name ... with temporary authorization to log in": the name is
/// the CALLER's rather than the request's — this operation's input carries no database user
/// — and the mapping from an IAM identity onto a database user is the workspace's one
/// reading of it ([`service_common::redshift_database_users`]), so the provisioned Amazon
/// Redshift control plane, the Data API and this service cannot disagree about which
/// database principal a credential belongs to. The identity is the one this emulator
/// reports as the caller ([`service_common::caller_principal`]).
pub fn caller_database_user() -> String {
    ::service_common::redshift_database_users::iam_identity_db_user(
        &::service_common::caller_principal::ambient_user_arn(),
    )
}

/// A fresh temporary database password.
///
/// Minted by — and then removed from — the emulator's credential store: the store is the
/// one component that generates secrets, so no password is ever constructed here, and the
/// secret authenticates a client to a Redshift DATABASE rather than a SigV4 request to this
/// emulator, so the emulator must not go on accepting it as one.
///
/// `None` when the store would not mint one, which the caller answers with a modelled
/// server failure rather than a success carrying no password.
pub fn mint_database_password(store: &::emulator_server::CredentialStore) -> Option<String> {
    let minted = store.create(&::emulator_server::aws_credentials::AWS_SESSION);
    let password = minted
        .secret(::emulator_server::aws_credentials::SESSION_TOKEN)
        .map(str::to_string);
    if let Err(error) = store.delete(&minted.id) {
        ::tracing::warn!(
            access_key_id = %minted.id,
            error = ?error,
            "a credential minted for a temporary database password could not be deleted"
        );
        return None;
    }
    password
}

/// A temporary database credential this service ISSUED for one workgroup's database, and
/// that the workgroup's endpoint therefore authenticates until it expires.
///
/// `expiration` is "the date and time the password in `DbPassword` expires": the pair is a
/// login for that long, so what was issued is held here and the wire admits it
/// ([`super::workgroup_data_plane`]). The record is dropped once its lifetime has run out,
/// which the clock owes ([`super::WorkgroupRecord::settle`]).
#[derive(Clone)]
pub struct IssuedDatabaseCredential {
    /// The database user the credential logs on as, exactly as the response reported it.
    pub db_user: String,
    /// The temporary password the response carried, which is the secret a login presents.
    /// Never reported by any read of this store and never logged.
    pub db_password: String,
    /// The database the request scoped the credential to (`GetCredentials$dbName`), and
    /// `None` for a request that named none — which may then log on to any database the
    /// workgroup's engine holds.
    pub db_name: Option<String>,
    /// When the credential expires, measured on the clock the store settles on.
    pub expires_at: Instant,
}

/// Written by hand rather than derived: the temporary password is a secret and no formatter
/// writes it.
impl std::fmt::Debug for IssuedDatabaseCredential {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("IssuedDatabaseCredential")
            .field("db_user", &self.db_user)
            .field("db_name", &self.db_name)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// Hold `issued` among `held`, bounded by [`ISSUED_CREDENTIALS_PER_WORKGROUP`].
pub fn issue_against(held: &mut Vec<IssuedDatabaseCredential>, issued: IssuedDatabaseCredential) {
    held.push(issued);
    if held.len() > ISSUED_CREDENTIALS_PER_WORKGROUP {
        if let Some(position) = held
            .iter()
            .enumerate()
            .min_by_key(|(_, credential)| credential.expires_at)
            .map(|(position, _)| position)
        {
            held.remove(position);
        }
    }
}

/// Drop every credential among `held` whose lifetime has run out at `now`.
///
/// Clock-owed: a credential's expiry passed whether or not anybody called, and a login
/// presenting it is refused from that instant on.
pub fn expire_issued(held: &mut Vec<IssuedDatabaseCredential>, now: Instant) {
    held.retain(|credential| credential.expires_at > now);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The documented window: the lifetime a request that names none gets, both bounds,
    /// and the refusal for a value outside them — which names the bounds and nothing of
    /// the request.
    #[test]
    fn a_duration_outside_the_documented_window_is_refused_naming_the_window() {
        let accepted = [
            ("no duration at all", None, CREDENTIAL_DURATION_DEFAULT_SECONDS),
            ("the minimum", Some(900), 900),
            ("inside the window", Some(1800), 1800),
            ("the maximum", Some(3600), 3600),
        ];
        for (case, requested, expected) in accepted {
            let duration = credential_duration(requested);
            assert_eq!(
                duration,
                Ok(Duration::from_secs(expected.unsigned_abs().into())),
                "case {case:?}: expected {expected} seconds, got {duration:?}"
            );
        }

        let refused = [
            ("one second under the minimum", 899),
            ("one second over the maximum", 3601),
            ("zero", 0),
            ("negative", -1),
            ("a day", 86_400),
        ];
        for (case, requested) in refused {
            let refusal = credential_duration(Some(requested));
            assert_eq!(
                refusal,
                Err("Token duration must be between 900 and 3600 seconds".to_string()),
                "case {case:?}: expected the documented window, got {refusal:?}"
            );
        }
    }

    /// The parameter-length refusal: the member, the LENGTH of the submitted value and the
    /// two bounds — and never the value itself, however long it was.
    #[test]
    fn a_length_refusal_reports_the_length_and_not_the_value() {
        let cases = [
            ("empty", String::new(), 0),
            ("one over the maximum", "a".repeat(254), 254),
            ("far over the maximum", "b".repeat(4096), 4096),
        ];
        for (case, value, length) in cases {
            let refusal = custom_domain_name_length_refusal(&value)
                .unwrap_or_else(|| panic!("case {case:?}: expected a refusal for {length} chars"));
            assert_eq!(
                refusal,
                format!(
                    "Invalid length for parameter customDomainName, value: {length}, valid min \
                     length: 1, valid max length: 253"
                ),
                "case {case:?}: got {refusal:?}"
            );
            assert!(
                value.is_empty() || !refusal.contains(value.as_str()),
                "case {case:?}: the refusal must not echo the value, got {refusal:?}"
            );
        }

        for (case, value) in [
            ("the shortest the bounds admit", "a".to_string()),
            ("an ordinary domain name", "analytics.example.com".to_string()),
            ("the longest the bounds admit", "c".repeat(253)),
        ] {
            assert_eq!(
                custom_domain_name_length_refusal(&value),
                None,
                "case {case:?}: expected no refusal"
            );
        }
    }

    /// What is held for one workgroup is bounded, and what has expired is dropped.
    #[test]
    fn issued_credentials_are_bounded_and_expired_ones_are_dropped() {
        let now = Instant::now();
        let mut held: Vec<IssuedDatabaseCredential> = Vec::new();
        for index in 0..(ISSUED_CREDENTIALS_PER_WORKGROUP + 10) {
            issue_against(
                &mut held,
                IssuedDatabaseCredential {
                    db_user: format!("IAM:user-{index}"),
                    db_password: "secret".to_string(),
                    db_name: None,
                    // Each one lasts longer than the last, so the record dropped when the
                    // bound is reached is the one closest to expiring.
                    expires_at: now + Duration::from_secs(u64::try_from(index + 1).unwrap_or(1)),
                },
            );
            assert!(
                held.len() <= ISSUED_CREDENTIALS_PER_WORKGROUP,
                "case {index}: expected at most {ISSUED_CREDENTIALS_PER_WORKGROUP} held, got {}",
                held.len()
            );
        }
        assert!(
            held.iter().all(|credential| credential.db_user != "IAM:user-0"),
            "expected the oldest-expiring credential dropped, got {held:?}"
        );

        let kept = held.len();
        expire_issued(&mut held, now);
        assert_eq!(
            held.len(),
            kept,
            "expected nothing expired at the instant they were issued"
        );
        expire_issued(&mut held, now + Duration::from_secs(86_400));
        assert!(
            held.is_empty(),
            "expected every credential expired, got {held:?}"
        );
    }

    /// The database a credential authorises logging on to is judged by the whole documented
    /// grammar, over the forms it generalises over: which character the name begins with,
    /// which characters it is made of, and its length. The refusal states the rule and
    /// echoes nothing of the value, and a value wrong in BOTH ways is refused for its
    /// length, which is judged first.
    #[test]
    fn a_database_name_is_judged_by_the_whole_documented_grammar() {
        let longest = format!("d{}", "e".repeat(DB_NAME_MAX_LENGTH - 1));
        let too_long = format!("9{}", "d".repeat(DB_NAME_MAX_LENGTH));
        let cases: [(&str, &str, bool); 13] = [
            ("an ordinary name", "analytics", true),
            ("mixed case", "Warehouse_1", true),
            ("every admitted punctuation character", "d_e+f.g@h-i", true),
            ("a single letter", "d", true),
            ("at the documented maximum", longest.as_str(), true),
            ("a leading digit", "9analytics", false),
            ("only digits", "2026", false),
            ("a leading underscore", "_analytics", false),
            ("a leading hyphen", "-analytics", false),
            ("a colon", "dev:main", false),
            ("a slash", "dev/main", false),
            ("a space", "data warehouse", false),
            ("a non-ASCII letter", "dév", false),
        ];
        for (case, value, admitted) in cases {
            let holds = db_name_grammar_holds(value);
            assert_eq!(
                holds, admitted,
                "case {case:?} on {value:?}: expected admitted={admitted}, got {holds}"
            );
            let refusal = db_name_refusal(value);
            if admitted {
                assert_eq!(refusal, None, "case {case:?}: expected no refusal");
            } else {
                assert_eq!(
                    refusal.as_deref(),
                    Some(db_name_grammar_refusal_message().as_str()),
                    "case {case:?} on {value:?}: expected the grammar sentence"
                );
                assert!(
                    !refusal.unwrap_or_default().contains(value),
                    "case {case:?}: the refusal must not echo the value"
                );
            }
        }

        for (case, value) in [
            ("the empty value", String::new()),
            ("one past the maximum, with a leading digit", too_long),
        ] {
            let refusal = db_name_refusal(&value);
            assert_eq!(
                refusal,
                invalid_parameter_length(
                    DB_NAME_MEMBER,
                    &value,
                    DB_NAME_MIN_LENGTH,
                    DB_NAME_MAX_LENGTH
                ),
                "case {case:?}: a length this API will not take is refused as that first, got \
                 {refusal:?}"
            );
        }
    }

    /// The reading both reported instants are derived from carries no sub-second fraction,
    /// whenever it is taken.
    #[test]
    fn the_issuance_instant_carries_no_sub_second_fraction() {
        for case in 0..8 {
            let since_epoch = issuance_instant()
                .duration_since(SystemTime::UNIX_EPOCH)
                .expect("the clock is after the epoch");
            assert_eq!(
                since_epoch.subsec_nanos(),
                0,
                "case {case}: expected a whole second, got {since_epoch:?}"
            );
        }
    }

    /// The database user is the caller's identity under the prefix its kind carries, so it
    /// is a name a client can grant to in the database.
    #[test]
    fn the_database_user_is_the_calling_identity() {
        let user = caller_database_user();
        assert!(
            user.starts_with(::service_common::redshift_database_users::IAM_IDENTITY_DB_USER_PREFIX)
                || user.starts_with(
                    ::service_common::redshift_database_users::IAM_ROLE_DB_USER_PREFIX
                ),
            "expected the database user to name the identity's kind, got {user:?}"
        );
        assert_eq!(
            user,
            caller_database_user(),
            "expected the same identity to map to one database user"
        );
    }
}
