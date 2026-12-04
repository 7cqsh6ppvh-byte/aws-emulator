Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudtrail.lookup-events-records-the-transport-details-of-my-own-call
Issue-Shape-Id: com.amazonaws.cloudtrail#CloudTrail_20131101
Issue-Key: cloudtrail.lookup-events-records-the-transport-details-of-my-own-call|run#33|AssertionError|assert "tlsDetails" in record, (
Issue-Commit: 50a43c49022f24834b8ce7dbfa4651be8e1bafe2

# cloudtrail: LookupEvents records of the caller's own call omit tlsDetails entirely (no tlsVersion/cipherSuite/clientProvidedHostHeader)

> _Note: this issue was identified against the code base at commit `50a43c49022f24834b8ce7dbfa4651be8e1bafe2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
LookupEvents

## Description
Cause 1 of 1: the CloudTrail record the emulator now serves for the caller's own direct, TLS-terminated API call has no `tlsDetails` member at all.

AWS: recorded behavior only — LookupEvents' `Event$CloudTrailEvent` is modelled as an opaque String (Smithy: cloudtrail LookupEvents -> LookupEventsResponse.Events / EventsList / Event, CloudTrailEvent: String), so the record's contents are not described by the model and the requirement comes from the recording and the CloudTrail record-contents reference. A management record of a call a customer principal made DIRECTLY over TLS (here cloudtrail.amazonaws.com / DescribeTrails) carries, alongside the members the emulator already emits, a `tlsDetails` object with three members: `tlsVersion`, a string of the form "TLSv1.<minor>" naming the version actually negotiated on that connection (a current SDK negotiates 1.2 or better); `cipherSuite`, the non-empty name of the suite negotiated on that connection; and `clientProvidedHostHeader`, the HOST the client itself addressed, taken from the request's Host header — host only, no scheme and no port. Those are per-connection values read off the connection the request arrived on; the concrete host, version and suite follow the target and the client and are never fixed text.

Emulator: the record is returned and carries only ['awsRegion', 'eventCategory', 'eventID', 'eventName', 'eventSource', 'eventTime', 'eventType', 'eventVersion', 'managementEvent', 'readOnly', 'recipientAccountId', 'requestID', 'requestParameters', 'responseElements', 'sourceIPAddress', 'userAgent', 'userIdentity']. `tlsDetails` is absent from every one of the three records (the two unmarked calls and the User-Agent-marked call), so none of tlsVersion, cipherSuite or clientProvidedHostHeader can be read. Note this is NOT the already-open 20261029T173328Z-cloudtrail-records-and-delivers-no-audit-record-for.md, whose Cause 1 is that NO record for the caller's own call appeared at all (that check timed out); records now come back and the userAgent / sourceIPAddress assertions pass, and the surviving divergence is the missing tlsDetails object. The replay report does not mark this check OWNED or ALREADY FILED.

Why: tlsDetails is the only place an audit consumer can see the transport posture of a call. A client that enforces "every recorded call used TLS 1.2+" or that pivots on cipherSuite, or one that detects endpoint/Host-header confusion by comparing clientProvidedHostHeader against the endpoint it published, reads a missing key: a KeyError or a silently skipped record, which reads as "no weak-TLS activity" and "no host anomaly" rather than "unknown". A deserializer that treats tlsDetails as required fails on every record the emulator serves.

Fix: the CloudTrail event-recording path — the per-request capture that builds the stored record must take the connection's negotiated TLS version and cipher suite and the request's Host header from the inbound request/connection and attach them as tlsDetails, and the record serializer that LookupEvents renders into CloudTrailEvent must emit that object.

Traces: cloudtrail.lookup-events-records-the-transport-details-of-my-own-call

## Evidence
Replay report (suite simparity-behavioral-aws-v1), service heading `### cloudtrail`:

  [mismatch] cloudtrail.lookup-events-records-the-transport-details-of-my-own-call
  AssertionError: marker 'plain1': the audit record has no tlsDetails member. Members present: ['awsRegion', 'eventCategory', 'eventID', 'eventName', 'eventSource', 'eventTime', 'eventType', 'eventVersion', 'managementEvent', 'readOnly', 'recipientAccountId', 'requestID', 'requestParameters', 'responseElements', 'sourceIPAddress', 'userAgent', 'userIdentity']; a CloudTrail record of a direct call over TLS carries the connection's tlsDetails

Expected (AWS): each of the three DescribeTrails records parsed out of CloudTrailEvent contains
  "tlsDetails": {"tlsVersion": "TLSv1.<minor>" (minor >= 2), "cipherSuite": <non-empty negotiated suite>, "clientProvidedHostHeader": <the hostname of the endpoint the client addressed>}
The three values are per-connection/per-client and are not fixed text; only the member names, the TLSv1.<minor> shape and the host-only form of clientProvidedHostHeader are the requirement.

Actual (emulator): the three records are found and indexed (so the earlier "no record at all" failure mode is gone — userAgent carries the botocore user_agent_extra marker on exactly the marked call, sourceIPAddress is a single stable IP literal across the three, and EventId/eventID agree), but the key "tlsDetails" is not present in any record, so the assertion fires on the first marker inspected ('plain1'). No HTTP status or error code diverges: LookupEvents answers 200 with a well-formed response; the divergence is purely a missing member inside the serialized record.

## Steps to Reproduce
Against the booted emulator, with a cloudtrail client reached over TLS:
1. Create three DescribeTrails calls from one process, each with a distinct run-unique trailNameList entry so each call is individually findable, one of the clients built with botocore Config(user_agent_extra=<run-unique token>).
2. Poll LookupEvents with LookupAttributes [{AttributeKey: EventName, AttributeValue: DescribeTrails}] over a window spanning the calls, paging to exhaustion, until each marker token appears inside an Event's CloudTrailEvent.
3. json.loads each matched CloudTrailEvent and read record["tlsDetails"].
Observed: KeyError / member absent — the record's keys are the 17 listed above with no tlsDetails. Expected: a tlsDetails object with tlsVersion ("TLSv1.2" or better), a non-empty cipherSuite, and clientProvidedHostHeader equal to the hostname of the endpoint_url the client used.
