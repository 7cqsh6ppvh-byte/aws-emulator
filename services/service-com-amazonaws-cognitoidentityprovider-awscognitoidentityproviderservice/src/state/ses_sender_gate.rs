// SPDX-License-Identifier: CC0-1.0

//! The Amazon SES identity a user pool's email is sent FROM, and whether a write
//! that names one may be stored.
//!
//! Two members of this service's model name that identity by ARN, and both document
//! it as an identity of the caller's own Amazon SES: `EmailConfigurationType.SourceArn`
//! is "the ARN of a verified email address or an address from a verified domain in
//! Amazon SES", and `NotifyConfigurationType.SourceArn` is "the ARN of the identity
//! that is associated with the sending authorization policy. This identity permits
//! Amazon Cognito to send for the email address specified in the `From` parameter"
//! (this service's model). Their `@length` and `@pattern` say only that a value is
//! shaped like an ARN; whether the identity BEHIND it is one Amazon Cognito could
//! ever send through is Amazon SES's answer, and it is asked before anything is
//! stored rather than after — in the order the sentences above put it:
//!
//! * a value that is not an email identity ARN of the caller's account names no
//!   identity of this account at all — another service's ARN, another account's, an
//!   Amazon SES ARN addressing something that is not an identity
//!   ([`email_identity_named`]) — so the write is refused with
//!   [`FOREIGN_EMAIL_IDENTITY_MESSAGE`];
//! * sending through an identity is an Amazon SES operation, so what decides whether
//!   Amazon Cognito MAY send through it is the identity's own SENDING-AUTHORIZATION
//!   POLICY set, read for the service principal this service sends as
//!   ([`COGNITO_IDP_EMAIL_SERVICE_PRINCIPAL`]) and for the pool the send is made FOR
//!   ([`sending_context`]): a set that grants that principal no send withholds it,
//!   and so does an account that holds no such identity, since an identity nobody
//!   holds carries no grant either — as does a document whose grant hinges on a
//!   condition this send carries no value for, since what the policy set has to
//!   establish is that the identity PERMITS the send;
//! * an identity that DOES authorize Amazon Cognito still sends nothing until Amazon
//!   SES has verified it, so one Amazon SES reports as not verified for sending is
//!   refused with the sentence Amazon SES's own refusal is surfaced in
//!   ([`unverified_email_identity_message`]).
//!
//! Amazon SES is reached the way the framework documents a handler reaching another
//! emulated service ([`smithy_server_runtime::OperationContext::callback`]), over an
//! in-process client, so nothing here opens a socket and the only caller-supplied
//! value that reaches its authority is a Region, read as a Region label first. The
//! decision over a policy document is the tree's one evaluation of a document against
//! `(action, resource, principal)` ([`service_common::iam_authorization`]).
//!
//! An answer that is NOT Amazon SES stating the identity's own facts — an emulator
//! with no Amazon SES mounted beside this one, a lookup that failed for any other
//! reason — establishes nothing, so it refuses nothing: the configuration is then
//! written exactly as it was before any of this was asked. A refusal always rests on
//! what Amazon SES said.
//!
//! The three verdicts are this module's; the error CLASS each one travels in belongs
//! to the operation that asked, because the operations that name an email sender word
//! the same verdict differently — a user-pool write states that Amazon Cognito may
//! not use the identity, while a risk-configuration write states which principal the
//! identity has not authorized.

use super::*;

/// The service namespace an email identity's ARN names: the namespace BOTH Amazon
/// SES APIs over the account's identities publish their identities under.
const SES_ARN_VENDOR: &str = "ses";

/// The resource type an email identity's ARN addresses, as the resource field's
/// first label: `identity/<identity>`.
const SES_IDENTITY_RESOURCE_TYPE: &str = "identity";

/// The service principal an Amazon SES sending-authorization policy names when it
/// authorizes Amazon Cognito to send through the identity — the sending side of this
/// service, which is a principal of its own and not the one a role is assumed as
/// ([`COGNITO_IDP_SERVICE_PRINCIPAL`]).
///
/// Both spellings are presented to the policy, because a document that names either
/// of them names this sender ([`sending_principals`]).
const COGNITO_IDP_EMAIL_SERVICE_PRINCIPAL: &str = "email.cognito-idp.amazonaws.com";

/// The Amazon SES actions a message Amazon Cognito sends through the identity is sent
/// by.
///
/// A sending-authorization policy that admits ANY of them admits the send, because
/// which one carries a particular message is Amazon Cognito's own choice and not the
/// caller's: a pool's notification mail and its verification mail travel through the
/// same identity.
const SES_SEND_ACTIONS: &[&str] = &[
    "ses:SendEmail",
    "ses:SendRawEmail",
    "ses:SendTemplatedEmail",
    "ses:SendBulkTemplatedEmail",
];

/// The host Amazon SES answers on, which is the endpoint prefix its model publishes
/// (`email`), so a request this gate makes is signed and routed as Amazon SES's.
const SES_ENDPOINT_PREFIX: &str = "email";

/// What Amazon SES answers about the email identity a write names it should send
/// through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmailSender {
    /// Nothing Amazon SES said refuses the write: the identity authorizes this
    /// service and is verified for sending — or no Amazon SES answered at all, which
    /// establishes nothing (the module docs).
    Usable,
    /// The value names no email identity of the caller's account:
    /// [`FOREIGN_EMAIL_IDENTITY_MESSAGE`].
    ForeignArn,
    /// The account's identity grants this service no send through it:
    /// [`EMAIL_IDENTITY_NOT_ALLOWED_MESSAGE`] on a user-pool write,
    /// [`NOTIFY_SENDING_AUTHORIZATION_MESSAGE`] on a risk-configuration write.
    WithholdsSending,
    /// The identity authorizes this service and Amazon SES has not verified it for
    /// sending, carrying the identity the write named — so the refusal states the
    /// value the request carried ([`unverified_email_identity_message`]) rather than
    /// reading it back off the request.
    Unverified { identity_arn: String },
}

/// The sentence a write naming an ARN that is no email identity of the caller's
/// account is refused with. Fixed text, naming neither the value nor the account.
pub const FOREIGN_EMAIL_IDENTITY_MESSAGE: &str = "Email arn does not belong to your account.";

/// The sentence a USER-POOL write is refused with when the identity it names grants
/// this service no send through it. Fixed text: the defect is the same one for every
/// such identity.
pub const EMAIL_IDENTITY_NOT_ALLOWED_MESSAGE: &str = "Cognito is not allowed to use your email identity";

/// The sentence a RISK-CONFIGURATION write is refused with for that same verdict,
/// which names the principal the identity has not authorized and the document to
/// repair. Fixed text.
pub const NOTIFY_SENDING_AUTHORIZATION_MESSAGE: &str =
    "'cognito-idp.amazonaws.com' principal is not authorized to send emails from the configured \
     'from email address'. Please review sending authorization policy on your Amazon SES identity";

/// How Amazon SES's refusal to send from an unverified identity is surfaced: the
/// error Amazon Cognito received, with the Region the send was made in and the
/// identity the request named as its variable parts.
///
/// The Region is stated as Amazon SES states it in that sentence, in upper case,
/// and is the Region the request reached; the identity is the value the request
/// carried.
#[must_use]
pub fn unverified_email_identity_message(region: &str, source_arn: &str) -> String {
    format!(
        "Cognito received the following error from Amazon SES when attempting to send email: \
         Email address is not verified. The following identities failed the check in region {}: \
         {source_arn}",
        region.to_uppercase()
    )
}

/// What Amazon SES answers about `source_arn` as the sender of the pool
/// `user_pool_arn` names, or [`EmailSender::Usable`] where there is nothing to ask
/// about.
///
/// `region` is the Region the request was signed for, which is the Region the pool
/// lives in: an identity is a regional resource of Amazon SES, so it is resolved
/// THERE. `user_pool_arn` is the pool the send would be made FOR, which is what the
/// policy decision presents as its source ([`sending_context`]). `source_arn` is the
/// value the write would store, so the same question is asked of the same member
/// whichever operation wrote it; a write that names no sender asks nothing.
///
/// A READ of Amazon SES: it asks and judges, and changes nothing there. Await it with
/// no state guard held.
pub async fn email_sender_verdict(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    user_pool_arn: &str,
    source_arn: Option<&str>,
) -> EmailSender {
    let Some(source_arn) = source_arn.filter(|arn| !arn.is_empty()) else {
        return EmailSender::Usable;
    };
    // Answered from the value alone: an ARN that is no email identity of this
    // account names nothing for Amazon SES to resolve.
    let Some(identity) = email_identity_named(source_arn) else {
        return EmailSender::ForeignArn;
    };
    let Some(client) = sesv2_client(ctx, region) else {
        return EmailSender::Usable;
    };
    let held = match client
        .get_email_identity()
        .email_identity(identity)
        .send()
        .await
    {
        Ok(held) => held,
        Err(error) => {
            if error
                .as_service_error()
                .is_some_and(::aws_sdk_sesv2::operation::get_email_identity::GetEmailIdentityError::is_not_found_exception)
            {
                // The account holds no such identity, so no sending-authorization
                // policy of it grants this service anything: the same verdict as an
                // identity whose policies withhold the send.
                return EmailSender::WithholdsSending;
            }
            // Visible to an operator: an answer nothing can be read from establishes
            // nothing, so without this line it would be indistinguishable from an
            // identity Amazon SES resolved. The caller's own value is rendered in its
            // escaped `Debug` form, so a value carrying a newline cannot forge a log
            // line.
            ::tracing::debug!(
                email_identity = ?source_arn,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "Amazon SES stated nothing about the email identity this write names, so the \
                 identity's own preconditions are not applied to it"
            );
            return EmailSender::Usable;
        }
    };
    if withholds_sending(held.policies(), source_arn, user_pool_arn) {
        return EmailSender::WithholdsSending;
    }
    // "The ARN of a VERIFIED email address or an address from a VERIFIED domain in
    // Amazon SES" (`EmailConfigurationType.SourceArn` in this service's model): an
    // identity Amazon SES has not verified for sending could never deliver.
    if !held.verified_for_sending_status() {
        return EmailSender::Unverified {
            identity_arn: source_arn.to_string(),
        };
    }
    EmailSender::Usable
}

/// The email identity `source_arn` names, or `None` when it names no email identity
/// of the caller's account.
///
/// Three readings, in the order they narrow: the ARN is well formed (the tree's one
/// parse, [`service_common::arn::parse`]), its service namespace is Amazon SES's and
/// its account is the account this emulator serves, and its resource addresses an
/// IDENTITY rather than another Amazon SES resource. The value handed back is the
/// identity as the ARN spells it, which is what Amazon SES holds it under.
#[must_use]
pub fn email_identity_named(source_arn: &str) -> Option<&str> {
    let arn = ::service_common::arn::parse(source_arn)?;
    if arn.vendor != SES_ARN_VENDOR || arn.account != ::engine::emulator_account_id() {
        return None;
    }
    let (resource_type, identity) = arn.resource.split_once('/')?;
    (resource_type == SES_IDENTITY_RESOURCE_TYPE && !identity.is_empty()).then_some(identity)
}

/// Whether the identity's sending-authorization policy set `policies` WITHHOLDS from
/// Amazon Cognito the send `identity_arn` names, for the pool `user_pool_arn` names.
///
/// The decision is taken for the principal this service sends as
/// ([`sending_principals`]) over the actions a message is sent by
/// ([`SES_SEND_ACTIONS`]), each against the identity the request named — the resource
/// a sending-authorization policy is attached to. That principal is the whole
/// question: a service principal holds no identity-based policy, so a set no document
/// of which admits the send withholds it, whatever the same documents delegate to the
/// identity's owning account.
///
/// `true` on the two readings that withhold the send — a document that DENIES it, and
/// a set no document of which allows it, the absent set included — and `false` only
/// where a document admits an action no other document denies.
///
/// A document whose bearing on the send hinges on a condition key this send carries
/// no value for admits nothing, so it withholds: that the identity PERMITS Amazon
/// Cognito to send is something the policy set has to establish, and a clause this
/// evaluation cannot settle establishes it for no send.
fn withholds_sending(
    policies: Option<&::std::collections::HashMap<String, String>>,
    identity_arn: &str,
    user_pool_arn: &str,
) -> bool {
    // An identity that carries no policy at all authorizes nobody.
    let Some(policies) = policies.filter(|policies| !policies.is_empty()) else {
        return true;
    };
    let documents: Vec<::service_common::iam_authorization::PreparedDocument> = policies
        .values()
        .map(|document| ::service_common::iam_authorization::PreparedDocument::read(document))
        .collect();
    let principals = sending_principals();
    let context = sending_context(user_pool_arn);
    let published: Vec<&str> = context.iter().map(|(key, _)| key.as_str()).collect();
    !SES_SEND_ACTIONS.iter().any(|action| {
        let request =
            ::service_common::iam_authorization::Request::new(action, identity_arn, &principals)
                .with_context(&context)
                .with_published_keys(&published);
        admits(&documents, &request)
    })
}

/// Whether `documents` ADMIT `request`: IAM's own order over a set of resource-based
/// documents, where an explicit `Deny` in any of them wins and otherwise one `Allow`
/// suffices.
///
/// A document that states NEITHER for this request admits nothing — the reading a
/// clause over a condition key the request carries no value for gets, since such a
/// clause is undecided and an undecided statement never grants.
fn admits(
    documents: &[::service_common::iam_authorization::PreparedDocument],
    request: &::service_common::iam_authorization::Request<'_>,
) -> bool {
    let mut allowed = false;
    for document in documents {
        match ::service_common::iam_authorization::resource_outcome_prepared(document, request)
            .decision
        {
            ::service_common::iam_authorization::Decision::Denied => return false,
            ::service_common::iam_authorization::Decision::Allowed => allowed = true,
            ::service_common::iam_authorization::Decision::NotStated => {}
        }
    }
    allowed
}

/// Every spelling of the principal this service sends an identity's mail as, as a
/// sending-authorization policy may name it.
///
/// Amazon Cognito's email sender is its own service principal
/// ([`COGNITO_IDP_EMAIL_SERVICE_PRINCIPAL`]); the service's plain principal
/// ([`COGNITO_IDP_SERVICE_PRINCIPAL`]) is presented beside it, because a document
/// naming the service rather than its sender is naming this sender too.
fn sending_principals() -> Vec<String> {
    vec![
        COGNITO_IDP_EMAIL_SERVICE_PRINCIPAL.to_string(),
        COGNITO_IDP_SERVICE_PRINCIPAL.to_string(),
    ]
}

/// The condition keys the send Amazon Cognito makes through the identity for the pool
/// `user_pool_arn` names really carries, as the values a sending-authorization policy
/// is written against.
///
/// Two: the resource the send is made FOR and the account that owns it — the pair
/// every call this service makes on a pool's behalf presents
/// ([`SOURCE_ARN_CONDITION_KEY`], the same pair a pool's SMS caller role is assumed
/// under and its encryption key is read under). Both are declared as keys this
/// request models, so a policy narrowed to one pool or one account is read as the
/// grant it is.
fn sending_context(user_pool_arn: &str) -> Vec<(String, String)> {
    let account = ::service_common::arn::parse(user_pool_arn)
        .map(|parsed| parsed.account.to_string())
        .filter(|account| !account.is_empty())
        .unwrap_or_else(|| ::engine::emulator_account_id().to_string());
    vec![
        (
            SOURCE_ARN_CONDITION_KEY.to_string(),
            user_pool_arn.to_string(),
        ),
        (SOURCE_ACCOUNT_CONDITION_KEY.to_string(), account),
    ]
}

/// The Amazon SES client this gate puts its question through, for the Region the
/// identity lives in.
///
/// That Region is CALLER-SUPPLIED text and here it ends up in an endpoint URL's
/// AUTHORITY, so it is read as a Region LABEL rather than interpolated as given:
/// `None` for a value that would name an authority the caller chose, in which case no
/// lookup is made at all.
///
/// The endpoint URL names Amazon SES's public host so the request is signed and
/// routed as Amazon SES's, but the TRANSPORT is the emulator's own in-process
/// connector. Being in-process, the client disables what a network client needs and
/// this one cannot have: retries, timeouts, stalled-stream protection and identity
/// caching each need a sleep implementation the callback transport is not given. The
/// credentials the callback hands over are the emulator's own: the caller's
/// `Authorization` header is never forwarded.
#[must_use]
fn sesv2_client(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
) -> Option<::aws_sdk_sesv2::Client> {
    let region = ::service_common::arn::region_label(region)?;
    let config = ::aws_sdk_sesv2::Config::builder()
        .behavior_version(::aws_sdk_sesv2::config::BehaviorVersion::latest())
        .http_client(ctx.callback().http_client())
        .credentials_provider(ctx.callback().aws_credentials_provider())
        .region(::aws_sdk_sesv2::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://{SES_ENDPOINT_PREFIX}.{region}.amazonaws.com"))
        .retry_config(::aws_sdk_sesv2::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_sesv2::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_sesv2::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_sesv2::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    Some(::aws_sdk_sesv2::Client::from_conf(config))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a value names an email identity of the caller's account only when it is
    /// a well-formed ARN whose service namespace is Amazon SES's, whose account is
    /// this account, and whose resource addresses an identity.
    ///
    /// The rows differ along what the rule generalises over: the SERVICE the ARN
    /// names, the ACCOUNT it names, the Amazon SES RESOURCE TYPE it addresses, the
    /// class of identity (an address, a domain), the Region field, and values that
    /// are no ARN at all.
    #[test]
    fn only_an_email_identity_arn_of_this_account_names_an_identity() {
        let account = ::engine::emulator_account_id();
        let rows: Vec<(&str, String, Option<&str>)> = vec![
            (
                "a domain identity of this account",
                format!("arn:aws:ses:us-east-1:{account}:identity/example.com"),
                Some("example.com"),
            ),
            (
                "an address identity of this account",
                format!("arn:aws:ses:eu-west-1:{account}:identity/sender@example.com"),
                Some("sender@example.com"),
            ),
            (
                "another service's ARN in this account",
                format!("arn:aws:sns:us-east-1:{account}:notifications"),
                None,
            ),
            (
                "this service's own ARN in this account",
                format!("arn:aws:cognito-idp:us-east-1:{account}:userpool/us-east-1_abc123"),
                None,
            ),
            (
                "an Amazon SES ARN of another account",
                "arn:aws:ses:us-east-1:111111111111:identity/example.com".to_string(),
                None,
            ),
            (
                "an Amazon SES ARN addressing something other than an identity",
                format!("arn:aws:ses:us-east-1:{account}:configuration-set/newsletters"),
                None,
            ),
            (
                "an Amazon SES ARN naming no identity after the resource type",
                format!("arn:aws:ses:us-east-1:{account}:identity/"),
                None,
            ),
            (
                "an Amazon SES ARN with no resource type at all",
                format!("arn:aws:ses:us-east-1:{account}:example.com"),
                None,
            ),
            (
                "a bare identity that is no ARN",
                "example.com".to_string(),
                None,
            ),
        ];
        for (case, value, expected) in rows {
            let actual = email_identity_named(&value);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?} for {value:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a sending-authorization policy set admits the send only where one of its
    /// documents allows an Amazon SES send action for this service's sending
    /// principal on this identity, with no document denying it.
    ///
    /// The rows differ along what the rule generalises over: whether a set is present
    /// at all, which PRINCIPAL spelling a document names, which send ACTION it
    /// admits, whether its conditions cover this pool and this account or hinge on a
    /// key this send carries no value for, how many documents the set carries, and
    /// whether one of them denies.
    #[test]
    fn a_policy_set_admits_the_send_only_where_a_document_allows_it() {
        let account = ::engine::emulator_account_id();
        let identity = format!("arn:aws:ses:us-east-1:{account}:identity/example.com");
        let pool = format!("arn:aws:cognito-idp:us-east-1:{account}:userpool/us-east-1_abc123");
        let other_pool =
            format!("arn:aws:cognito-idp:us-east-1:{account}:userpool/us-east-1_zzz999");
        let statement = |principal: &str, action: &str, condition: &str| {
            format!(
                "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Allow\",\
                 \"Principal\":{{\"Service\":\"{principal}\"}},\"Action\":\"{action}\",\
                 \"Resource\":\"{identity}\"{condition}}}]}}"
            )
        };
        let scoped_to = |pool: &str| {
            format!(
                ",\"Condition\":{{\"StringEquals\":{{\"aws:SourceAccount\":\"{account}\"}},\
                 \"ArnLike\":{{\"aws:SourceArn\":\"{pool}\"}}}}"
            )
        };
        let deny = format!(
            "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Deny\",\
             \"Principal\":\"*\",\"Action\":\"ses:SendEmail\",\"Resource\":\"{identity}\"}}]}}"
        );
        let rows = vec![
            PolicySetCase {
                case: "no policy set at all",
                documents: None,
                withholds: true,
            },
            PolicySetCase {
                case: "an empty policy set",
                documents: Some(vec![]),
                withholds: true,
            },
            PolicySetCase {
                case: "the sending service principal, unconditioned",
                documents: Some(vec![statement(
                    COGNITO_IDP_EMAIL_SERVICE_PRINCIPAL,
                    "ses:SendEmail",
                    "",
                )]),
                withholds: false,
            },
            PolicySetCase {
                case: "the plain service principal, unconditioned",
                documents: Some(vec![statement(
                    COGNITO_IDP_SERVICE_PRINCIPAL,
                    "ses:SendEmail",
                    "",
                )]),
                withholds: false,
            },
            PolicySetCase {
                case: "another send action",
                documents: Some(vec![statement(
                    COGNITO_IDP_EMAIL_SERVICE_PRINCIPAL,
                    "ses:SendRawEmail",
                    "",
                )]),
                withholds: false,
            },
            PolicySetCase {
                case: "every Amazon SES action",
                documents: Some(vec![statement(
                    COGNITO_IDP_EMAIL_SERVICE_PRINCIPAL,
                    "ses:*",
                    "",
                )]),
                withholds: false,
            },
            PolicySetCase {
                case: "another service's principal",
                documents: Some(vec![statement(
                    "events.amazonaws.com",
                    "ses:SendEmail",
                    "",
                )]),
                withholds: true,
            },
            PolicySetCase {
                case: "an action that is no send",
                documents: Some(vec![statement(
                    COGNITO_IDP_EMAIL_SERVICE_PRINCIPAL,
                    "ses:GetIdentityPolicies",
                    "",
                )]),
                withholds: true,
            },
            PolicySetCase {
                case: "conditioned on this pool and this account",
                documents: Some(vec![statement(
                    COGNITO_IDP_EMAIL_SERVICE_PRINCIPAL,
                    "ses:SendEmail",
                    &scoped_to(&pool),
                )]),
                withholds: false,
            },
            PolicySetCase {
                case: "conditioned on another pool",
                documents: Some(vec![statement(
                    COGNITO_IDP_EMAIL_SERVICE_PRINCIPAL,
                    "ses:SendEmail",
                    &scoped_to(&other_pool),
                )]),
                withholds: true,
            },
            PolicySetCase {
                // The send presents the pool and the account it is made for and
                // nothing else, so a grant hinging on any other condition key is one
                // this send cannot be shown to satisfy.
                case: "conditioned on a key this send carries no value for",
                documents: Some(vec![statement(
                    COGNITO_IDP_EMAIL_SERVICE_PRINCIPAL,
                    "ses:SendEmail",
                    ",\"Condition\":{\"IpAddress\":{\"aws:SourceIp\":\"203.0.113.0/24\"}}",
                )]),
                withholds: true,
            },
            PolicySetCase {
                case: "one document of several admits the send",
                documents: Some(vec![
                    statement("events.amazonaws.com", "ses:SendEmail", ""),
                    statement(COGNITO_IDP_EMAIL_SERVICE_PRINCIPAL, "ses:SendEmail", ""),
                ]),
                withholds: false,
            },
            PolicySetCase {
                case: "a document denies what another admits",
                documents: Some(vec![
                    statement(COGNITO_IDP_EMAIL_SERVICE_PRINCIPAL, "ses:SendEmail", ""),
                    deny.clone(),
                ]),
                withholds: true,
            },
        ];
        for row in rows {
            // The policy NAME a document is attached under bears on nothing here, so
            // each row's documents are keyed by their position in the set.
            let held = row.documents.map(|documents| {
                documents
                    .into_iter()
                    .enumerate()
                    .map(|(index, document)| (format!("Policy{index}"), document))
                    .collect::<::std::collections::HashMap<String, String>>()
            });
            let case = row.case;
            let expected = row.withholds;
            let actual = withholds_sending(held.as_ref(), &identity, &pool);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected the set to withhold the send = {expected}, got {actual}"
            );
        }
    }

    /// One row of the policy-set table: the sending-authorization documents the
    /// identity carries — `None` for an identity carrying no set at all — and whether
    /// the set withholds the send.
    struct PolicySetCase {
        case: &'static str,
        documents: Option<Vec<String>>,
        withholds: bool,
    }

    /// RULE: the sentence an unverified identity is refused with states the Region
    /// the send was made in, in upper case, and the identity the request named.
    ///
    /// The rows differ along the case the Region arrives in and the class of
    /// identity the ARN names.
    #[test]
    fn the_unverified_sentence_states_the_region_in_upper_case() {
        let rows = [
            (
                "a lower-case Region and a domain identity",
                "us-west-2",
                "arn:aws:ses:us-west-2:000000000000:identity/example.com",
                "US-WEST-2",
            ),
            (
                "a Region already in upper case and an address identity",
                "EU-CENTRAL-1",
                "arn:aws:ses:eu-central-1:000000000000:identity/sender@example.com",
                "EU-CENTRAL-1",
            ),
        ];
        for (case, region, source_arn, stated) in rows {
            let actual = unverified_email_identity_message(region, source_arn);
            let expected = format!(
                "Cognito received the following error from Amazon SES when attempting to send \
                 email: Email address is not verified. The following identities failed the check \
                 in region {stated}: {source_arn}"
            );
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
