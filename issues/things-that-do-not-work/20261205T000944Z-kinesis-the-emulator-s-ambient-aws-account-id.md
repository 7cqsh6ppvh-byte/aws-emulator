Issue-Severity: LOW
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kinesis.stale-shard-iterator-and-sequence-number-refused-after-stream-name-reused
Issue-Shape-Id: com.amazonaws.kinesis#Kinesis_20131202
Issue-Key: kinesis.stale-shard-iterator-and-sequence-number-refused-after-stream-name-reused|run#29|AssertionError|assert observed == expected, f"refusals were {observed!r}"
Issue-Commit: db93b6a3bf5fadfab168f9d7486158fcf7d6d1e6

# kinesis: the emulator's ambient AWS account id is the degenerate all-zeros string 000000000000, so it is a substring of the shard id in otherwise-faithful GetRecords/GetShardIterator stale-iterator refusals

> _Note: this issue was identified against the code base at commit `db93b6a3bf5fadfab168f9d7486158fcf7d6d1e6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetShardIterator

## Description
Cause 1 of 1: the caller identity the emulator serves uses the all-zero 12-digit account id, which AWS never allocates, and that value is a substring of ordinary Kinesis shard ids (shardId-000000000000), so any client that masks or parses the caller's account out of a message eats digits out of a correct shard id. Failing check: kinesis.stale-shard-iterator-and-sequence-number-refused-after-stream-name-reused.

NOTE — a similar open issue exists and does NOT cover this check: 20261113T201216Z-cloudformation-route53-the-emulator-s-ambient-aws-account-identifier-is.md records the same root cause (ambient account id == "000000000000") from a Route 53 CloudFormation handler reason. This filing is the Kinesis data-plane evidence of it; fixing the ambient account value fixes both, and the Route 53 issue's replay key does not include this check.

AWS:      Kinesis refuses a shard iterator whose stream no longer exists with HTTP 400 ResourceNotFoundException and the message "Shard <ShardId> in stream <StreamName> under account <AccountId> does not exist"; it refuses an iterator or a StartingSequenceNumber minted by a previous incarnation of a reused stream name with HTTP 400 InvalidArgumentException and the messages "StartingSequenceNumber used in GetRecords on shard <ShardId> in stream <StreamName> under account <AccountId> is invalid because it did not come from this stream." and "StartingSequenceNumber <SequenceNumber> used in GetShardIterator on shard <ShardId> in stream <StreamName> under account <AccountId> is invalid because it did not come from this stream." Fixed text in each: "Shard ", " in stream ", " under account ", " does not exist"; "StartingSequenceNumber ", " used in GetRecords/GetShardIterator on shard ", " is invalid because it did not come from this stream.". The variable parts are the ShardId and StreamName from the request, the StartingSequenceNumber from the request, and the caller's account id from the identity serving the call. Separately, the account identifier an AWS caller reports (sts:GetCallerIdentity Account, and the account segment of every ARN it owns) is a 12-digit identifier AWS allocates; it is never the all-zero string, which AWS treats as a non-account sentinel. Smithy: GetRecords/GetShardIterator both model ResourceNotFoundException and InvalidArgumentException as client errors at HTTP 400; com.amazonaws.kinesis#StreamARN only constrains the account segment to pattern ^arn:aws.*:kinesis:.*:\d{12}:stream/\S+$ and com.amazonaws.sts#accountType is an unconstrained string, so the model states nothing about the account VALUE — recorded/documented behavior only for the shape of an allocated account id.

Emulator: all three refusals are otherwise faithful — the codes (ResourceNotFoundException, InvalidArgumentException, InvalidArgumentException) and every piece of fixed text and every echoed request value match AWS exactly. What diverges is the identity the emulator speaks for: its ambient account id is the digit string "000000000000". The check masks the caller's own account out of each message before comparing, so the twelve zeros of the correctly-echoed shard id "shardId-000000000000" are consumed and the compared messages read "Shard shardId-<account> in stream <stream> under account <account> does not exist" and "... on shard shardId-<account> in stream <stream> under account <account> is invalid because it did not come from this stream." instead of "shardId-000000000000". Derivation: the observed strings differ from the expected ones by exactly one twelve-zero run replaced with the mask token at the shard-id position, which is only possible when the emulator's account value is the twelve-character all-zero string; no other account value appears in, or would be removed from, these messages.

Why:      a client that embeds, redacts or pattern-matches the caller's account id — log scrubbers, ARN parsers, cross-account policy comparisons, parity harnesses — collides with unrelated digit runs, because an all-zero account id is a substring of perfectly ordinary Kinesis identifiers (every zero-indexed shard id, and the zero-padded sequence/shard ids the data plane mints) and is not an identifier AWS would ever hand out. The same value flows into every ARN the emulator mints (stream ARNs, consumer ARNs), so anything that treats the account segment as a real allocated account, or rejects the reserved all-zero value, misbehaves against the emulator while working against AWS.

Fix:      the emulator's ambient caller identity / default account value — the account the STS identity resolution reports (services/service-com-amazonaws-sts-awssecuritytokenservicev20110615/src/ops/get_caller_identity.rs reads it from the shared identity state) and that the engine stamps into minted ARNs and into these Kinesis messages. It should be a non-degenerate 12-digit account id rather than 000000000000. Nothing in the Kinesis GetRecords / GetShardIterator handlers, their stale-iterator validation or their error serializers needs to change: those refusals already match AWS.

Traces:   kinesis.stale-shard-iterator-and-sequence-number-refused-after-stream-name-reused (every other step of the check passes — the live iterator read, the delete, the name reuse, the new stream's own sequence-number read; only the account-masked message comparison fails).

## Evidence
Failing check: kinesis.stale-shard-iterator-and-sequence-number-refused-after-stream-name-reused

AssertionError: refusals were {'deleted-iterator': ('ResourceNotFoundException', 'Shard shardId-<account> in stream <stream> under account <account> does not exist'), 'reused-name-iterator': ('InvalidArgumentException', 'StartingSequenceNumber used in GetRecords on shard shardId-<account> in stream <stream> under account <account> is invalid because it did not come from this stream.'), 'reused-name-sequence': ('InvalidArgumentException', 'StartingSequenceNumber <sequence number> used in GetShardIterator on shard shardId-<account> in stream <stream> under account <account> is invalid because it did not come from this stream.')}

Expected (AWS), after masking the caller's account id:
  deleted-iterator   -> ResourceNotFoundException, 'Shard shardId-000000000000 in stream <stream> under account <account> does not exist'
  reused-name-iterator -> InvalidArgumentException, 'StartingSequenceNumber used in GetRecords on shard shardId-000000000000 in stream <stream> under account <account> is invalid because it did not come from this stream.'
  reused-name-sequence -> InvalidArgumentException, 'StartingSequenceNumber <sequence number> used in GetShardIterator on shard shardId-000000000000 in stream <stream> under account <account> is invalid because it did not come from this stream.'

Actual (emulator): same HTTP 400 statuses, same error codes, same fixed text, same echoed stream name and sequence number — but the emulator's account value "000000000000" is identical to the shard id's twelve-digit suffix, so masking the caller's account turns "shardId-000000000000" into "shardId-<account>". The mask-token position proves the emulator's ambient account id is the twelve-character all-zero string. With any account id AWS would allocate, nothing in these messages would be masked and all three comparisons would match.

## Steps to Reproduce
1. Boot the emulator and call sts:GetCallerIdentity — observe Account == "000000000000".
2. kinesis:CreateStream(StreamName=<name>, ShardCount=1, StreamModeDetails={PROVISIONED}); wait for ACTIVE.
3. PutRecord one record and capture its SequenceNumber; GetShardIterator(ShardId="shardId-000000000000", ShardIteratorType=AT_SEQUENCE_NUMBER, StartingSequenceNumber=<seq>) and read it once (it returns the record).
4. DeleteStream(EnforceConsumerDeletion=true) and wait until DescribeStreamSummary answers ResourceNotFoundException. Call GetRecords with the stale iterator: it is refused 400 ResourceNotFoundException "Shard shardId-000000000000 in stream <name> under account 000000000000 does not exist".
5. CreateStream again with the SAME name, wait ACTIVE, PutRecord a different record. Call GetRecords with the stale iterator, and GetShardIterator with the OLD sequence number: both are refused 400 InvalidArgumentException "... did not come from this stream."
6. Replace the caller's own account id with a placeholder in each message, as any account-redacting client does: twelve zeros disappear from the middle of the echoed shard id ("shardId-<account>"), because the emulator's account id is itself twelve zeros.
7. Replay: kinesis.stale-shard-iterator-and-sequence-number-refused-after-stream-name-reused.
