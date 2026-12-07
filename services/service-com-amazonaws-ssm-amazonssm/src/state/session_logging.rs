// SPDX-License-Identifier: CC0-1.0

//! The LOG a Session Manager session leaves in Amazon S3: where the session's preferences
//! document says to put it, and the object the agent writes there when the session ends.
//!
//! "You can log session data … to an Amazon S3 bucket" — which bucket, and under which key
//! prefix, is stated in the `inputs` of the Session document the session's preferences come
//! from ([`S3_BUCKET_NAME_INPUT`], [`S3_KEY_PREFIX_INPUT`]): the document the start named, or
//! for a start that named none the account's own preferences document
//! ([`ACCOUNT_PREFERENCES_DOCUMENT`]). A session whose preferences name no bucket leaves no
//! log: there is nowhere stated to put one, and nothing here invents a destination.
//!
//! WHAT the log holds is the session's own stream as its client read it — the lines it typed,
//! echoed, and the output of running them ([`super::sessions::SessionRecord::transcript`]) —
//! so the object's bytes are what the session produced and never a summary composed here. It
//! is written ONCE, when the session ENDS, which is what the agent on the node does with it:
//! the channel closing, the shell exiting and `TerminateSession` all end a session, and
//! whichever of them got there first is the one that delivered the log
//! ([`super::sessions::SessionRecord::log_delivered`]).
//!
//! HOW it is encrypted at rest is Amazon S3's own rule for an object another service writes
//! ([`::service_com_amazonaws_s3_amazons3::state::written_object_encryption`]): this write
//! names no key of its own, so the object takes the destination bucket's default encryption
//! configuration — which is what makes a session log encrypted under the bucket's default key
//! without any writer asking.

use crate::state::*;

/// The `inputs` member of a Session Manager preferences document that names the bucket a
/// session's log is written to: "s3BucketName" (the Session document schema Session Manager
/// publishes for `Standard_Stream` sessions).
pub const S3_BUCKET_NAME_INPUT: &str = "s3BucketName";

/// The `inputs` member that names the prefix the log object's key stands under:
/// "s3KeyPrefix" (same schema). A document stating none, or stating an empty one, puts the
/// object at the root of the bucket.
pub const S3_KEY_PREFIX_INPUT: &str = "s3KeyPrefix";

/// The suffix the object holding one session's log carries: Session Manager writes the stream
/// of a shell session as the session's id with the extension its own log file carries.
pub const SESSION_LOG_SUFFIX: &str = ".log";

/// Where one session's log is written, as the session's preferences document states it.
#[derive(Debug, Clone)]
pub struct SessionLogDestination {
    /// The bucket the document names ([`S3_BUCKET_NAME_INPUT`]).
    pub bucket: String,
    /// The prefix the document names ([`S3_KEY_PREFIX_INPUT`]), as that document states it.
    pub prefix: String,
}

impl SessionLogDestination {
    /// The KEY the log of the session `session_id` names stands at: the stated prefix, a
    /// separator, and the session's own id with the extension a session log carries.
    ///
    /// The prefix is used AS STATED. An Amazon S3 key is an opaque string, so the prefix a
    /// preferences document carries is part of the key a client asked for rather than a path to
    /// be tidied up: a document stating one that already ends in the separator names a key that
    /// carries both, and a document stating none puts the object at the root of the bucket.
    #[must_use]
    pub fn key(&self, session_id: &str) -> String {
        if self.prefix.is_empty() {
            return format!("{session_id}{SESSION_LOG_SUFFIX}");
        }
        format!("{}/{session_id}{SESSION_LOG_SUFFIX}", self.prefix)
    }
}

/// Where the Session document `content` says a session's log goes, or `None` when it states
/// no bucket — which is a session that is not logged to Amazon S3 at all.
///
/// Read out of the document's `inputs`, which is where a preferences document states what
/// Session Manager does with a session's output. The content is read by the one reader every
/// document of this service is read by ([`load_single_document`]), so either spelling of a
/// document — JSON or YAML — states this the same way.
#[must_use]
pub fn stated_log_destination(content: &str) -> Option<SessionLogDestination> {
    let document = load_single_document(content).ok()?;
    let inputs = mapping_get(document.as_hash()?, "inputs")?.as_hash()?;
    let bucket = scalar_string(mapping_get(inputs, S3_BUCKET_NAME_INPUT)?)?;
    let bucket = non_empty(Some(bucket.trim()))?.to_string();
    let prefix = mapping_get(inputs, S3_KEY_PREFIX_INPUT)
        .and_then(scalar_string)
        .unwrap_or_default();
    Some(SessionLogDestination {
        bucket,
        prefix: prefix.trim().to_string(),
    })
}

/// The name of the Session Manager PREFERENCES document of an account: "SSM-SessionManagerRunShell"
/// is the document Session Manager keeps an account's session preferences in, and a session
/// that names no document of its own runs under those preferences.
pub const ACCOUNT_PREFERENCES_DOCUMENT: &str = "SSM-SessionManagerRunShell";

impl ComAmazonawsSsmAmazonssmState {
    /// Where the log of the session `session_id` names goes, as the Session document that
    /// session's preferences come from states it — `None` for a session this endpoint holds
    /// none of, one whose document is gone, and one whose document states no bucket.
    ///
    /// Which document that is: the one the START named, and for a start that named none the
    /// account's own preferences document ([`ACCOUNT_PREFERENCES_DOCUMENT`]) — a start with no
    /// `DocumentName` "launches a shell to the managed node by default", and the preferences
    /// that shell session runs under are the account's, which is where a client configures
    /// session logging for every session it does not name a document for.
    pub fn session_log_destination(
        &self,
        region: &str,
        session_id: &str,
    ) -> Option<SessionLogDestination> {
        let document_name = self
            .session(region, session_id)?
            .document_name
            .clone()
            .unwrap_or_else(|| ACCOUNT_PREFERENCES_DOCUMENT.to_string());
        let document = self.resolve_document(region, &document_name)?;
        // The version the session runs is the DEFAULT one, which is the version a start
        // carrying no `DocumentVersion` resolves its parameters against
        // (`crate::ops::start_session`), so it is the version its preferences come from too.
        let version = document.select(DOCUMENT_VERSION_DEFAULT)?;
        stated_log_destination(&version.content)
    }
}

/// Deliver the log of the session `session_id` names, if that session has ENDED and its own
/// preferences document says where to put one.
///
/// Called by everything that ends a session — the data channel closing, the shell inside it
/// exiting, and `TerminateSession` — because what the agent delivers when the session is over
/// is the whole of it, whichever of them ended it. Idempotent: the record remembers that the
/// log was delivered, so the second caller writes nothing.
///
/// NO guard of this store is held while the object is written: the write takes the object
/// store's own guard ([`::service_com_amazonaws_s3_amazons3::state`]), and the two are never
/// held together.
pub fn deliver_session_log<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
    session_id: &str,
) {
    let Some(state) = service_state(engine) else {
        return;
    };
    let delivery = {
        let mut store = state.lock();
        let Some(session) = store.session(region, session_id) else {
            return;
        };
        // A session that is still usable has not produced its log yet: what the agent
        // delivers is the WHOLE session, so the object is written once, when the session ends.
        if session.state() != sessions::SESSION_STATE_HISTORY || session.log_delivered {
            return;
        }
        let destination = store.session_log_destination(region, session_id);
        let Some(session) = store.session_mut(region, session_id) else {
            return;
        };
        let transcript = session.transcript.clone();
        // Marked delivered whether or not there is a destination: the question "has this
        // session's log been dealt with" is answered once, so a later end of the same session
        // does not go looking again.
        session.log_delivered = true;
        destination.map(|destination| (destination, transcript))
    };
    let Some((destination, transcript)) = delivery else {
        return;
    };
    write_session_log(engine, session_id, destination, transcript);
}

/// Write `transcript` as the log object of the session `session_id` names.
///
/// ONE place the object is written, so a session's log stands at one key, holds the session's
/// own stream and is encrypted one way. Called with NO guard of this service's store held: the
/// write takes the object store's own guard, and the two are never held together.
fn write_session_log<Eng: Send + Sync + 'static>(
    engine: &Eng,
    session_id: &str,
    destination: SessionLogDestination,
    transcript: String,
) {
    let Some(objects) = ::service_com_amazonaws_s3_amazons3::state::service_state(engine) else {
        ::tracing::warn!(
            %session_id,
            "no object store is reachable from this engine, so a session wrote no log"
        );
        return;
    };
    let key = destination.key(session_id);
    let written = {
        let mut store = objects.lock();
        // How an object a SERVICE writes into a bucket is encrypted at rest is the object
        // store's own rule, shared with every other service that writes one: this write names
        // no KMS key, so the object takes the destination bucket's own default encryption
        // configuration.
        let encryption = ::service_com_amazonaws_s3_amazons3::state::written_object_encryption(
            &store,
            &destination.bucket,
            None,
        );
        let mut object = ::service_com_amazonaws_s3_amazons3::state::Object::stored(
            transcript.into_bytes(),
            None,
        );
        object.encryption = encryption;
        store.put_object(&destination.bucket, &key, object)
    };
    match written {
        Some(
            ::service_com_amazonaws_s3_amazons3::state::ObjectWrite::Created
            | ::service_com_amazonaws_s3_amazons3::state::ObjectWrite::Replaced,
        ) => {
            ::tracing::info!(%session_id, bucket = %destination.bucket, %key, "delivered a session log");
        }
        // The bucket the preferences document names is not one the account holds, or the
        // object store refused the write for a condition of its own. A session's log is not a
        // response to any caller, so there is nobody to refuse: what is reported is that the
        // destination took none of it.
        outcome => {
            ::tracing::warn!(
                %session_id,
                bucket = %destination.bucket,
                %key,
                ?outcome,
                "the log of a session could not be written to the bucket its document names"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where a preferences document says a session's log goes, read off the `inputs` it states
    /// it in. The rows span a document naming a bucket and a prefix, one naming a bucket
    /// alone, the prefix spellings a client writes (with and without the separator a key does
    /// not double), a document whose inputs name no bucket at all, and content that is no
    /// document.
    #[test]
    fn a_preferences_document_states_where_the_session_log_goes() {
        /// One row: what the case is, the document's content, and the bucket and key the log
        /// of the session `a-session` then stands at.
        type Row = (&'static str, String, Option<(&'static str, &'static str)>);
        let document = |inputs: &str| {
            format!(
                r#"{{"schemaVersion":"1.0","sessionType":"Standard_Stream","inputs":{inputs}}}"#
            )
        };
        let rows: [Row; 6] = [
            (
                "a bucket and a prefix",
                document(r#"{"s3BucketName":"logs","s3KeyPrefix":"sessions"}"#),
                Some(("logs", "sessions/a-session.log")),
            ),
            (
                "a prefix written with the separator",
                document(r#"{"s3BucketName":"logs","s3KeyPrefix":"sessions/"}"#),
                Some(("logs", "sessions//a-session.log")),
            ),
            (
                "a bucket alone",
                document(r#"{"s3BucketName":"logs"}"#),
                Some(("logs", "a-session.log")),
            ),
            (
                "an empty prefix",
                document(r#"{"s3BucketName":"logs","s3KeyPrefix":""}"#),
                Some(("logs", "a-session.log")),
            ),
            (
                "inputs naming no bucket",
                document(r#"{"idleSessionTimeout":"20"}"#),
                None,
            ),
            ("content that is no document", "[".to_string(), None),
        ];
        for (case, content, expected) in rows {
            let stated = stated_log_destination(&content);
            let read = stated
                .as_ref()
                .map(|destination| (destination.bucket.as_str(), destination.key("a-session")));
            let read = read
                .as_ref()
                .map(|(bucket, key)| (*bucket, key.as_str()));
            assert_eq!(
                read, expected,
                "case {case:?}: expected {expected:?} off {content}, got {read:?}"
            );
        }
    }
}
