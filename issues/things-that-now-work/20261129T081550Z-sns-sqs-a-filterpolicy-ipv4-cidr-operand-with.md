Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: sns__sqs.attribute-cidr-filter-with-prefix-length-32-is-rejected-and-31-delivers-its-pair
Issue-Key: sns__sqs.attribute-cidr-filter-with-prefix-length-32-is-rejected-and-31-delivers-its-pair|run#10|AssertionError|assert refused == _SUBSCRIBE_REFUSAL, f"Subscribe with a /32 cidr answered {refused!r}"
Issue-Commit: 564800c116fe087f7a6dae9fc20c1a83c204468d

# sns__sqs: a FilterPolicy IPv4 cidr operand with prefix length 32 is refused as a malformed CIDR literal instead of with AWS's "IPv4 mask bits must be < 32" rule

> _Note: this issue was identified against the code base at commit `564800c116fe087f7a6dae9fc20c1a83c204468d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Subscribe

## Description
ONE net-new root cause under the behavioral heading `sns__sqs`, grounded in a failing check of this suite run that carries neither an ALREADY FILED nor an OWNED marker.

=== Cause 1 of 1: the filter-policy `cidr` operand validator classifies a /32 prefix as a CIDR grammar fault, so the refusal reason (and its source suffix) is wrong on both write paths ===
Failing check: sns__sqs.attribute-cidr-filter-with-prefix-length-32-is-rejected-and-31-delivers-its-pair
AWS: Smithy (com.amazonaws.sns#Subscribe) has NO FilterPolicy member — the document arrives inside the `Attributes` map (SubscriptionAttributesMap) — and the operation declares InvalidParameterException (errorKind client, httpError 400, awsQueryError code `InvalidParameter`); SetSubscriptionAttributes declares the same error for a document given BY NAME. Recorded behavior for the mask-bits rule: a message-attribute filter whose `cidr` operand carries an IPv4 prefix length of 32 is refused 400 / `InvalidParameter`, through Subscribe with Error.Message `Invalid parameter: Attributes Reason: FilterPolicy: IPv4 mask bits must be < 32` and through SetSubscriptionAttributes with `Invalid parameter: FilterPolicy: IPv4 mask bits must be < 32`. FIXED text: `Invalid parameter: `, the `Attributes Reason: ` frame when (and only when) the document arrived in the Attributes map, and the reason `FilterPolicy: IPv4 mask bits must be < 32`. There is NO echoed policy document and NO `\n at [Source: (String)"..."; line: N, column: M]` suffix: the operand is syntactically a valid CIDR block, so this is a semantic rule, not a reader/parse fault, and no parse position is reported. The only variable part is the attribute name as it arrived (`FilterPolicy`) and the frame choice driven by the request member. The refusal must leave nothing behind: after the refused Subscribe the topic lists only the pre-existing subscription, and after the refused SetSubscriptionAttributes GetSubscriptionAttributes still reads the previously stored policy. A /31 operand is ACCEPTED and delivers exactly the two addresses of its block.
Emulator: status 400, Error.Code `InvalidParameter` and the `Attributes Reason: ` frame are all correct, but the reason is the generic CIDR-literal grammar sentence with the reader's source frame appended: `Invalid parameter: Attributes Reason: FilterPolicy: origin: cidr takes an IPv4 or IPv6 CIDR block\n at [Source: (String)"{\"origin\":[{\"cidr\":\"<addr>/32\"}]}"; line: 1, column: <col>]`. It therefore (a) states the wrong rule — the operand is a well-formed CIDR block, the defect is its mask width — (b) prefixes the attribute key path (`origin: `) that AWS's mask-bits sentence does not carry, and (c) appends a `[Source: ...]` parse position that AWS does not emit for this class. The check fails on the Subscribe assertion, so the SetSubscriptionAttributes wording, the no-residue assertions and the /31 delivery half were not graded.
Why: AWS's message is the only thing that tells a client WHICH rule it broke. A caller (or an infrastructure tool rendering the error) is told its CIDR literal is unparseable when the literal is fine and only the prefix length is out of range, so the obvious repair — rewriting the literal — never succeeds, while the correct repair (widen to /31 or use an `exact` match on the single address) is never suggested. Parity assertions and log matchers keyed on AWS's text also fail, and the spurious `[Source: ...]` suffix echoes the submitted policy document into logs where AWS emits none.
Fix: the SNS filter-policy document validator's `cidr` operand check — the shared subscription-attribute validation both Subscribe and SetSubscriptionAttributes reach: accept `<ipv4>/32` as syntactically valid and refuse it with the dedicated mask-bits reason `FilterPolicy: IPv4 mask bits must be < 32` and no source suffix, framed with `Attributes Reason: ` only when the document arrived in the Attributes map (the frame logic is already right). The genuine grammar fault (`cidr takes an IPv4 or IPv6 CIDR block`, with its reader source frame) must stay for operands that really are not CIDR blocks, and /31 and wider prefixes must continue to be accepted and matched.
Traces: sns__sqs.attribute-cidr-filter-with-prefix-length-32-is-rejected-and-31-delivers-its-pair

Related but NOT covering: fixed 20261120T082601Z-sns-fifo-publish-sequencenumber-and-the-subscribe-filterpolicy.md fixed the MISSING `Attributes Reason: ` frame on filter-policy grammar faults — that frame is now present and correct here, so this is not a reopening of that fix; the divergence is the reason text and the source suffix. Open 20261124T183824Z-sns-sqs-the-no-retroactive-delivery-check-on.md concerns retroactive delivery after a widened FilterPolicy and carries neither this check nor this cause.

## Evidence
Behavioral suite replay against the emulator built from this checkout: 663/765 passed (86.7%), bootstrap_signal=false. Under heading `### sns__sqs` (84/86, 2 failed):

[mismatch] sns__sqs.attribute-cidr-filter-with-prefix-length-32-is-rejected-and-31-delivers-its-pair
  File "check_sns__sqs_attribute_cidr_filter_with_prefix_length_32_is_rejected_and_31_delivers_its_pair.py", line 124, in run
    assert refused == _SUBSCRIBE_REFUSAL, f"Subscribe with a /32 cidr answered {refused!r}"
  AssertionError: Subscribe with a /32 cidr answered ('InvalidParameter', 'Invalid parameter: Attributes Reason: FilterPolicy: origin: cidr takes an IPv4 or IPv6 CIDR block\n at [Source: (String)"{"origin":[{"cidr":"192.168.40.7/32"}]}"; line: 1, column: 21]')

Expected (AWS), Subscribe with Attributes={'RawMessageDelivery':'true','FilterPolicy':'{"origin":[{"cidr":"<addr>/32"}]}'}: 400 / 'InvalidParameter' / 'Invalid parameter: Attributes Reason: FilterPolicy: IPv4 mask bits must be < 32'.
Expected (AWS), the same document through SetSubscriptionAttributes(AttributeName='FilterPolicy'): 400 / 'InvalidParameter' / 'Invalid parameter: FilterPolicy: IPv4 mask bits must be < 32' (no frame, attribute given by name).
Actual (emulator), Subscribe: status and code correct; message states the CIDR-grammar reason, prefixes the attribute key ('origin: '), and appends '\n at [Source: (String)"<the policy document>"; line: 1, column: 21]'.

Model facts used: smithy_query(query='operation', operation='Subscribe,SetSubscriptionAttributes', model_path='services/service-com-amazonaws-sns-amazonsimplenotificationservice/smithy-model/com-amazonaws-sns-amazonsimplenotificationservice.json') — Subscribe input {TopicArn, Protocol, Endpoint, Attributes (SubscriptionAttributesMap), ReturnSubscriptionArn}, no FilterPolicy member; both operations declare InvalidParameterException (client, httpError 400, awsQueryError code 'InvalidParameter').

Not graded because the check stopped at the first assertion, and expected to hold after the fix: after the refused Subscribe the topic lists only the unfiltered queue's subscription; after the refused SetSubscriptionAttributes GetSubscriptionAttributes still reads the stored /31 policy; and a '{"origin":[{"cidr":"<addr>/31"}]}' policy delivers exactly the two addresses of that block (publishes from .5 and .8 are withheld) with the drained queue reporting (0, 0) visible/in-flight messages.

## Steps to Reproduce
0. git_clone the repo, build and boot the emulator, run the behavioral suite and re-replay the check id in trace_ids to confirm a fix.

1. CreateTopic; create two SQS queues, each with a policy allowing sqs:SendMessage to sns.amazonaws.com conditioned on aws:SourceArn = the topic ARN. Subscribe the first queue (Protocol='sqs', RawMessageDelivery='true') as an unfiltered control.
2. Subscribe(TopicArn=<topic>, Protocol='sqs', Endpoint=<queue 2 ARN>, ReturnSubscriptionArn=True, Attributes={'RawMessageDelivery':'true','FilterPolicy':'{"origin":[{"cidr":"192.168.40.7/32"}]}'}). AWS refuses 400 / 'InvalidParameter' / 'Invalid parameter: Attributes Reason: FilterPolicy: IPv4 mask bits must be < 32'; the emulator answers the same status and code with 'Invalid parameter: Attributes Reason: FilterPolicy: origin: cidr takes an IPv4 or IPv6 CIDR block\n at [Source: ...]'. ListSubscriptionsByTopic must then still list only the control subscription.
3. Subscribe queue 2 again with FilterPolicy '{"origin":[{"cidr":"192.168.40.6/31"}]}' — this must be ACCEPTED.
4. SetSubscriptionAttributes(SubscriptionArn=<that subscription>, AttributeName='FilterPolicy', AttributeValue='{"origin":[{"cidr":"192.168.40.7/32"}]}'). AWS refuses 400 / 'InvalidParameter' / 'Invalid parameter: FilterPolicy: IPv4 mask bits must be < 32' (no 'Attributes Reason: ' frame, no '[Source: ...]' suffix), and GetSubscriptionAttributes still reads the /31 policy.
5. Control for the genuine grammar fault that must keep its current wording: a FilterPolicy whose cidr operand is not a CIDR block at all (e.g. '{"origin":[{"cidr":"not-an-address"}]}') keeps the 'cidr takes an IPv4 or IPv6 CIDR block' reason with the reader's '[Source: ...]' frame.
6. Control for the accept path: Publish with MessageAttributes origin in {192.168.40.6, 192.168.40.7, 192.168.40.8, 192.168.40.5} — the /31 subscriber receives exactly the .6 and .7 publishes.
