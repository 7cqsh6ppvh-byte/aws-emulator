Issue-Source: trace-sweep-divergence
Issue-Trace: cwp-describe-alarms-prefix-pagination
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cwp-describe-alarms-prefix-pagination cwp-list-alarm-mute-rules-pagination
Issue-Shape-Id: com.amazonaws.cloudwatch#GraniteServiceVersion20100801
Issue-Key: monitoring|DescribeAlarms|2xx->2xx|$.MetricAlarms[*]
Issue-Key: monitoring|ListAlarmMuteRules|2xx->2xx|$.AlarmMuteRuleSummaries[*]
Issue-Commit: f3684add7d6e03828fe43c1a604779fba5b6d12a

# monitoring: a continuation NextToken the service cannot decode restarts the walk instead of resuming it, re-serving a page the caller already has

> _Note: this issue was identified against the code base at commit `f3684add7d6e03828fe43c1a604779fba5b6d12a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeAlarms

## Description
Two of this service's paginated listings end a walk by re-serving its FIRST page instead of serving the empty remainder the inbound continuation token names. Both go through one shared helper, so this is one fault with two surfaces.

Shared mechanism (Hypothesis, from the checkout): a page token is minted as hex of the cursor key (`encode_page_token`) and read back only through `decode_page_token`, which returns None for anything that is not that exact encoding. `ResumedAt::of` maps that None to `ResumedAt::TheFirstItem` — i.e. to "the request carried no token at all" — so ANY continuation value this process did not itself mint (and a replayed fixture carries the token the recorded service minted) is silently disregarded and the listing answers from item one with HTTP 200. Both handlers' own comments state the opposite intent ("a value it can read no cursor out of names a position it cannot locate, which is answered at the END of the listing — the only remainder that hands a walk no alarm it was already served"), and `invalid_next_token_message` records that these two reads "DISREGARD a token they cannot resume from and answer the first page", so the code already names the divergence.

Cause 1 of 2: DescribeAlarms serves the first page for an exhausted/unresumable continuation token.
  AWS: DescribeAlarms is paginated with inputToken/outputToken NextToken and pageSize MaxRecords, and models InvalidNextToken (HTTP 400, awsQueryError code InvalidNextToken) — Smithy: operation DescribeAlarms, paginated{inputToken: NextToken, outputToken: NextToken, pageSize: MaxRecords}; DescribeAlarmsInput$NextToken "The token returned by a previous call to indicate that there is more data available"; DescribeAlarmsOutput$NextToken "The token that marks the start of the next batch of returned results". A token therefore names a position the enumeration has already REACHED, so a continuation is served only the remainder from that position on and never an item a prior page delivered. Recorded behavior for this step: HTTP 200 with NO MetricAlarms entries and no further token — the token resolved to a position at/past the end of the selection, which is the empty page that terminates the walk. The alternative AWS outcome for a token the service cannot resolve is the modeled refusal, HTTP 400 InvalidNextToken; what AWS never does is hand the walk back its first page.
  Emulator: the same step answers HTTP 200 carrying the WHOLE first page again — both metric alarms of the prefix (the `...-a` and `...-b` alarms created earlier in the fixture), i.e. $.MetricAlarms[0] and $.MetricAlarms[1] present where the recording has none.
  Why: an SDK paginator loops. It passes the token it was handed, is served the same items again plus (whenever a remainder exists) a token again, and either never terminates or reports every alarm twice; a client diffing alarm inventory sees duplicates and a resumed walk can never reach the end. A tampered or foreign token is likewise accepted rather than refused, so a caller gets a successful-looking page for a cursor this service never issued.
  Fix: DescribeAlarms' paging path — the shared cursor resolution it calls (`ResumedAt::of`/`page_of`) must not collapse "unreadable token" into "no token": an unresolvable continuation must either resolve at the end of the enumeration (200, the three alarm lists present and empty, no NextToken) or raise the operation's modeled InvalidNextToken, never restart at the first item.
  Traces: cwp-describe-alarms-prefix-pagination#task#7 (divergence_key service=monitoring|DescribeAlarms|status=200->200|keys=$.MetricAlarms[0],$.MetricAlarms[1]). Code: services/service-com-amazonaws-cloudwatch-graniteserviceversion20100801/src/ops/describe_alarms.rs (the `ResumedAt::of(input.next_token...)` read and the `start_at.page_of(&matching, limit, ...)` cut) and src/state.rs (`encode_page_token`/`decode_page_token`, `requested_page`, `enum ResumedAt` and `ResumedAt::of`).

Cause 2 of 2: ListAlarmMuteRules serves the first page for the same class of token.
  AWS: ListAlarmMuteRules is paginated with inputToken/outputToken NextToken and pageSize MaxRecords and models InvalidNextToken (HTTP 400) — Smithy: operation ListAlarmMuteRules, paginated{inputToken: NextToken, outputToken: NextToken, items: AlarmMuteRuleSummaries, pageSize: MaxRecords}; ListAlarmMuteRulesInput$NextToken "The token returned from a previous call to indicate where to continue retrieving results". Recorded behavior for this step: HTTP 200 with NO AlarmMuteRuleSummaries entries — the walk is terminated by an empty page, not restarted.
  Emulator: HTTP 200 carrying the full first page again: both mute-rule summaries of the account/Region ($.AlarmMuteRuleSummaries[0] and [1], the `...-mr-a` and `...-mr-b` rules) where the recording has none.
  Why: the same non-terminating paginator and duplicated inventory as cause 1, on the mute-rule listing; a mute-rule reconciliation loop re-processes rules it has already seen.
  Fix: ListAlarmMuteRules' paging path and the same shared cursor resolution it calls; the empty terminal page (AlarmMuteRuleSummaries present and empty, no NextToken) or the modeled InvalidNextToken refusal, never a restart.
  Traces: cwp-list-alarm-mute-rules-pagination#task#9 (divergence_key service=monitoring|ListAlarmMuteRules|status=200->200|keys=$.AlarmMuteRuleSummaries[0],$.AlarmMuteRuleSummaries[1]). Code: services/service-com-amazonaws-cloudwatch-graniteserviceversion20100801/src/ops/list_alarm_mute_rules.rs (the `ResumedAt::of(input.next_token...)` read and `resume.page_of(&selected, page_size, ...)`).

Not covered by an existing issue: the open issue 20261029T203422Z-monitoring-cloudwatch-alarm-writes-and-pagination-skip-validation-or.md owns the alarm-write validation refusals and other paging divergences this corpus reports, but neither of the two steps above is bound to it (both replay clusters report no owner), and it does not carry their replay keys.

## Evidence
Replay of simparity-wire-aws-v1 (154 fixtures, 882 steps, 837 passed).

Cause 1 — fixture cwp-describe-alarms-prefix-pagination, step task#7, DescribeAlarms, expected_status 200 / actual_status 200:
  $.MetricAlarms[0]: extra (expected None, got {'AlarmName': '<prefix>-a', 'AlarmArn': 'arn:aws:cloudwatch:<region>:<account>:alarm:<prefix>-a', 'StateValue': 'INSUFFICIENT_DATA', 'StateReason': 'Unchecked: Initial alarm creation', ...})
  $.MetricAlarms[1]: extra (expected None, got {'AlarmName': '<prefix>-b', ...})
  Expected: 200 with the alarm lists present and EMPTY and no continuation token (the terminal page of the walk). Actual: 200 with the walk's first page served again.

Cause 2 — fixture cwp-list-alarm-mute-rules-pagination, step task#9, ListAlarmMuteRules, expected_status 200 / actual_status 200:
  $.AlarmMuteRuleSummaries[0]: extra (expected None, got {'AlarmMuteRuleArn': 'arn:aws:cloudwatch:<region>:<account>:alarm-mute-rule:<prefix>-mr-a', 'Status': 'SCHEDULED', 'MuteType': 'recurring', ...})
  $.AlarmMuteRuleSummaries[1]: extra (expected None, got {'AlarmMuteRuleArn': '...-mr-b', ...})
  Expected: 200 with AlarmMuteRuleSummaries present and EMPTY. Actual: 200 with both summaries served again.

(ARNs, alarm/rule name suffixes and timestamps above are per-run values from the recording, not requirements; the requirement is that a continuation never re-delivers items an earlier page of the same walk already delivered.)

Code evidence in the checkout: `encode_page_token(start_at) = hex::encode(...)`, `decode_page_token` = hex-decode-or-None, and `ResumedAt::of(token) = match requested_page(token).and_then(decode_page_token) { Some(c) => TheItemNamed(c), None => TheFirstItem }` — so a token in any other encoding becomes "first page". `invalid_next_token_message`'s doc comment concedes the behavior: "two reads refuse such a token not at all because they serve a page instead: the alarm listing and the alarm mute rule listing both DISREGARD a token they cannot resume from and answer the first page". Both ops' own handler comments claim the opposite (resume "at the END of the listing").

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it; replay the wire corpus (replay_wire_corpus).
2. Cause 1: replay fixture cwp-describe-alarms-prefix-pagination up to step task#7 — create the two prefixed metric alarms, walk DescribeAlarms with MaxRecords=1 and the prefix filter, then issue the final DescribeAlarms carrying the continuation token the previous page handed back (or any NextToken value not minted by this process, e.g. a base64 token). Observe 200 with MetricAlarms containing the first page's alarms again; AWS answers 200 with the alarm lists empty and no NextToken (or 400 InvalidNextToken for a token it cannot resolve).
3. Cause 2: replay fixture cwp-list-alarm-mute-rules-pagination up to step task#9 — create the two mute rules, page ListAlarmMuteRules with MaxRecords=1, then call ListAlarmMuteRules again with that continuation token. Observe 200 with both AlarmMuteRuleSummaries re-served; AWS answers 200 with AlarmMuteRuleSummaries empty.
4. Re-replay both fixtures after the fix: each terminal step must return the empty page with no NextToken (or the modeled InvalidNextToken refusal) and must not repeat any item an earlier page of the same walk delivered.
