Issue-Source: trace-sweep-divergence
Issue-Trace: elasticmapreduce-release-label-and-instance-type-catalog
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: elasticmapreduce-release-label-and-instance-type-catalog
Issue-Shape-Id: com.amazonaws.emr#ElasticMapReduce
Issue-Key: elasticmapreduce|DescribeReleaseLabel|2xx->2xx|$.AvailableOSReleases[*]
Issue-Commit: c1d6f750c4dc793339c9fc0621bf0c4345f4c3f8

# DescribeReleaseLabel serves a stale, wrongly-ordered AvailableOSReleases catalog

> _Note: this issue was identified against the code base at commit `c1d6f750c4dc793339c9fc0621bf0c4345f4c3f8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeReleaseLabel

## Description
Cause 1 of 1: DescribeReleaseLabel returns an AvailableOSReleases list whose entries do not match the Amazon Linux release catalog AWS serves for the requested release label.

AWS: Smithy (services/service-com-amazonaws-emr-elasticmapreduce/smithy-model/com-amazonaws-emr-elasticmapreduce.json) models DescribeReleaseLabel -> DescribeReleaseLabelOutput with members ReleaseLabel, Applications, NextToken and AvailableOSReleases (target OSReleaseList, member OSRelease with member Label). OSRelease.Label is documented as "The Amazon Linux release specified for a cluster in the RunJobFlow request. The format is as shown in Amazon Linux 2 Release Notes. For example, 2.0.20220218.1." The model does not enumerate which labels exist, so beyond the shape this is recorded behavior only: the recording shows AWS answering 200 with AvailableOSReleases as a dense list of OSRelease objects ordered newest Amazon Linux release first, i.e. labels in strictly descending date order, and covering the full set of AL2 releases that the queried EMR release label supports (the recorded response runs to index 45).

Emulator: answers 200 with an AvailableOSReleases list of the right shape but the wrong contents. Element by element the Label values are different and markedly older than the recorded catalog: at index 0 the emulator returns {"Label": "2.0.20241217.0"} where the recording has {"Label": "2.0.20260629.0"}, at index 1 {"Label": "2.0.20241113.0"} vs {"Label": "2.0.20260615.0"}, at index 2 {"Label": "2.0.20241031.0"} vs {"Label": "2.0.20260515.0"}, and so on; 36 of the asserted indices diverge, spread across indices 0 through 45. This is the signature of a hardcoded catalog frozen at an earlier point in time rather than one derived from the release label being described: the emulator's newest entry is older than the recording's oldest asserted entries, so the two lists do not overlap at the head at all, and the per-index correspondence AWS's descending-by-date ordering gives is lost.

Why: AvailableOSReleases is the discovery surface a client uses to pick a valid OSRelease label before calling RunJobFlow with a CustomAmiId/OSRelease constraint, and to validate or display the supported Amazon Linux releases for an EMR release. Against the emulator every such client selects a label that the catalog it will really run against does not offer, or rejects a label that is in fact supported. Tooling that pins "the newest supported AL2 release" (index 0) silently gets a different, older release than AWS reports, and any assertion over the returned set - length, membership, ordering - fails or, worse, passes against a list that is not the service's.

Note: the per-entry Label values are catalog data served by the emulator, not per-run values such as request ids, clock readings or generated names; the divergence is in which releases the catalog contains, which is a requirement, not in any value only a live account could produce.

Fix: the DescribeReleaseLabel handler in the EMR service crate (services/service-com-amazonaws-emr-elasticmapreduce) and the static release catalog/state it reads AvailableOSReleases from. The catalog must be keyed off the requested ReleaseLabel and emit the supported OSRelease entries in descending release-date order, rather than returning one frozen hardcoded list; the Applications and ReleaseLabel members of the same response already replay clean, so only the AvailableOSReleases source needs refreshing/parameterizing.

Traces: elasticmapreduce-release-label-and-instance-type-catalog#task#2 (DescribeReleaseLabel, expected 200 / actual 200, 36 AvailableOSReleases entries mismatched).

## Evidence
Fixture elasticmapreduce-release-label-and-instance-type-catalog, step task#2, operation DescribeReleaseLabel, verdict mismatch. Expected status 200, actual status 200 - the divergence is entirely in the body.

Expected (recorded AWS) vs actual (emulator), first entries:
  $.AvailableOSReleases[0]  expected {'Label': '2.0.20260629.0'}  got {'Label': '2.0.20241217.0'}
  $.AvailableOSReleases[1]  expected {'Label': '2.0.20260615.0'}  got {'Label': '2.0.20241113.0'}
  $.AvailableOSReleases[2]  expected {'Label': '2.0.20260515.0'}  got {'Label': '2.0.20241031.0'}
  $.AvailableOSReleases[3]  expected {'Label': '2.0.20260508.0'}  got {'Label': '2.0.20241011.0'}
  $.AvailableOSReleases[4]  expected {'Label': '2.0.20260406.1'}  got {'Label': '2.0.20240910.0'}
  $.AvailableOSReleases[5]  expected {'Label': '2.0.20260302.0'}  got {'Label': '2.0.20240816.0'}
  $.AvailableOSReleases[6]  expected {'Label': '2.0.20260216.0'}  got {'Label': '2.0.20240730.0'}
  $.AvailableOSReleases[7]  expected {'Label': '2.0.20260120.1'}  got {'Label': '2.0.20240709.0'}
  $.AvailableOSReleases[8]  expected {'Label': '2.0.20251208.0'}  got {'Label': '2.0.20240620.0'}
  $.AvailableOSReleases[9]  expected {'Label': '2.0.20251121.0'}  got {'Label': '2.0.20240529.0'}
  ... continuing through $.AvailableOSReleases[45]

Replay divergence key: service=elasticmapreduce|DescribeReleaseLabel|status=200->200|keys=$.AvailableOSReleases[0..45] (36 indices mismatched).

Model evidence: DescribeReleaseLabelOutput.AvailableOSReleases -> OSReleaseList -> OSRelease.Label, documented as the Amazon Linux release in the form 2.0.20220218.1. No modeled error applies; both sides answer 200, so this is a content-fidelity defect in the served catalog.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (replay_wire_corpus).
2. Fixture elasticmapreduce-release-label-and-instance-type-catalog, step task#2, issues DescribeReleaseLabel for the recorded EMR release label against the elasticmapreduce endpoint.
3. Compare the AvailableOSReleases list in the 200 response against the recorded response: the emulator's entries are different Amazon Linux labels, all older than the recorded catalog, starting at index 0 ({'Label': '2.0.20241217.0'} instead of {'Label': '2.0.20260629.0'}) and diverging at 36 of the asserted indices up to index 45.
4. Equivalent by hand: aws emr describe-release-label --release-label <recorded label> and inspect AvailableOSReleases - the newest label returned by the emulator precedes every label the recording reports.
