Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appconfigdata.early-poll-rejected-when-minimum-interval-requested
Issue-Shape-Id: com.amazonaws.appconfigdata#AppConfigData
Issue-Key: appconfigdata|GetLatestConfiguration|BadRequestException
Issue-Commit: 2a5c6010d320bceb6f3bebc95ebf5d499d56ce0f

# The RequiredMinimumPollIntervalInSeconds floor is enforced across the whole poll chain, so re-presenting a token already served is refused 400 BadRequestException 'Request too early' instead of being served the configuration

> _Note: this issue was identified against the code base at commit `2a5c6010d320bceb6f3bebc95ebf5d499d56ce0f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetLatestConfiguration

## Description
Cause 1 of 1: GetLatestConfiguration applies a session's minimum-poll-interval floor to every token of the poll chain rather than to the token being presented, so a poll AWS serves is refused.

Failing check id: appconfigdata.early-poll-rejected-when-minimum-interval-requested

AWS: recorded behavior only for which token the floor binds. The Smithy model documents StartConfigurationSessionRequest.RequiredMinimumPollIntervalInSeconds as "Sets a constraint on a session. If you specify a value of, for example, 60 seconds, then the client that established the session can't call GetLatestConfiguration more frequently than every 60 seconds", and the recording shows how AWS actually realises that constraint: it gates the NEXT-POLL token handed back by a served poll, not the session. In the recording a session is started with RequiredMinimumPollIntervalInSeconds set; the first poll on the InitialConfigurationToken is served 200 with the deployed content and NextPollIntervalInSeconds equal to the requested minimum, and a new NextPollConfigurationToken. Presenting that NEXT-POLL token immediately is refused: HTTP 400, error code BadRequestException, message "Request too early" (entirely fixed text, nothing from the request), Reason "InvalidParameters" and Details.InvalidParameters.ConfigurationToken.Problem "PollIntervalNotSatisfied" (the member name "ConfigurationToken" is the offending input member, the rest is fixed), with no Configuration payload and no NextPollConfigurationToken. But RE-PRESENTING the token that was already served — the InitialConfigurationToken of that same gated session — inside the same interval is ACCEPTED and serves the content again: the interval is not a session-wide lock. That is also the documented client recovery when a poll's response was not persisted, and the emulator's own expiry doc repeats it ("a client that re-presents a token it still holds — the documented recovery after a poll whose response it failed to persist — is inside that token's lifetime and is served"). An ungated session (no RequiredMinimumPollIntervalInSeconds) is not floored at all: an immediate second poll is accepted and answers the no-change form (empty payload, 200, a fresh next-poll token).

Emulator: a served poll stamps the poll instant onto EVERY token entry of the chain (state.rs record_chain_poll, called from the handler after the response is built), and the handler then compares `now - session.last_polled_at` against the session's minimum for whichever token is presented. Re-presenting the already-served InitialConfigurationToken within the interval therefore takes the PollIntervalNotSatisfied branch and is refused 400 BadRequestException "Request too early" instead of being served the configuration. In the replay the check's early-poll refusal on the next-poll token matched AWS exactly (code, 400, message, Reason, Details.Problem, no payload, no rotated token); the call that diverged is the following replay of the initial token, which raised botocore.errorfactory.BadRequestException: An error occurred (BadRequestException) when calling the GetLatestConfiguration operation: Request too early. The handler's comments state the session-wide reading deliberately ("A client re-presenting a token it still holds is therefore held to the same cadence as one following the rotation"), so this is a design divergence, not a slip.

Why: a client relying on AWS loses the only recovery it has for a poll whose response it failed to persist. On AWS it re-presents the token it still holds and gets the configuration back; against the emulator that retry is refused BadRequestException/PollIntervalNotSatisfied, which a client reads as "poll later" — so a freshly started gated session can be left with no usable token for a whole interval, and an agent that treats a 400 on a token it believes valid as corruption restarts the session unnecessarily. Conversely nothing is gained: the chain-wide stamp does not stop a client from polling fast, it only refuses polls AWS serves.

Fix: the poll-floor gate in the GetLatestConfiguration handler (services/service-com-amazonaws-appconfigdata-appconfigdata/src/ops/get_latest_configuration.rs, the `required_minimum(&session) / session.last_polled_at` branch) together with the state that feeds it (src/state.rs record_chain_poll and Session::last_polled_at, which are documented as chain-wide). The floor must gate only the token a served poll minted — i.e. the successor token carries the instant it was minted at, and a token that has already served a poll stays serveable for its remaining lifetime — leaving the Corrupted/Expired classifications and the refusal's own shape (400, message, Reason, Details) unchanged, since the replay shows those already match.

Traces: appconfigdata.early-poll-rejected-when-minimum-interval-requested (the gated-session poll sequence: start with RequiredMinimumPollIntervalInSeconds=60, poll the initial token, poll the next-poll token early, then re-present the initial token).

## Evidence
Check: appconfigdata.early-poll-rejected-when-minimum-interval-requested — verdict: error.

Replay output:
  botocore.errorfactory.BadRequestException: An error occurred (BadRequestException) when calling the GetLatestConfiguration operation: Request too early
raised from the UNGUARDED call in the check:
  replayed = acd.get_latest_configuration(ConfigurationToken=initial)
whose stated requirement is: "re-presenting the initial token of a gated session must still serve the content -- the poll interval is not a session-wide lock".

Expected (AWS, as recorded):
  GetLatestConfiguration(ConfigurationToken=<initial token of a gated session, already served>) -> HTTP 200, Configuration = the deployed payload, a NextPollConfigurationToken, NextPollIntervalInSeconds = the requested minimum.

Actual (emulator):
  HTTP 400, Error.Code = "BadRequestException", Error.Message = "Request too early" (fixed text), Reason = "InvalidParameters", Details.InvalidParameters.ConfigurationToken.Problem = "PollIntervalNotSatisfied", no Configuration, no NextPollConfigurationToken.

Assertions that DID pass, i.e. the refusal's own shape is already right and only the token it binds to is wrong: the early poll on the NEXT-POLL token was refused BadRequestException / 400 / "Request too early" / Reason "InvalidParameters" / Details.InvalidParameters.ConfigurationToken.Problem "PollIntervalNotSatisfied" with neither Configuration nor NextPollConfigurationToken, and the first gated poll reported NextPollIntervalInSeconds = the requested minimum with a rotated token.

Source of the divergence (handler, src/ops/get_latest_configuration.rs):
  if let (Some(minimum), Some(last_polled_at)) = (required_minimum(&session), session.last_polled_at) { ... if since_last_poll < minimum { return Err(bad_configuration_token("PollIntervalNotSatisfied")); } }
with the instant written chain-wide after a served poll:
  state.record_chain_poll(&session.chain, now);
and src/state.rs: "Record, on every token entry of `chain`, that the SESSION was polled at `now`".

## Steps to Reproduce
1. Boot the emulator with AppConfigData and the AppConfig control plane on one shared engine.
2. Through AppConfig: CreateApplication, CreateEnvironment, CreateConfigurationProfile (LocationUri="hosted"), CreateHostedConfigurationVersion with content '{"gate":"open"}' and ContentType application/json, CreateDeploymentStrategy (DeploymentDurationInMinutes=0, GrowthFactor=100, FinalBakeTimeInMinutes=0, ReplicateTo=NONE), then StartDeployment and poll GetDeployment until State == COMPLETE.
3. StartConfigurationSession with that application/environment/configuration-profile and RequiredMinimumPollIntervalInSeconds=60 -> InitialConfigurationToken T1.
4. GetLatestConfiguration(ConfigurationToken=T1) -> 200, Configuration == the payload, NextPollIntervalInSeconds == 60, NextPollConfigurationToken == T2 (T2 != T1). Correct today.
5. Immediately GetLatestConfiguration(ConfigurationToken=T2) -> 400 BadRequestException "Request too early", Reason InvalidParameters, Details.InvalidParameters.ConfigurationToken.Problem PollIntervalNotSatisfied, no payload, no rotated token. Correct today.
6. Immediately GetLatestConfiguration(ConfigurationToken=T1) again (still well inside the 60s floor).
   Observed: 400 BadRequestException "Request too early" with the same Reason/Details — because the served poll in step 4 stamped last_polled_at on every token of the chain, T1 included.
   Expected: 200 with the deployed payload, exactly as in step 4 — the floor gates the next-poll token T2, not the session, and T1 stays usable for its 24h token lifetime.
7. Control, which already passes and must keep passing: StartConfigurationSession for the same triple with NO RequiredMinimumPollIntervalInSeconds -> U1; GetLatestConfiguration(U1) -> 200 with the payload and successor U2; GetLatestConfiguration(U2) immediately -> 200 with an EMPTY payload and a further successor token.
