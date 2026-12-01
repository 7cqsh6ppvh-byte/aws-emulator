Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__rds.deploy-cfn-rds-db-parameter-group-invalid-parameter-value-rejected-and-rolled-back
Issue-Key: cloudformation__rds.deploy-cfn-rds-db-parameter-group-invalid-parameter-value-rejected-and-rolled-back|run#23|AssertionError|assert param is not None, f"{_PARAM_NAME} is not listed with Source='user' for the control group"
Issue-Commit: 61907eab4af0e1af0f5d4e00306861f8752da170

# cloudformation__rds: an AWS::RDS::DBParameterGroup's declared Parameters are never reported under Source='user' when the declared value equals the family default, so the deployed group reads back as empty

> _Note: this issue was identified against the code base at commit `61907eab4af0e1af0f5d4e00306861f8752da170`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDBParameters

## Description
One net-new root cause under the suite heading `### cloudformation__rds`. Cause 1 of 1: a stack whose only resource is an `AWS::RDS::DBParameterGroup` of Family `mysql8.0` declaring `Parameters: {binlog_row_image: full}` reaches CREATE_COMPLETE, but `DescribeDBParameters(DBParameterGroupName=<group>, Source='user')` then lists no `binlog_row_image` row at all, so the parameter the template applied is invisible to every user-sourced read.

AWS: Smithy `DescribeDBParameters` -> `DBParameterGroupDetails{Parameters: list of Parameter, Marker}`; `DescribeDBParametersMessage$Source` doc: "The parameter types to return. Default: All parameter types returned. Valid Values: user | system | engine-default"; `Parameter$Source` doc: "The source of the parameter value." `ModifyDBParameterGroupMessage$Parameters` / `Parameter$ParameterValue` carry no constraint tying the value to the family default. AWS's rule is that `Source` reports WHERE the value came from, not whether it differs from the engine default: a parameter the caller (here CloudFormation's resource handler) applied to the group is reported with `Source` = `user` and `ParameterValue` exactly as applied, even when that value coincides with the family's published default. The recording for this template shows the control stack reaching CREATE_COMPLETE and `DescribeDBParameters(Source='user')` listing `binlog_row_image` with `ParameterValue` `full`.

Emulator: the stack reaches CREATE_COMPLETE (so the group exists and the earlier half of the check — the out-of-set value `fully` being refused with `Invalid parameter value: fully for: binlog_row_image allowed values are: full,minimal,noblob`, HandlerErrorCode InvalidRequest, and rolled back — now passes), but paging `DescribeDBParameters(DBParameterGroupName=<group>, Source='user')` yields no row whose ParameterName is `binlog_row_image`: the check fails on `assert param is not None` with "binlog_row_image is not listed with Source='user' for the control group". The user-sourced report is therefore empty for a parameter the template set.

Hypothesis (not stated by the model or the recording): the `Source='user'` branch of `services/service-com-amazonaws-rds-amazonrdsv19/src/ops/describe_db_parameters.rs` (lines 225-232) builds its report from `group.overridden_parameters()`, documented there as "the ones whose value is the CALLER's, which are the settings that override what the family publishes rather than repeating it" (`DbParameterGroupRecord::parameter_is_an_override`). `full` IS the mysql8.0 published default for `binlog_row_image`, so a value-vs-default comparison classifies this caller-applied parameter as not-an-override and drops it from the user report. The membership test should be "was this parameter applied to this group", not "does its value differ from the family default". An alternative placement of the same defect — the CloudFormation `AWS::RDS::DBParameterGroup` provider never recording the declared Parameters on the group at all — is excluded for parameters that differ from the default, because the sibling check that applies a non-default value reads it back; a fixer should confirm which of the two stores the value.

Why: a client relying on AWS's behavior reads a CloudFormation-deployed parameter group back through `DescribeDBParameters(Source='user')` to confirm what the stack applied, to diff a group against a baseline, or to copy the group's user settings onto another group. Here that read is silently empty, so the client concludes the template's `Parameters` were never applied, drift detection reports a parameter as unset that is set, and a copy of "the user parameters" of this group loses the setting. Any parameter a template pins to the value that happens to be the engine default disappears from the group's own inventory.

Fix: the `Source='user'` selection in the DescribeDBParameters handler (and the DBParameterGroup state record behind it), so a parameter applied to the group through CreateDBParameterGroup/ModifyDBParameterGroup or the CloudFormation `AWS::RDS::DBParameterGroup` resource is reported under `Source` `user` with the applied `ParameterValue` regardless of whether that value equals the family's published default.

Traces: cloudformation__rds.deploy-cfn-rds-db-parameter-group-invalid-parameter-value-rejected-and-rolled-back (the control half of the check). Code cited: services/service-com-amazonaws-rds-amazonrdsv19/src/ops/describe_db_parameters.rs lines 213-243.

Related but not covering: open issue 20261117T174147Z-cloudformation-rds-3-net-new-causes-an-invalid.md lists this same check id, but for its cause 3 (the handler reason omitting AWS's `(SDK Attempt Count: <n>)` trailer); the replay no longer stops at that assertion and does not report this failure as owned by it, so that cause is passed and this one is past it. Its cause 2 (an UPPERCASE `FULL` value being refused instead of stored) is a different defect on the write path and still owns the sibling check `deploy-cfn-rds-db-parameter-group-binlog-row-image-casing-preserved`. Open issue 20261201T102613Z-rds-describedbparameters-pages-are-built-from-a-parameter.md concerns the published ENGINE-DEFAULT catalog's contents and paging, not the user-sourced report.

## Evidence
Behavioral suite replay against the emulator built from this checkout (overall 1567/2813; bootstrap_signal=false). This check is listed under `### cloudformation__rds` with verdict [mismatch], not marked ALREADY FILED and not marked OWNED by any open issue.

cloudformation__rds.deploy-cfn-rds-db-parameter-group-invalid-parameter-value-rejected-and-rolled-back [mismatch]
  File check_cloudformation__rds_deploy_cfn_rds_db_parameter_group_invalid_parameter_value_rejected_and_rolled_back.py, line 171, in run:
    assert param is not None, f"{_PARAM_NAME} is not listed with Source='user' for the control group"
  AssertionError: binlog_row_image is not listed with Source='user' for the control group

Everything before that assertion matched: the stack declaring `Parameters {binlog_row_image: fully}` settled ROLLBACK_COMPLETE, its ParamGroup CREATE_FAILED reason parsed to ('Invalid parameter value: fully for: binlog_row_image allowed values are: full,minimal,noblob (Service: Rds, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)', 'InvalidRequest'), DescribeDBParameterGroups on the rolled-back name answered ('DBParameterGroupNotFound', 'DBParameterGroup not found: <name>'), and the control stack declaring `Parameters {binlog_row_image: full}` reached CREATE_COMPLETE.

Expected: paging DescribeDBParameters(DBParameterGroupName=<control group>, Source='user') lists a Parameter with ParameterName 'binlog_row_image' and ParameterValue 'full'.
Actual:   no such element on any page — the user-sourced report does not contain the parameter the template applied. The response is HTTP 200 and well-formed; no error code or message is involved.

The parameter name, the value `full` and the group names are this run's values (the group names are generated per run); the requirement is that a parameter applied to the group is reported under Source='user' with the applied value, including when that value equals the family default.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it, then replay the behavioral check cloudformation__rds.deploy-cfn-rds-db-parameter-group-invalid-parameter-value-rejected-and-rolled-back.
2. Equivalently, by hand: CreateStack with a template whose only resource is `AWS::RDS::DBParameterGroup` { DBParameterGroupName: <name>, Family: 'mysql8.0', Description: 'sim2real behavioral check', Parameters: { binlog_row_image: 'full' } } and an Output of Ref on it. Poll DescribeStacks until terminal — it reaches CREATE_COMPLETE.
3. Page `DescribeDBParameters(DBParameterGroupName=<name>, Source='user')` to exhaustion and look for ParameterName 'binlog_row_image'. Expect one element with ParameterValue 'full'; the emulator returns no such element.
4. Contrast with a non-default value to localize the defect: deploy the same template with `Parameters { binlog_row_image: 'minimal' }` and page the same read — if that one IS listed under Source='user', the write path stores the parameter and the Source='user' selection is dropping it because the stored value equals the family's published default; if it is also absent, the CloudFormation AWS::RDS::DBParameterGroup provider never applied the Parameters at all.
5. Also call `DescribeDBParameters(DBParameterGroupName=<name>)` with no Source ("Default: All parameter types returned") and check which Source the binlog_row_image row carries.
6. After the fix, re-replay the check and confirm the control group lists binlog_row_image with Source='user' and ParameterValue 'full', and that DeleteStack then makes DescribeDBParameterGroups answer DBParameterGroupNotFound.
