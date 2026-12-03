// SPDX-License-Identifier: CC0-1.0

//! The WORDS this service refuses a request with.
//!
//! Amazon Keyspaces states a refusal of its stream APIs in FIXED text: one sentence per
//! error class, naming no value and no identifier of the request. Two callers that send two
//! different bad requests of the same class read the same sentence, which is what lets a
//! client branch on it at all — and what keeps the text free of the per-run keyspace name,
//! table name, shard id, sequence number or ARN a request happens to carry. A sentence that
//! names a MEMBER names it as the model spells it, which is fixed text like the rest of the
//! sentence and still nothing taken from the request.
//!
//! The class a refusal belongs to is carried by the error SHAPE and, for
//! `ValidationException`, by its `errorCode` member (`ValidationExceptionType`): that is
//! where the detail lives, not in the message.
//!
//! So the messages live here, once, rather than being formatted at each refusal site: every
//! operation of this service words one class identically, and a sentence stated in one
//! place cannot drift between two handlers.

/// `ResourceNotFoundException`: the resource the request named — a stream, a shard — is not
/// one this service holds. Interpolates nothing: the request already knows what it asked
/// for, and the sentence must not disclose anything about what the store does hold.
pub const RESOURCE_NOT_FOUND: &str = "Requested resource not found";

/// `ValidationException`: a parameter value the request carries, or a combination of them,
/// is not one the operation accepts — a missing `sequenceNumber` for a sequence-positioned
/// iterator, a shard filter without the member it needs, a sequence number outside the
/// shard. Which of them is wrong is not named: the sentence is the same for all of them.
/// A combination Amazon Keyspaces answers with a sentence of its own, naming the member to
/// supply, is NOT this class — see [`KEYSPACE_NAME_REQUIRED_WITH_TABLE_NAME`].
pub const INVALID_PARAMETER_VALUES: &str = "One or more parameter values were invalid";

/// `ValidationException`: the request filters an enumeration by a member that only narrows a
/// filter another member sets — `ListStreams`'s `tableName`, whose own documentation says it
/// "Must be used together with `keyspaceName`" — and left that other member out, so the pair
/// names no resource to enumerate. A class of its own, separate from
/// [`INVALID_PARAMETER_VALUES`]: every value the request carries is acceptable, and the
/// remedy is to ADD the member the sentence names rather than to correct a value, so the
/// sentence names it. Fixed text: the two names are the model's member names, and nothing of
/// the request — no keyspace name, no table name — is interpolated.
pub const KEYSPACE_NAME_REQUIRED_WITH_TABLE_NAME: &str =
    "KeyspaceName is required when TableName is specified.";

/// `ValidationException` with `errorCode` `InvalidFormat`: the `shardIterator` presented is
/// not one this service issued, so it names no position to read from. A permanent
/// client-side format failure rather than a missing resource — an iterator this service
/// could have issued and that has since lapsed is `ExpiredIterator` instead.
pub const INVALID_SHARD_ITERATOR: &str = "Invalid ShardIterator";

/// `ValidationException` with `errorCode` `InvalidFormat`: the `streamArn` presented is not
/// an ARN naming a stream of an Amazon Keyspaces table, so it names no stream this service
/// could ever hold. A permanent client-side format failure, which is a different answer
/// from [`RESOURCE_NOT_FOUND`]: that one is about a well-formed name nothing is stored
/// under, and only this one tells the caller to fix the value rather than create the stream.
pub const INVALID_STREAM_ARN: &str = "Invalid stream ARN.";

/// `ValidationException`: the `nextToken` presented is not one this service can resume the
/// query with — it issued no such token. Which it was is not disclosed, and the token is not
/// echoed: a pagination token is opaque, so the only thing a caller can do with this answer
/// is start the enumeration again. A token this service DID issue and that has since lapsed
/// is `ExpiredNextToken`, which is the signal to re-read from the start rather than a
/// permanent format failure; a token it issued for ANOTHER filtering of the same enumeration
/// is [`FILTER_CHANGED_BETWEEN_PAGES`], which is still resumable under the filtering it was
/// issued for.
pub const INVALID_NEXT_TOKEN: &str = "Invalid nextToken.";

/// `ValidationException`: the `nextToken` presented WAS issued by this service, but for a
/// different filtering of the enumeration than the request presenting it — a filter member
/// added, dropped or changed, or the token of one resource's listing presented against
/// another's.
///
/// A distinct class from [`INVALID_NEXT_TOKEN`], and the two have different remedies: this
/// token is still good, and re-issuing the page with the filters the first page carried
/// resumes the listing, whereas a token this service never issued can only be thrown away.
/// Only `maxResults` may differ between two pages of one enumeration, which is what the
/// sentence ends by saying.
pub const FILTER_CHANGED_BETWEEN_PAGES: &str =
    "The same filtering request parameters used in the initial pagination request are \
     required to all subsequent pagination requests except for maxResults.";
