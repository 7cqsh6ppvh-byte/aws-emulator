// SPDX-License-Identifier: CC0-1.0

//! The customer managed key a user pool is encrypted at rest under, and whether a
//! pool write may be stored against it.
//!
//! `KeyConfiguration.KmsKeyArn` is "the Amazon Resource Name (ARN) of the KMS key
//! used for encryption" (`KeyConfigurationType.KmsKeyArn` in this service's
//! model), so a pool written with one is a pool whose data this service will have
//! to seal with that key. The member's `@length` and `@pattern` say only that a
//! value is shaped like an ARN; whether the key BEHIND it is one this service
//! could ever generate a data key with is the key service's answer, and it is
//! asked before the pool is stored rather than after:
//!
//! * an ARN whose resource is an ALIAS names no key at all — an alias is a
//!   display name that KMS resolves to a key and that a caller may re-point at
//!   another key — so the request is told to name the key itself
//!   ([`alias_is_not_a_key_message`]);
//! * a key this Region's endpoint does not hold is a key nothing could be sealed
//!   with ([`key_absent_message`]), which is also what an ARN naming another
//!   Region is: a KMS key is a regional resource;
//! * using a key is a KMS operation, so what decides whether Amazon Cognito MAY
//!   use it is the key's own KEY POLICY, read for the service principal this
//!   service calls KMS as ([`key_not_authorized_message`]): that principal holds
//!   no identity-based policy and no grant can name one, which leaves the key
//!   policy the whole authority over that use;
//! * data at rest is sealed with a symmetric encryption key, so a key of any
//!   other key spec — an asymmetric key, an HMAC key — could never generate the
//!   pool's data key ([`key_spec_message`]).
//!
//! The key service is reached the way the framework documents a handler reaching
//! another emulated service
//! ([`smithy_server_runtime::OperationContext::callback`]), over the client the
//! tree puts every question about a caller-supplied key through
//! ([`service_common::kms_key::kms_client`]), so nothing here opens a socket and
//! the only caller-supplied value that reaches its authority is a Region, read as
//! a Region label first. The decision over the key policy is the tree's one
//! evaluation of a policy document against `(action, resource, principal)`
//! ([`service_common::iam_authorization`]).
//!
//! An answer that is NOT the key service stating the key's own facts — an
//! emulator with no key service mounted beside this one, a lookup that failed for
//! any other reason, a policy that could not be read — establishes nothing, so it
//! refuses nothing: the pool is then written exactly as it was before any of this
//! was asked. A refusal always rests on what the key service said.
//!
//! Every sentence here is THIS service's own, and so is the error class it travels
//! in: the operations that write a pool — `CreateUserPool` and `UpdateUserPool` —
//! ask the same question of the same member and answer it with the same sentence.

use super::*;

/// The `KeySpec` of the one kind of key a pool's data is sealed under: the
/// symmetric encryption key spec (`SYMMETRIC_DEFAULT` in the key service's
/// `KeySpec` enumeration, the spec whose keys perform `GenerateDataKey`).
///
/// Named once, because the same spelling is both what the key the request names is
/// compared against and what the refusal states the pool expects
/// ([`key_spec_message`]).
pub const SYMMETRIC_ENCRYPTION_KEY_SPEC: &str = "SYMMETRIC_DEFAULT";

/// The KMS operation Amazon Cognito performs on the key when a pool write names
/// one: the key is resolved and read before the configuration is stored, and the
/// key policy has to admit that read.
const DESCRIBE_KEY_ACTION: &str = "kms:DescribeKey";

/// The condition key naming the service a KMS request was made THROUGH, whose
/// value is that service's regional endpoint name — the key a key policy written
/// for one service is scoped by.
const VIA_SERVICE_CONDITION_KEY: &str = "kms:ViaService";

/// The condition key naming the account whose credentials the KMS request was made
/// under.
const CALLER_ACCOUNT_CONDITION_KEY: &str = "kms:CallerAccount";

/// The sentence a pool write is refused with when the value it names is an ALIAS
/// rather than a key, with the identifier the request carried as its one variable
/// part.
///
/// An alias resolves to a key and can be re-pointed at another one, so the stored
/// configuration would name a resource whose key could change under the pool: the
/// request is told which value to send instead.
#[must_use]
pub fn alias_is_not_a_key_message(identifier: &str) -> String {
    format!("KMS key {identifier} is an alias. Specify the ARN of the KMS key instead.")
}

/// The sentence a pool write is refused with when this Region's endpoint holds no
/// key the value names, with that value as its one variable part.
///
/// A KMS key is a regional resource, so an ARN naming another Region names no key
/// here either.
#[must_use]
pub fn key_absent_message(identifier: &str) -> String {
    format!("KMS Key {identifier} does not exist")
}

/// The sentence a pool write is refused with when the key's own policy does not let
/// Amazon Cognito read the key, with the value the request carried as its one
/// variable part.
///
/// It states the operation that was refused and the three readings that produce
/// that refusal, because a service principal reaches a key under the key policy
/// alone: there is no identity-based policy and no grant to repair instead.
#[must_use]
pub fn key_not_authorized_message(identifier: &str) -> String {
    format!(
        "Cognito is not authorized to perform: {DESCRIBE_KEY_ACTION} on KMS Key {identifier} \
         because the resource does not exist in this Region, no resource-based policies allow \
         access, or a resource-based policy explicitly denies access"
    )
}

/// The sentence a pool write is refused with when the key the value names is not a
/// symmetric encryption key: the value the request carried and the key spec a
/// pool's data is sealed under.
#[must_use]
pub fn key_spec_message(identifier: &str) -> String {
    format!(
        "KMS Key {identifier} does not meet expected KeySpec:{SYMMETRIC_ENCRYPTION_KEY_SPEC}."
    )
}

/// The refusal a user-pool write earns for the `KeyConfiguration` it would store,
/// or `None` where nothing the key service answered refuses it.
///
/// `region` is the Region the request was signed for, which is the Region the pool
/// lives in: the key is resolved THERE, so a key of another Region is one this
/// pool's endpoint does not hold. `user_pool_arn` is the pool the key would be used
/// FOR, which is what the read presents as its source
/// ([`describe_context`]). `configuration` is the EFFECTIVE configuration of
/// the request — what the pool would hold once it is written — so the same question
/// is asked of the same values whichever operation wrote it.
///
/// A READ of the key service: it asks and judges, and changes nothing there. Await
/// it with no state guard held.
pub async fn pool_encryption_key_refusal(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    user_pool_arn: &str,
    configuration: &KeyConfigurationType,
) -> Option<String> {
    let identifier = configuration
        .kms_key_arn
        .as_deref()
        .filter(|identifier| !identifier.is_empty())?;
    // Answered from the value alone: an alias names no key to resolve, so there is
    // nothing to ask the key service about.
    if names_an_alias(identifier) {
        return Some(alias_is_not_a_key_message(identifier));
    }
    let client = ::service_common::kms_key::kms_client(ctx, region)?;
    let described = match client.describe_key().key_id(identifier).send().await {
        Ok(described) => described,
        Err(error) => {
            if error.as_service_error().is_some_and(|refusal| {
                refusal.is_not_found_exception() || refusal.is_invalid_arn_exception()
            }) {
                return Some(key_absent_message(identifier));
            }
            // Visible to an operator: an answer nothing can be read from establishes
            // nothing, so without this line it would be indistinguishable from a key
            // the key service resolved. The caller's own value is rendered in its
            // escaped `Debug` form, so an identifier carrying a newline cannot forge
            // a log line.
            ::tracing::debug!(
                kms_key = ?identifier,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "the key service stated nothing about the key this user-pool write names, so \
                 the key's own preconditions are not applied to it"
            );
            return None;
        }
    };
    // A key the key service reported no facts for establishes nothing, so it
    // refuses nothing.
    let metadata = described.key_metadata()?;
    // A key policy's `Resource` element is `*`, which means the key the policy is
    // attached to, so the resource the decision is taken over is the key's own ARN
    // as the key service reports it — falling back to the value the request named
    // where it reported none.
    let key_arn = metadata.arn().unwrap_or(identifier).to_string();
    match client.get_key_policy().key_id(identifier).send().await {
        Ok(answered) => {
            if answered.policy().is_some_and(|policy| {
                withholds_cognito_describe(policy, region, user_pool_arn, &key_arn)
            }) {
                return Some(key_not_authorized_message(identifier));
            }
        }
        Err(error) => {
            if error.as_service_error().is_some_and(|refusal| {
                refusal.is_not_found_exception() || refusal.is_invalid_arn_exception()
            }) {
                return Some(key_absent_message(identifier));
            }
            ::tracing::debug!(
                kms_key = ?identifier,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "the key service stated no key policy for the key this user-pool write names, \
                 so the key is not judged against one"
            );
        }
    }
    // A key spec the key service did not state refuses nothing; only a spec it
    // stated that is not the symmetric encryption one does.
    if metadata
        .key_spec()
        .is_some_and(|spec| spec.as_str() != SYMMETRIC_ENCRYPTION_KEY_SPEC)
    {
        return Some(key_spec_message(identifier));
    }
    None
}

/// Whether `identifier` names an ALIAS rather than a key — in either spelling an
/// alias takes, the alias ARN and the bare alias name.
///
/// The alias NAME itself is read the way the tree reads one
/// ([`service_common::kms_key::names_an_alias_name`]); what this adds is that an
/// ARN carries that name as its resource.
fn names_an_alias(identifier: &str) -> bool {
    let resource = ::service_common::arn::parse(identifier).map_or(identifier, |arn| arn.resource);
    ::service_common::kms_key::names_an_alias_name(resource)
}

/// Whether `policy` WITHHOLDS from Amazon Cognito the read of the key `key_arn`
/// names, for the pool `user_pool_arn` names.
///
/// The decision is taken for the service principal this service calls the key
/// service as ([`COGNITO_IDP_SERVICE_PRINCIPAL`]) and over the operation a pool
/// write performs on the key ([`DESCRIBE_KEY_ACTION`]). That principal is the
/// whole question: a service principal holds no identity-based policy and no grant
/// can name one, so a key policy that says nothing about it withholds the read,
/// whatever the same document delegates to the key's owning account.
///
/// `true` on the two readings that withhold it — a statement that DENIES the read,
/// and a document no statement of which allows it — and `false` for everything
/// else, the document whose only bearing on this read hinges on a condition key
/// this request carries no value for included: such a statement decides nothing,
/// and so withholds nothing (the module docs' rule, that a refusal rests on what
/// was established).
fn withholds_cognito_describe(
    policy: &str,
    region: &str,
    user_pool_arn: &str,
    key_arn: &str,
) -> bool {
    let principals = [COGNITO_IDP_SERVICE_PRINCIPAL.to_string()];
    let context = describe_context(region, user_pool_arn);
    let published: Vec<&str> = context.iter().map(|(key, _)| key.as_str()).collect();
    let request =
        ::service_common::iam_authorization::Request::new(DESCRIBE_KEY_ACTION, key_arn, &principals)
            .with_context(&context)
            .with_published_keys(&published);
    let outcome = ::service_common::iam_authorization::resource_outcome_prepared(
        &::service_common::iam_authorization::PreparedDocument::read(policy),
        &request,
    );
    match outcome.decision {
        ::service_common::iam_authorization::Decision::Allowed => false,
        ::service_common::iam_authorization::Decision::Denied => true,
        ::service_common::iam_authorization::Decision::NotStated => {
            outcome.required_context_keys.is_empty()
        }
    }
}

/// The condition keys the read Amazon Cognito makes on the key for the pool
/// `user_pool_arn` names really carries, as the values a key policy is written
/// against.
///
/// Four: the service the key request is made THROUGH and the account it is made
/// under, which are the keys the key service's own request context carries, and the
/// resource the call is made FOR with the account that owns it, which are the keys
/// every call this service makes on a pool's behalf presents
/// ([`SOURCE_ARN_CONDITION_KEY`], the same pair a pool's SMS caller role is
/// assumed under). Every one of them is declared as a key this request models, so a
/// key policy narrowed by any of them is read as the grant it is.
fn describe_context(region: &str, user_pool_arn: &str) -> Vec<(String, String)> {
    let account = ::engine::emulator_account_id().to_string();
    vec![
        (
            VIA_SERVICE_CONDITION_KEY.to_string(),
            format!("{SIGNING_NAME}.{region}.amazonaws.com"),
        ),
        (CALLER_ACCOUNT_CONDITION_KEY.to_string(), account.clone()),
        (
            SOURCE_ARN_CONDITION_KEY.to_string(),
            user_pool_arn.to_string(),
        ),
        (SOURCE_ACCOUNT_CONDITION_KEY.to_string(), account),
    ]
}
