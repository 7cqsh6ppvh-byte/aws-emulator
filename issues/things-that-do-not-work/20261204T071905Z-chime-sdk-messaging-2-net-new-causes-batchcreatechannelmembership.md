Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: chime-sdk-messaging.batch-membership-all-entries-refused-still-answered chime-sdk-messaging.batch-membership-errors-keyed-to-each-refused-member chime-sdk-messaging.batch-membership-unknown-user-refused-beside-accepted chime-sdk-messaging.batch-membership-unknown-user-reported-in-errors chime-sdk-messaging.elastic-channel-membership-preferences-rejected
Issue-Shape-Id: com.amazonaws.chimesdkmessaging#ChimeMessagingService
Issue-Key: chime-sdk-messaging.batch-membership-all-entries-refused-still-answered|run#18|AssertionError|assert nobody["BatchChannelMemberships"]["Members"] == [], (
Issue-Key: chime-sdk-messaging.batch-membership-errors-keyed-to-each-refused-member|run#15|AssertionError|assert reasons == {
Issue-Key: chime-sdk-messaging.batch-membership-unknown-user-refused-beside-accepted|run#13|AssertionError|assert added == sorted([people["alice"], people["bob"]]), (
Issue-Key: chime-sdk-messaging.batch-membership-unknown-user-reported-in-errors|run#13|AssertionError|assert added == [joiner], f"the batch reported members {added!r}, expected only the real user"
Issue-Key: chime-sdk-messaging.elastic-channel-membership-preferences-rejected|_refusal#17|AssertionError|raise AssertionError(f"expected a refusal, but the call succeeded: {result!r}")
Issue-Commit: ecea302e2dcb4f8c967a4c8a92679b83c292ff50

# chime-sdk-messaging: 2 net-new causes — BatchCreateChannelMembership admits a non-existent app-instance user instead of refusing it in Errors, and GetChannelMembershipPreferences answers 200 on an elastic channel instead of BadRequestException

> _Note: this issue was identified against the code base at commit `ecea302e2dcb4f8c967a4c8a92679b83c292ff50`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchCreateChannelMembership

## Description
Two net-new root causes in the chime-sdk-messaging emulator's membership surface. Both are reached only now that BatchCreateChannelMembership answers at all (the open issue 20261127T195731Z-chime-sdk-messaging-batchcreatechannelmembership-stub.md describes it as a 501 scaffold; it now serves requests, and these are defects in what it serves — that issue does not cover them).

Cause 1 of 2: BatchCreateChannelMembership silently admits a MemberArn that names no existing AppInstanceUser.
AWS: the operation answers HTTP 200 whatever the per-entry outcome. Smithy: BatchCreateChannelMembershipResponse carries BatchChannelMemberships (member Members is documented 'The users successfully added to the request') and Errors: list of BatchCreateChannelMembershipError {MemberArn, ErrorCode (enum com.amazonaws.chimesdkmessaging#ErrorCode, which includes 'Forbidden'), ErrorMessage}. The per-entry refusal reasons are recorded behavior only: an entry whose ARN is well-formed and in the caller's app-instance user namespace but names no AppInstanceUser that was ever created is NOT added, and is reported in Errors as MemberArn = the request's ARN verbatim, ErrorCode = 'Forbidden', ErrorMessage = 'An invalid app instance user ARN was supplied for the input parameter.' (that sentence is entirely fixed text — it names neither the ARN nor the member); an entry naming a user banned from the channel is likewise not added and is reported with ErrorCode 'Forbidden' and the fixed sentence 'App instance user is banned from Channel.'. Position in MemberArns is irrelevant, a batch may mix accepted and refused entries, and a batch in which every entry is refused still answers 200 with Members empty and one Errors entry per request entry.
Emulator: the ban rule is applied, but a MemberArn naming no existing app-instance user is accepted. The phantom ARN is placed in BatchChannelMemberships.Members, it is added to the channel roster (ListChannelMemberships then lists it), and NO Errors entry is produced for it. Replay evidence: with one real and one never-created user the response reported both ARNs as added ('the batch reported members [...joiner..., ...never-made...], expected only the real user'); with two real users plus a phantom it reported 3 added members; with a batch of two phantoms plus one banned user it reported 2 added members and Errors held only [('Forbidden', 'App instance user is banned from Channel.')] — the all-refused batch did answer 200, but neither the empty Members nor the two unknown-user Errors entries.
Why: a client that reads BatchChannelMemberships.Members to learn who joined believes a user that does not exist is now a channel member, and gets no refusal reason to act on; the channel roster is permanently polluted with an unresolvable member ARN, so moderation, membership counts and later per-member calls are all computed against a member AWS never admitted.
Fix: the BatchCreateChannelMembership handler's per-entry admission/validation — each requested MemberArn must be resolved against app-instance user state before it is admitted, and an unresolvable one must be diverted into the Errors list (alongside the existing ban check) rather than into BatchChannelMemberships.Members and the roster.
Traces: chime-sdk-messaging.batch-membership-unknown-user-reported-in-errors, chime-sdk-messaging.batch-membership-unknown-user-refused-beside-accepted, chime-sdk-messaging.batch-membership-all-entries-refused-still-answered, chime-sdk-messaging.batch-membership-errors-keyed-to-each-refused-member.

Cause 2 of 2: GetChannelMembershipPreferences succeeds on an elastic channel.
AWS: membership preferences are not supported on elastic channels (https://docs.aws.amazon.com/chime-sdk/latest/dg/elastic-channels.html). The call is refused, not answered: Smithy binds BadRequestException (httpError 400) to GetChannelMembershipPreferences, and the recorded refusal is error code 'BadRequestException' with message 'Elastic channels do not support membership preferences' — all fixed text, no request- or state-derived parts. The same call on a standard channel returns 200 with the stored Preferences (that control passes in the emulator).
Emulator: the call on a channel created with ElasticChannelConfiguration returns HTTP 200 with a body carrying ChannelArn and Member and no Preferences, i.e. the elastic-channel precondition is never weighed, so the member's preferences read as 'unset' instead of 'unsupported'.
Why: a client cannot distinguish an elastic channel (where preferences are impossible) from a member who simply has none, so it will offer and attempt preference configuration on elastic channels and treat the missing Preferences as a legitimate empty value instead of handling the documented 400.
Fix: the GetChannelMembershipPreferences handler's precondition check — reject a channel whose state carries an elastic configuration with the modelled BadRequestException before serving the preferences view (and keep the standard-channel path unchanged).
Traces: chime-sdk-messaging.elastic-channel-membership-preferences-rejected.

## Evidence
Cause 1 — BatchCreateChannelMembership, HTTP 200 both expected and observed, divergence is in the body:
  expected BatchChannelMemberships.Members = only the existing users; Errors = one entry per refused ARN, {MemberArn: <the request's ARN>, ErrorCode: 'Forbidden', ErrorMessage: 'An invalid app instance user ARN was supplied for the input parameter.'} for an unknown user and {.., 'Forbidden', 'App instance user is banned from Channel.'} for a banned one.
  actual (batch-membership-unknown-user-reported-in-errors): AssertionError: the batch reported members ['arn:...:app-instance/<id>/user/sim2real-joiner-...', 'arn:...:app-instance/<id>/user/sim2real-never-made-...'], expected only the real user.
  actual (batch-membership-unknown-user-refused-beside-accepted): AssertionError: the batch reported 3 added member(s) [alice, bob, nobody], expected exactly the two real users.
  actual (batch-membership-all-entries-refused-still-answered): AssertionError: a batch with every entry refused still reported 2 added member(s) — and the subsequent ListChannelMemberships showed the roster had changed.
  actual (batch-membership-errors-keyed-to-each-refused-member): AssertionError: Errors mapped member ARNs to [('Forbidden', 'App instance user is banned from Channel.')], expected the banned user with 'App instance user is banned from Channel.' and the unknown user with 'An invalid app instance user ARN was supplied for the input parameter.'
(ARNs, app-instance ids and generated user names above are per-run values, not part of the requirement; the requirement is the membership of Members/Errors and the two fixed error sentences with ErrorCode 'Forbidden'.)

Cause 2 — GetChannelMembershipPreferences on an elastic channel:
  expected: HTTP 400, Error.Code 'BadRequestException', Error.Message 'Elastic channels do not support membership preferences'.
  actual: HTTP 200, body {'ChannelArn': 'arn:aws:chime:us-east-1:<acct>:app-instance/<id>/channel/<id>', 'Member': {'Arn': 'arn:...:user/sim2real-behav-guest-...', 'Name': 'guest'}} — no refusal at all. Positive control on the standard channel (PutChannelMembershipPreferences then GetChannelMembershipPreferences round-tripping {'PushNotifications': {'AllowNotifications': 'NONE'}}) passed, and ListSubChannels confirmed the member really held a sub-channel of the elastic channel.

## Steps to Reproduce
Cause 1:
1. Boot the emulator; chime-sdk-identity CreateAppInstance, then CreateAppInstanceUser for an admin and one ordinary user; also form an ARN '<app-instance-arn>/user/<name-never-created>' (a phantom).
2. chime-sdk-messaging CreateChannel (Mode RESTRICTED, Privacy PRIVATE, ChimeBearer = admin); optionally CreateChannelBan for a third, real user.
3. Call BatchCreateChannelMembership with MemberArns = [phantom, banned-user, real-user], Type DEFAULT, ChimeBearer = admin.
4. Observe BatchChannelMemberships.Members contains the phantom (and that ListChannelMemberships now lists it), and Errors has no entry for the phantom. Expected: the phantom is absent from Members and from the roster, and Errors carries {MemberArn: phantom, ErrorCode: 'Forbidden', ErrorMessage: 'An invalid app instance user ARN was supplied for the input parameter.'}.
5. Repeat with every entry refused (two phantoms + the banned user): expected 200 with Members == [] and three Errors entries; observed 2 added members.

Cause 2:
1. CreateAppInstance and two users (host, guest).
2. CreateChannel with ElasticChannelConfiguration {MaximumSubChannels: 2, TargetMembershipsPerSubChannel: 2, MinimumMembershipPercentage: 10}, ChimeBearer = host; add guest with BatchCreateChannelMembership.
3. Call GetChannelMembershipPreferences(ChannelArn=<elastic channel>, MemberArn=guest, ChimeBearer=guest).
4. Observe HTTP 200 with ChannelArn/Member and no Preferences. Expected HTTP 400 BadRequestException 'Elastic channels do not support membership preferences'. The same call against a standard channel must keep returning the stored Preferences.
