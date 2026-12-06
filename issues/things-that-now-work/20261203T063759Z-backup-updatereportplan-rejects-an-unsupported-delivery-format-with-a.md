Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: backup.report-plan-update-with-unknown-format-rejected
Issue-Shape-Id: com.amazonaws.backup#CryoControllerUserManager
Issue-Key: backup.report-plan-update-with-unknown-format-rejected|run#14|AssertionError|assert (code, message) == ("InvalidParameterValueException", expected), (
Issue-Commit: 8e0ac9d6e2d76111490d25f4106aa7595a67c520

# UpdateReportPlan rejects an unsupported delivery format with a generic re-worded InvalidParameterValueException message instead of AWS's "Invalid delivery format ..." sentence

> _Note: this issue was identified against the code base at commit `8e0ac9d6e2d76111490d25f4106aa7595a67c520`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateReportPlan

## Description
ONE cause, on service `backup`.

Cause 1 of 1: UpdateReportPlan's InvalidParameterValueException message for an unsupported ReportDeliveryChannel.Formats value is a generic parameter-name template rather than the delivery-format sentence AWS emits.

AWS: Smithy (services/service-com-amazonaws-backup-cryocontrollerusermanager): UpdateReportPlan PUT /audit/report-plans/{ReportPlanName}, @idempotent, http code 200; modeled errors ConflictException (client, 409), InvalidParameterValueException (client, httpError 400 defaulted), MissingParameterValueException, ResourceNotFoundException, ServiceUnavailableException. Input member ReportDeliveryChannel targets shape ReportDeliveryChannel, whose member Formats targets FormatList and is documented "The format of your reports: CSV, JSON, or both. If not specified, the default format is CSV." — so CSV and JSON are the only accepted members and anything else must be refused. The model does not state the message text, so for the message this is recorded behavior only: the recording shows the refusal as HTTP 400 InvalidParameterValueException with Message of the form "Invalid delivery format <Format>. Choose one or both of the valid formats, JSON and/or CSV." The fixed text is "Invalid delivery format ", then ". Choose one or both of the valid formats, JSON and/or CSV."; the single variable part is the offending format string taken verbatim from the request's ReportDeliveryChannel.Formats entry (in the recorded run that value happened to be "XML" — a per-request value, not part of the template).

Emulator: the HTTP status (400) and the error code (InvalidParameterValueException) are correct, but the body carries Message = "Parameter Formats is invalid." — a generic "Parameter <memberName> is invalid." template that names the input member instead of the rejected value, drops the offending format entirely and drops the remediation clause naming JSON and CSV. Replay of behavioral check backup.report-plan-update-with-unknown-format-rejected fails at the (code, message) assertion with: refused with 'InvalidParameterValueException' 'Parameter Formats is invalid.'

Why: a client relying on AWS's behavior cannot tell from the emulator's message WHICH format value was rejected or what the allowed set is, so an operator runbook or a retry/repair path that parses the offending token out of the message has nothing to parse. Any assertion, log diff or alarm written against AWS's exact sentence fails against the emulator even though the status and error class match, and a generic per-member message cannot distinguish an unsupported-format rejection from any other Formats-related validation failure.

Fix: the UpdateReportPlan handler's validation of ReportDeliveryChannel.Formats — the InvalidParameterValueException it constructs must use the delivery-format message template (fixed text plus the offending format value from the request) rather than the generic "Parameter <member> is invalid." template. State and the refusal itself are already correct: the check confirms the refused update left ReportDeliveryChannel unchanged and that the follow-up update to ["JSON"] is applied, so only the message construction is at fault. Note the previously fixed issue 20261115T150653Z-backup-aws-backup-report-plan-plane-diverges-deleted-plans.md corrected the re-worded refusal messages on CreateReportPlan and DescribeReportPlan; UpdateReportPlan was not in its scope, so this is the same class of wording defect on a third operation and not a regression of that fix.

Traces: behavioral check backup.report-plan-update-with-unknown-format-rejected.

## Evidence
Behavioral suite simparity-behavioral-aws-v1, service heading `### backup`:

[mismatch] backup.report-plan-update-with-unknown-format-rejected
  check_backup_report_plan_update_with_unknown_format_rejected.py line 105:
    assert (code, message) == ("InvalidParameterValueException", expected)
  AssertionError: an update naming format XML was refused with 'InvalidParameterValueException' 'Parameter Formats is invalid.'

Expected (AWS, as the check builds it from the request's format value):
  code    = "InvalidParameterValueException"
  message = "Invalid delivery format <Format>. Choose one or both of the valid formats, JSON and/or CSV."
            fixed text: "Invalid delivery format " + ". Choose one or both of the valid formats, JSON and/or CSV."
            variable:   <Format> = the rejected ReportDeliveryChannel.Formats entry from the request
            (recorded instance: "XML" — a per-run request value, not a requirement)

Actual (emulator):
  HTTP 400, code = "InvalidParameterValueException"  (both correct)
  message = "Parameter Formats is invalid."          (generic member-name template; offending
                                                      value and the valid-format remediation clause absent)

The check's surrounding assertions are not the divergence: the refused update correctly left ReportDeliveryChannel at Formats ["CSV"], and the subsequent update to Formats ["JSON"] was applied with ReportSetting.ReportTemplate preserved. The sole divergence is the Message text.

Model used: smithy_query query=operation operation=UpdateReportPlan and query=shape shape=ReportDeliveryChannel,InvalidParameterValueException on services/service-com-amazonaws-backup-cryocontrollerusermanager/smithy-model/com-amazonaws-backup-cryocontrollerusermanager.json.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the behavioral suite (simparity-behavioral-aws-v1).
2. Replay check backup.report-plan-update-with-unknown-format-rejected. Equivalently, by hand:
   a. Create an S3 bucket in the test region to receive reports.
   b. backup.create_report_plan(ReportPlanName=<name>, ReportDeliveryChannel={S3BucketName: <bucket>, Formats: ["CSV"]}, ReportSetting={ReportTemplate: "BACKUP_JOB_REPORT"}) and poll describe_report_plan until DeploymentStatus is COMPLETED with Formats ["CSV"].
   c. backup.update_report_plan(ReportPlanName=<name>, ReportDeliveryChannel={S3BucketName: <bucket>, Formats: ["XML"]}) — i.e. PUT /audit/report-plans/<name> with a Formats member that is neither CSV nor JSON.
3. Inspect the 400 response body's Message. The emulator returns "Parameter Formats is invalid."; AWS returns "Invalid delivery format XML. Choose one or both of the valid formats, JSON and/or CSV." — i.e. the fixed text with the rejected format value from the request substituted in.
4. Confirm the rest of the behavior is already correct: describe_report_plan still reports Formats ["CSV"], and a follow-up update_report_plan with Formats ["JSON"] settles with ReportSetting.ReportTemplate still BACKUP_JOB_REPORT.
