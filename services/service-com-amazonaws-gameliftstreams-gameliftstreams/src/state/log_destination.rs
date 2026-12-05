// SPDX-License-Identifier: CC0-1.0

//! Whether the Amazon S3 bucket an application's log destination names is open to the log
//! files THIS service writes into it.
//!
//! An application that collects logs names the place they go
//! (`ApplicationLogOutputUri`), and the service performs that write itself: "Amazon GameLift
//! Streams uploads log files to the Amazon S3 bucket that you specify in
//! ApplicationLogOutputUri at the end of a stream session". The permission for it is the
//! BUCKET's — "The log bucket must have permissions that give Amazon GameLift Streams access
//! to write the log files" — so a destination whose bucket opens nothing to this service is a
//! permission the caller has to correct, and the operation that configures the destination
//! refuses it rather than storing a place no log file could ever reach.
//!
//! The question is put to this emulator's own Amazon S3, the way every emulated service
//! reaches another: the AWS SDK driven over the in-process transport through the operation
//! callback, built by the one shared constructor ([`service_common::s3_client`]). No socket is
//! opened and nothing outside this process is reachable from it, so the policy a caller
//! attached with `PutBucketPolicy` is the policy this read judges, and a `DeleteBucketPolicy`
//! is observable here at the next call.
//!
//! What that policy SAYS is decided by the tree's one evaluation of a resource policy
//! ([`service_common::iam_authorization`]), asked about the write this service would make:
//! the [`LOG_FILE_WRITE`] of a log file at the location the destination names, as this
//! service's own [`SERVICE_PRINCIPAL`], carrying the two global condition keys a grant to a
//! service principal is scoped by — the application the logs belong to and its account.
//!
//! Only what the object store ANSWERED establishes anything, which is the rule every
//! cross-service precondition in this tree follows: the destination is refused where the store
//! SAID that nothing opens the bucket — it holds no policy for it, or holds no such bucket —
//! or where the policy in force DENIES this service the write. A policy in force that this
//! evaluation cannot settle is not a refusal: a grant may be scoped by condition keys only the
//! real service carries, and refusing on evidence this emulator does not have would deny a
//! call AWS permits. A value naming no bucket at all, an emulator assembled with no Amazon S3
//! to ask, and an answer that could not be read likewise leave the question OPEN.
//!
//! A destination the service ACCEPTS is one it has WRITTEN into: the check it makes of a log
//! destination is the write itself, and it leaves exactly one object behind at the place the
//! destination names ([`ACCESS_CHECK_OBJECT`]), so a client that verifies a newly configured
//! destination finds the configuration proven rather than an empty prefix. The write goes
//! through the same in-process Amazon S3 the policy above was read from, so what it leaves is
//! an object of this emulator's own store that any later `ListObjectsV2` reports.
//!
//! Nothing here holds a store guard: the question is awaited.

use ::aws_smithy_types::error::metadata::ProvideErrorMetadata;

/// The Amazon S3 action this service performs on a log bucket: the upload of one log file.
///
/// The refusal a destination that does not admit it carries names this same action
/// ([`crate::state::log_output_uri_write_not_permitted`]), so what is asked about and what the
/// caller is told are one value.
pub(crate) const LOG_FILE_WRITE: &str = "s3:PutObject";

/// The service principal a bucket policy opens a log bucket to Amazon GameLift Streams by
/// naming, which is this service's own SigV4 signing name under the AWS service domain.
///
/// Named by the refusal as well, for the same reason as [`LOG_FILE_WRITE`].
pub(crate) const SERVICE_PRINCIPAL: &str = "gameliftstreams.amazonaws.com";

/// The resource a grant to a service principal is scoped to: the ARN of the resource the
/// service makes the call on behalf of, which for a log write is the application being
/// streamed.
const SOURCE_ARN_KEY: &str = "aws:SourceArn";

/// The account that resource belongs to, the other key such a grant is scoped by.
const SOURCE_ACCOUNT_KEY: &str = "aws:SourceAccount";

/// The ARN namespace of the buckets the object store holds, which a bucket policy scopes its
/// statements to.
const S3_ARN_PREFIX: &str = "arn:aws:s3:::";

/// The Amazon S3 error codes in which the store answers that there is NO POLICY to read at the
/// address a destination named: the code `GetBucketPolicy` answers for a bucket carrying none,
/// and the code every operation of that store answers for a bucket it does not hold. A bucket
/// the store does not hold opens nothing to this service either, so both answers refuse the
/// destination.
const NO_POLICY_CODES: &[&str] = &["NoSuchBucketPolicy", "NoSuchBucket"];

/// The ONE object this service leaves in a log destination it has accepted, named by a fixed
/// text: the bucket and the place under it are the destination's, this name is the service's.
const ACCESS_CHECK_OBJECT: &str = "gameliftstreams-logs-access-check";

/// What separates the place a destination names from an object stored under it.
const KEY_SEPARATOR: char = '/';

/// What this emulator's Amazon S3 established about the destination an application's logs are
/// configured to go to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogDestination {
    /// A policy is in force on the bucket and nothing in it denies this service the log
    /// write.
    Writable,
    /// The store answered that nothing opens the bucket to this service: it carries no policy
    /// at all, the store holds no such bucket, or the policy in force denies the write.
    Unwritable,
    /// Nothing was established: the value names no bucket of the object store, there is no
    /// object store mounted to ask, or the answer could not be read.
    Unestablished,
}

/// What the permissions in force say about the log files this service would write at
/// `output_uri`, on behalf of the application `application_arn`, read in `region` — and, where
/// they open the destination to this service, the one object the check leaves there
/// ([`store_access_check`]).
///
/// `output_uri` is the member as the caller submitted it; the bucket and the path under it
/// come from the tree's one reading of an `s3://` location
/// ([`service_common::s3_uri::bucket_and_prefix`] — the PLACE a write goes), so a
/// caller-supplied value is not split by hand here.
///
/// Call it with NO state guard held — it awaits.
pub async fn log_destination(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    output_uri: &str,
    application_arn: &str,
) -> LogDestination {
    let Some((bucket, prefix)) = ::service_common::s3_uri::bucket_and_prefix(output_uri) else {
        return LogDestination::Unestablished;
    };
    // A Region that is not a Region LABEL would re-point the authority of the endpoint URL
    // the hop is addressed with, so nothing is asked for it.
    let Some(region) = ::service_common::arn::region_label(region) else {
        return LogDestination::Unestablished;
    };
    let client = ::service_common::s3_client::s3_client(ctx.callback(), region);
    let answered = match client.get_bucket_policy().bucket(&bucket).send().await {
        Ok(answered) => match answered
            .policy()
            .filter(|document| !document.trim().is_empty())
        {
            Some(document) => match write_is_refused(document, &bucket, &prefix, application_arn) {
                true => LogDestination::Unwritable,
                false => LogDestination::Writable,
            },
            // The store served the read and handed over no document: there is nothing in
            // force on the bucket, which is the state a caller who never attached a policy
            // left it in.
            _ => LogDestination::Unwritable,
        },
        Err(failure) => answered_about_the_bucket(&failure),
    };
    // The check of a destination this service is about to accept is the WRITE itself, so it
    // leaves an object behind at the place the destination names. Only a destination the
    // permissions opened is written into: one they closed is refused instead, and one nothing
    // established — there was no store to ask — has no write to make either.
    if answered == LogDestination::Writable {
        store_access_check(&client, &bucket, &prefix).await;
    }
    answered
}

/// The key of the access-check object at the place `prefix` names: the fixed name under that
/// place, which is the bucket's root when the destination named no place under it.
///
/// A destination may be written with or without the trailing separator (`ApplicationLogOutputUri`
/// is patterned `^$|^s3://…(/[a-zA-Z0-9._-]+)*/?$`), and both name the same place, so the
/// separator is supplied where the value left it out.
#[must_use]
fn access_check_key(prefix: &str) -> String {
    match prefix.is_empty() || prefix.ends_with(KEY_SEPARATOR) {
        true => format!("{prefix}{ACCESS_CHECK_OBJECT}"),
        false => format!("{prefix}{KEY_SEPARATOR}{ACCESS_CHECK_OBJECT}"),
    }
}

/// Store the one object the check of a log destination leaves at the place `prefix` of
/// `bucket` names.
///
/// It carries no content — what it establishes is that the write reaches the destination, not
/// anything about a log file — and no media type, so the store records its own default for an
/// object stored without one. A destination configured twice is proven twice at the same key,
/// so the place holds the one object either way.
///
/// A store that would not take it has nothing more to say about the permissions than the policy
/// in force already did (the bucket was answered for a moment ago), so the write is traced at a
/// level a developer sees and the destination stands: an emulator whose log destinations cannot
/// be written into is worth noticing.
async fn store_access_check(client: &::aws_sdk_s3::Client, bucket: &str, prefix: &str) {
    let key = access_check_key(prefix);
    if let Err(failure) = client
        .put_object()
        .bucket(bucket)
        .key(&key)
        .body(::aws_sdk_s3::primitives::ByteStream::from_static(&[]))
        .send()
        .await
    {
        // The caller's own values are rendered in their escaped `Debug` form, so a bucket name
        // carrying a newline cannot forge a log line.
        ::tracing::warn!(
            bucket = ?bucket,
            key = ?key,
            error = %::aws_smithy_types::error::display::DisplayErrorContext(&failure),
            "this emulator's Amazon S3 did not take the object that establishes an \
             application's log destination is written into"
        );
    }
}

/// Whether the bucket policy `document` REFUSES this service the write of a log file under
/// `prefix` of `bucket`, on behalf of the application `application_arn`.
///
/// The RESOURCE asked about is the location the destination names rather than one object: the
/// log file's own name is generated per stream session, and a grant written for this service
/// covers the objects under the location (`arn:aws:s3:::<bucket>/*`, or a prefix of it).
#[must_use]
fn write_is_refused(document: &str, bucket: &str, prefix: &str, application_arn: &str) -> bool {
    let resource = format!("{S3_ARN_PREFIX}{bucket}/{prefix}");
    let principals = [SERVICE_PRINCIPAL.to_string()];
    let account = ::service_common::arn::parse(application_arn)
        .map(|arn| arn.account.to_string())
        .unwrap_or_default();
    let context = [
        (SOURCE_ARN_KEY.to_string(), application_arn.to_string()),
        (SOURCE_ACCOUNT_KEY.to_string(), account),
    ];
    let request =
        ::service_common::iam_authorization::Request::new(LOG_FILE_WRITE, &resource, &principals)
            .with_context(&context);
    ::service_common::iam_authorization::resource_decision(document, &request)
        == ::service_common::iam_authorization::Decision::Denied
}

/// What the object store's refusal `failure` established about the log bucket's permissions.
///
/// An answer naming one of [`NO_POLICY_CODES`] is the store itself saying there is no policy
/// to read there, so nothing opens the bucket to this service. Any OTHER answer — a read the
/// store refused among them — and a failure carrying no error code at all establish nothing:
/// there was no object store to ask, or the call could not be dispatched. Both are traced,
/// because an emulator in which no log destination can be resolved is worth noticing.
fn answered_about_the_bucket<E>(failure: &E) -> LogDestination
where
    E: ProvideErrorMetadata + ::std::fmt::Debug,
{
    match failure.code() {
        Some(code) if NO_POLICY_CODES.contains(&code) => LogDestination::Unwritable,
        answered => {
            ::tracing::debug!(
                code = ?answered,
                error = ?failure,
                "the policy on an application's log bucket was not answered for by this \
                 emulator's Amazon S3, so nothing is established about it"
            );
            LogDestination::Unestablished
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The application a log write below is made on behalf of.
    const APPLICATION_ARN: &str = "arn:aws:gameliftstreams:us-west-2:000000000000:application/a-1";

    /// The bucket policy AWS publishes for a log bucket: the service principal, the one write
    /// action, the objects of the bucket, scoped by the two source keys such a grant carries.
    fn documented_grant(bucket: &str) -> String {
        ::serde_json::json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": { "Service": SERVICE_PRINCIPAL },
                "Action": LOG_FILE_WRITE,
                "Resource": format!("{S3_ARN_PREFIX}{bucket}/*"),
                "Condition": {
                    "StringEquals": { SOURCE_ACCOUNT_KEY: "000000000000" },
                    "ArnLike": {
                        SOURCE_ARN_KEY:
                            "arn:aws:gameliftstreams:us-west-2:000000000000:application/*"
                    },
                },
            }],
        })
        .to_string()
    }

    /// One statement of `effect` on `action` for `principal` over `resource`.
    fn statement(effect: &str, principal: &str, action: &str, resource: &str) -> String {
        ::serde_json::json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": effect,
                "Principal": { "Service": principal },
                "Action": action,
                "Resource": resource,
            }],
        })
        .to_string()
    }

    /// RULE: the policy in force on a log bucket refuses the destination exactly where it
    /// DENIES this service the log write at the location the destination names; what it leaves
    /// undecided is not a refusal.
    ///
    /// The rows differ along what the rule generalises over: the effect, the principal the
    /// statement names, the action, the prefix it is scoped to versus the one configured, and
    /// a document that is no policy at all.
    #[test]
    fn only_a_policy_denying_the_write_closes_a_log_bucket() {
        let bucket = "glstreams-logs";
        let rows: Vec<(&str, String, &str, bool)> = vec![
            (
                "the documented grant, at the bucket root",
                documented_grant(bucket),
                "",
                false,
            ),
            (
                "the documented grant, under a prefix",
                documented_grant(bucket),
                "logs/",
                false,
            ),
            (
                "a deny of the write over the bucket's objects",
                statement(
                    "Deny",
                    SERVICE_PRINCIPAL,
                    LOG_FILE_WRITE,
                    &format!("{S3_ARN_PREFIX}{bucket}/*"),
                ),
                "logs/",
                true,
            ),
            (
                "a deny of every action over the bucket's objects",
                statement(
                    "Deny",
                    SERVICE_PRINCIPAL,
                    "s3:*",
                    &format!("{S3_ARN_PREFIX}{bucket}/*"),
                ),
                "logs/",
                true,
            ),
            (
                "a deny scoped to the prefix the destination names",
                statement(
                    "Deny",
                    SERVICE_PRINCIPAL,
                    LOG_FILE_WRITE,
                    &format!("{S3_ARN_PREFIX}{bucket}/logs/*"),
                ),
                "logs/",
                true,
            ),
            (
                "a deny scoped to another prefix of the same bucket",
                statement(
                    "Deny",
                    SERVICE_PRINCIPAL,
                    LOG_FILE_WRITE,
                    &format!("{S3_ARN_PREFIX}{bucket}/elsewhere/*"),
                ),
                "logs/",
                false,
            ),
            (
                "a deny of another action",
                statement(
                    "Deny",
                    SERVICE_PRINCIPAL,
                    "s3:GetObject",
                    &format!("{S3_ARN_PREFIX}{bucket}/*"),
                ),
                "logs/",
                false,
            ),
            (
                "a deny naming another service principal",
                statement(
                    "Deny",
                    "cloudfront.amazonaws.com",
                    LOG_FILE_WRITE,
                    &format!("{S3_ARN_PREFIX}{bucket}/*"),
                ),
                "logs/",
                false,
            ),
            (
                "a deny covering the bucket itself and no object of it",
                statement(
                    "Deny",
                    SERVICE_PRINCIPAL,
                    LOG_FILE_WRITE,
                    &format!("{S3_ARN_PREFIX}{bucket}"),
                ),
                "logs/",
                false,
            ),
            (
                "a grant of the write, which denies nothing",
                statement(
                    "Allow",
                    SERVICE_PRINCIPAL,
                    LOG_FILE_WRITE,
                    &format!("{S3_ARN_PREFIX}{bucket}/*"),
                ),
                "logs/",
                false,
            ),
            (
                "a text that is no policy at all, which says nothing either way",
                "not a policy".to_string(),
                "logs/",
                false,
            ),
        ];
        for (case, document, prefix, expected) in rows {
            let actual = write_is_refused(&document, bucket, prefix, APPLICATION_ARN);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected}, got {actual}"
            );
        }
    }

    /// RULE: the object the check leaves sits at the place the destination names, under the
    /// one fixed name — so the place's own spelling decides nothing but where it sits.
    ///
    /// The rows differ along what the rule generalises over: whether the place is the bucket
    /// root, one prefix or a nested one, and whether the value was written with the trailing
    /// separator or without it.
    #[test]
    fn the_access_check_object_sits_under_the_place_a_destination_names() {
        let rows: &[(&str, &str, &str)] = &[
            (
                "the bucket root, named with nothing under it",
                "",
                "gameliftstreams-logs-access-check",
            ),
            (
                "one prefix, written with the trailing separator",
                "applogs/",
                "applogs/gameliftstreams-logs-access-check",
            ),
            (
                "the same prefix, written without it",
                "applogs",
                "applogs/gameliftstreams-logs-access-check",
            ),
            (
                "a nested prefix with the trailing separator",
                "games/one/logs/",
                "games/one/logs/gameliftstreams-logs-access-check",
            ),
            (
                "a nested prefix without it",
                "games/one/logs",
                "games/one/logs/gameliftstreams-logs-access-check",
            ),
        ];
        for (case, prefix, expected) in rows {
            let actual = access_check_key(prefix);
            assert_eq!(
                actual, *expected,
                "case {case:?} ({prefix:?}): expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// A failure carrying the error metadata the object store's answer would carry, so the
    /// reading below is driven by a CODE rather than by a round trip.
    #[derive(Debug)]
    struct Answered(::aws_smithy_types::error::ErrorMetadata);

    impl Answered {
        /// An answer naming `code`.
        fn new(code: &str) -> Self {
            Self(
                ::aws_smithy_types::error::ErrorMetadata::builder()
                    .code(code)
                    .message("answered")
                    .build(),
            )
        }

        /// A failure naming no code at all — nothing answered.
        fn unanswered() -> Self {
            Self(::aws_smithy_types::error::ErrorMetadata::builder().build())
        }
    }

    impl ProvideErrorMetadata for Answered {
        fn meta(&self) -> &::aws_smithy_types::error::ErrorMetadata {
            &self.0
        }
    }

    /// RULE: only the store's own no-policy answer says nothing opens the bucket; every other
    /// answer, and a failure naming no code at all, establishes nothing.
    #[test]
    fn only_the_stores_own_no_policy_answer_refuses_a_destination() {
        let rows: &[(&str, Answered, LogDestination)] = &[
            (
                "the bucket carries no policy",
                Answered::new("NoSuchBucketPolicy"),
                LogDestination::Unwritable,
            ),
            (
                "the store holds no such bucket",
                Answered::new("NoSuchBucket"),
                LogDestination::Unwritable,
            ),
            (
                "the store refused the read",
                Answered::new("AccessDenied"),
                LogDestination::Unestablished,
            ),
            (
                "the store answered something nothing here anticipated",
                Answered::new("PermanentRedirect"),
                LogDestination::Unestablished,
            ),
            (
                "a failure naming no code at all",
                Answered::unanswered(),
                LogDestination::Unestablished,
            ),
        ];
        for (case, failure, expected) in rows {
            let actual = answered_about_the_bucket(failure);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
