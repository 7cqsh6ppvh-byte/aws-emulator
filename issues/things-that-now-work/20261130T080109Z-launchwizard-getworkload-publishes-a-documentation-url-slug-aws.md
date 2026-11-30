Issue-Source: trace-sweep-divergence
Issue-Trace: launch-wizard-workload-catalog-discovery
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: launch-wizard-workload-catalog-discovery
Issue-Shape-Id: com.amazonaws.launchwizard#LaunchWizard
Issue-Key: launchwizard|GetWorkload|2xx->2xx|$.workload.documentationUrl
Issue-Commit: a0d4f0f1d4599d430228adb06248a45e4285f3a4

# launchwizard GetWorkload publishes a documentation URL slug AWS does not serve

> _Note: this issue was identified against the code base at commit `a0d4f0f1d4599d430228adb06248a45e4285f3a4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetWorkload

## Description
ONE cause.

Cause 1 of 1 — GetWorkload serves the wrong documentationUrl for a catalog workload.
AWS: Smithy: GetWorkload, http POST /getWorkload, success 200, input workloadName required @length 1..100 @pattern ^[A-Za-z][a-zA-Z0-9-_]*$, output member `workload` of WorkloadData; errors ResourceNotFoundException (404), ValidationException (400), InternalServerException (500). The model does not constrain the URL text, so the value is recorded behavior only: for the SAP workload AWS serves documentationUrl 'https://docs.aws.amazon.com/launchwizard/latest/userguide/launch-wizard-sap.html' — the AWS User Guide page for that workload. The host and path are AWS's published documentation location, not a per-environment or per-run value.
Emulator: 200, with $.workload.documentationUrl = 'https://docs.aws.amazon.com/launchwizard/latest/userguide/launch-wizard-sap-landing.html'. The host is right; the emulator substitutes its own page slug ('...-sap-landing.html'), which is not a page AWS serves. The same wrong slug appears for SAP in ListWorkloads, so the defect is in the shared workload-catalog record rather than in this one response shape.
Why: documentationUrl is the link a console or CLI wrapper hands the user for the workload; against the emulator that link resolves to nothing on docs.aws.amazon.com. A client that asserts on, caches or follows the documented URL diverges from AWS.
Fix: the launchwizard crate's seeded workload-catalog record for each workload (read by the GetWorkload handler and by ListWorkloads) must carry AWS's published documentationUrl verbatim instead of a locally derived doc slug.
Traces: launch-wizard-workload-catalog-discovery#task#2.

Note: the open issue 20261125T031912Z-launchwizard-listdeploymentpatternversions-ignores-the-request-s-page-scope.md owns the ListDeploymentPatternVersions pagination divergence on this fixture (step task#5) and does not cover this cause; the resolved issue 20261109T152700Z-launchwizard-getworkload-serves-an-off-emulator-icon-url-and... concerned the icon URL and accountConstraints, not documentationUrl.

## Evidence
Replay of trace set simparity-wire-aws-v1, fixture launch-wizard-workload-catalog-discovery step task#2, operation GetWorkload, expected 200 / actual 200:
  $.workload.documentationUrl: expected 'https://docs.aws.amazon.com/launchwizard/latest/userguide/launch-wizard-sap.html', got 'https://docs.aws.amazon.com/launchwizard/latest/userguide/launch-wizard-sap-landing.html' (verdict mismatch, divergence_key service=launchwizard|GetWorkload|status=200->200|keys=$.workload.documentationUrl).
The same wrong slug is reported for the SAP workload by ListWorkloads in fixture launch-wizard-catalog-list-workloads step task#1 ($.workloads[2].documentationUrl), filed under the launch-wizard catalog bundle.
Model reference: smithy_query(operation=GetWorkload) on services/service-com-amazonaws-launchwizard-launchwizard/smithy-model/com-amazonaws-launchwizard-launchwizard.json — POST /getWorkload, 200, output workload: WorkloadData.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Replay trace set simparity-wire-aws-v1.
3. Replay fixture launch-wizard-workload-catalog-discovery step task#2 — POST /getWorkload with {"workloadName":"SAP"}.
4. Read $.workload.documentationUrl: the emulator returns the '...launch-wizard-sap-landing.html' slug where AWS returns '...launch-wizard-sap.html'.
