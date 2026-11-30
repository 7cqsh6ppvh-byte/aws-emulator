Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam.change-password-invalid-user-type-rejected iam.change-password-requires-valid-old-password iam.change-password-updates-login-profile iam.iam-access-key-crud iam.user-access-key-round-trips-status-and-never-used iam.requested-region-for-global-iam-is-us-east-1-other-region-denied
Issue-Shape-Id: com.amazonaws.iam#AWSIdentityManagementV20100508
Issue-Key: iam|AttachUserPolicy|NoSuchEntity
Issue-Key: iam.iam-access-key-crud|run#9|AssertionError|assert key_id.startswith("AKIA"), f"expected AKIA-prefixed access key id, got {key_id!r}"
Issue-Key: iam.user-access-key-round-trips-status-and-never-used|run#6|AssertionError|assert key["AccessKeyId"].startswith("AKIA"), f"a long-term key id starts AKIA: {key['AccessKeyId']!r}"
Issue-Key: iam.requested-region-for-global-iam-is-us-east-1-other-region-denied|_assert_stably_denied#18|AssertionError|assert msg == want, f"{action}: AccessDenied message: expected {want!r}, got {msg!r}"
Issue-Commit: 7d44f77e40d0c4fa963b64b70af7b0c0c418236d

# iam: 3 causes — AttachUserPolicy refuses the published IAMUserChangePassword policy with 404 NoSuchEntity, minted access-key ids are EMULATOR-prefixed instead of AKIA, and the ListRoles implicit-deny message carries an authorization-details trailer AWS does not send

> _Note: this issue was identified against the code base at commit `7d44f77e40d0c4fa963b64b70af7b0c0c418236d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachUserPolicy

## Description
THREE net-new root causes in the iam service, each grounded in its own failing behavioral checks reported under the suite's `### iam` heading. ALL THREE must be closed before this issue is submitted. None of the six checks is reported blocked by an unimplemented scaffold stub, and the replay reports none of them owned by an open issue.

=== Cause 1 of 3: AttachUserPolicy answers 404 NoSuchEntity for the published AWS-managed policy arn:aws:iam::aws:policy/IAMUserChangePassword, so no ChangePassword scenario can be set up ===
Failing checks: iam.change-password-invalid-user-type-rejected, iam.change-password-requires-valid-old-password, iam.change-password-updates-login-profile (3 checks).

AWS: Smithy (iam, awsQuery) AttachUserPolicy takes UserName (required, userNameType, @length 1-64, @pattern ^[\w+=,.@-]+$) and PolicyArn (required, arnType, @length 20-2048) and returns an EMPTY output with HTTP 200 when the ARN names an existing attachable policy. Modeled errors: InvalidInputException (400/InvalidInput), LimitExceededException (409/LimitExceeded), NoSuchEntityException (404/NoSuchEntity), PolicyNotAttachableException (400/PolicyNotAttachable), ServiceFailureException (500/ServiceFailure). The message is recorded behavior only: NoSuchEntity carries `Policy <PolicyArn> does not exist or is not attachable.` — fixed text `Policy ` + ` does not exist or is not attachable.` with the request's PolicyArn as the only variable part — and AWS raises it only for an ARN that resolves to NO policy. `IAMUserChangePassword` IS published by AWS in the `aws` namespace at the root path (arn:aws:iam::aws:policy/IAMUserChangePassword, no /service-role/ segment); it is the documented policy that lets an IAM user call iam:ChangePassword on itself. In AWS the attach answers 200 and the policy is then listed by ListAttachedUserPolicies.
Emulator: the attach answers HTTP 404, error code NoSuchEntity, message `Policy arn:aws:iam::aws:policy/IAMUserChangePassword does not exist or is not attachable.` — the emulator's catalog of AWS-managed policies has no entry for it and the handler reports catalog-absence as entity-absence. botocore raises NoSuchEntityException and all three checks abort in setup, before any ChangePassword / GetLoginProfile call is made.
Why: a client relying on AWS's behavior cannot grant a user self-service password change at all, so the entire ChangePassword surface (its NoSuchEntity refusal for a caller with no login profile, its invalid-old-password refusal, and the successful login-profile update) is unreachable. The refusal also misleads: a real, attachable AWS-published ARN is reported as nonexistent, so correct client code — console-equivalent self-service setups, CloudFormation/CDK/Terraform that attach AWS-managed policies by ARN — fails with an error that says the ARN is a typo when it is not.
Fix: the IAM AWS-managed-policy catalog the attach path resolves against, and the AttachUserPolicy/AttachRolePolicy/AttachGroupPolicy handlers that consult it — the catalog must contain the published `aws`-namespace policies (including IAMUserChangePassword at the root path), and the handlers must distinguish "no such policy in the aws namespace" (404 NoSuchEntity) from "published but absent from the emulator's document store", which must not be reported as NoSuchEntity. This is the SAME catalog component as open issues 20261130T114614Z-codecommit-approval-state-checks-are-blocked-iam-attachrolepolicy.md (AWSCodeCommitPowerUser) and 20261115T003554Z-cloudformation-ec2-ecr-iam-lambda-logs-s-iam-simulateprincipalpolicy-answers-501-notimplemented-for-an-aws.md (SimulatePrincipalPolicy); neither carries any of these three replay keys, so neither covers them.
Traces: iam.change-password-invalid-user-type-rejected, iam.change-password-requires-valid-old-password, iam.change-password-updates-login-profile.

=== Cause 2 of 3: CreateAccessKey mints an EMULATOR-prefixed AccessKeyId, so a long-term IAM user key is not in AWS's AKIA access-key-id class ===
Failing checks: iam.iam-access-key-crud, iam.user-access-key-round-trips-status-and-never-used (2 checks).

AWS: Smithy iam#CreateAccessKey -> output {AccessKey required}; AccessKey.AccessKeyId targets accessKeyIdType (@length 16-128, @pattern ^[\w]+$), so the model does not pin the form and the prefix is AWS's documented unique-identifier scheme: a long-term IAM user access key id is 20 characters beginning with the literal `AKIA` (a temporary STS credential begins `ASIA`). The requirement is the FORM — `AKIA` plus 16 further uppercase-alphanumeric characters — never any one run's literal id, which is per-run state; ListAccessKeys must project the identical form.
Emulator: CreateAccessKey answers HTTP 200 with an otherwise correct key, but AccessKeyId is `EMULATOR`-prefixed (observed in this run: `EMULATORAKU4WSFHQTY6` and `EMULATORAKCVI2SG6XYB` — per-run values, not the requirement). It satisfies the Smithy pattern and the 20-character length yet is not in AWS's access-key-id class, so both checks fail on their prefix assertion before reaching their remaining CRUD / status / never-used assertions.
Why: a client relying on AWS's behavior classifies credentials by prefix — long-term vs temporary, secret scanners, policy linters, presign helpers and credential-provider chains all branch on `AKIA`/`ASIA`. Every key the emulator mints is misclassified, and a client that validates the documented prefix rejects it outright.
Fix: the IAM unique-id allocator behind the user access-key state (reached by CreateAccessKey, projected by ListAccessKeys/GetAccessKeyLastUsed) — not the serializer. Open issue 20261126T141645Z-iam-2-net-new-causes-the-accessdenied-authorization.md cause 2 describes this same prefix for a DIFFERENT recorded unit (iam.minted-identifier-prefixes-and-arn-paths) and carries neither of these two replay keys, so it does not cover them; closing this cause must make them pass together.
Traces: iam.iam-access-key-crud, iam.user-access-key-round-trips-status-and-never-used.

=== Cause 3 of 3: the iam:ListRoles implicit-deny AccessDenied message appends an authorization-details trailer this recording does not carry ===
Failing check: iam.requested-region-for-global-iam-is-us-east-1-other-region-denied (1 check).

AWS: Smithy ListRoles models only ServiceFailureException (awsQueryError ServiceFailure, httpError 500); AccessDenied / HTTP 403 is the authorization layer's service-common error and its text is recorded behavior only. For this refusal the recorded Error.Message is ONE sentence and nothing after it: `User: <caller-arn> is not authorized to perform: iam:ListRoles on resource: <resource-description> because no identity-based policy allows the iam:ListRoles action`. Fixed text: `User: ` / ` is not authorized to perform: ` / ` on resource: ` / ` because no identity-based policy allows the ` / ` action`. Variable parts come from the signed request and emulator state: <caller-arn> is the ARN of the IAM user that signed the request, the action is the refused action, and <resource-description> is how IAM names the evaluated resource for iam:ListRoles — `arn:aws:iam::<account>:role/`. HTTP 403 and Error.Code AccessDenied are already correct in the emulator and are not at issue.
Emulator: the deny-reason sentence is byte-for-byte right, then a second sentence AWS did not send for this refusal is appended: `. Go to https://us-east-1.console.aws.amazon.com/iam/home?region=us-east-1#/authorization-details/<authorization-id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <authorization-id>`. The <authorization-id> inside it is a per-run token and is NOT the defect; the defect is the presence of the whole sentence, emitted by the shared denial serializer for every denial regardless of class.
Why: a client relying on AWS's behavior matches, logs or asserts on the denial text; it is handed text AWS never sent, so message-equality assertions and policy-troubleshooting tooling built on real AWS break even though status and code match, and an operator is pointed at an authorization id that identifies nothing. Here it also masks the region-scoping behaviour the check is really about (global IAM served only from us-east-1), because the check cannot get past the message comparison.
Fix: the shared IAM authorization-refusal denial-message builder (the AccessDenied body serializer the iam operation handlers call) — the trailer must be emitted per denial recording/class, not unconditionally. Open issue 20261126T141645Z-iam-2-net-new-causes-the-accessdenied-authorization.md cause 1 reports the same trailer on SEVEN other refusals and carries none of this check's replay key, so it does not cover it; and the sibling family in open issue 20261119T085411Z-iam-every-accessdenied-refusal-message-stops-at-action.md needs the trailer PRESENT, so a blanket choice in either direction keeps half the corpus wrong.
Traces: iam.requested-region-for-global-iam-is-us-east-1-other-region-denied.

## Evidence
From one replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1015/1300 passed (78.1%), 215 mismatched, 70 errored, 0 skipped, bootstrap_signal false. iam answers (hundreds of iam checks pass) and all six checks below are reported under the `### iam` heading, blocked by no unimplemented stub and owned by no open issue.

CAUSE 1 — three [error] checks, all failing identically in setup at the AttachUserPolicy call:

  [error] iam.change-password-invalid-user-type-rejected
  [error] iam.change-password-requires-valid-old-password
  [error] iam.change-password-updates-login-profile
    File "client.py", line 1094, in _make_api_call
      raise error_class(parsed_response, operation_name)
    botocore.errorfactory.NoSuchEntityException: An error occurred (NoSuchEntity) when calling the AttachUserPolicy operation: Policy arn:aws:iam::aws:policy/IAMUserChangePassword does not exist or is not attachable.

  Expected (AWS): HTTP 200, empty AttachUserPolicy output; the policy is attached and appears in ListAttachedUserPolicies for the user. IAMUserChangePassword is published by AWS at arn:aws:iam::aws:policy/IAMUserChangePassword.
  Actual (emulator): HTTP 404, Error.Code 'NoSuchEntity', Error.Message 'Policy arn:aws:iam::aws:policy/IAMUserChangePassword does not exist or is not attachable.' — fixed text 'Policy ' / ' does not exist or is not attachable.' with the request's PolicyArn interpolated; the wording matches AWS's for a genuinely absent policy, but the condition under which it is raised does not. The user names are per-run and not part of the requirement; the PolicyArn is fixed by the checks.

CAUSE 2 — two [mismatch] checks:

  [mismatch] iam.iam-access-key-crud
    AssertionError: expected AKIA-prefixed access key id, got 'EMULATORAKU4WSFHQTY6'
  [mismatch] iam.user-access-key-round-trips-status-and-never-used
    AssertionError: a long-term key id starts AKIA: 'EMULATORAKCVI2SG6XYB'
  Expected (AWS): AccessKey.AccessKeyId is 20 characters beginning with the literal 'AKIA'. Actual (emulator): a 20-character 'EMULATOR'-prefixed token. The two literal ids above are per-run; the AKIA+16 form is the requirement.

CAUSE 3 — one [mismatch] check:

  [mismatch] iam.requested-region-for-global-iam-is-us-east-1-other-region-denied
    AssertionError: iam:ListRoles: AccessDenied message:
      expected 'User: arn:aws:iam::<account>:user/sim2real-reqreg-<id> is not authorized to perform: iam:ListRoles on resource: arn:aws:iam::<account>:role/ because no identity-based policy allows the iam:ListRoles action'
      got      the same sentence + '. Go to https://us-east-1.console.aws.amazon.com/iam/home?region=us-east-1#/authorization-details/<authorization-id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <authorization-id>'
  Error.Code 'AccessDenied' and HTTP 403 matched; only the message differs. The account id, the user name and the authorization id are per-run values filling the template; the sentence's fixed text and the absence of a second sentence are the requirement.

Model grounding — smithy_query on services/service-com-amazonaws-iam-awsidentitymanagementv20100508/smithy-model/com-amazonaws-iam-awsidentitymanagementv20100508.json: AttachUserPolicy input {UserName required userNameType @length 1-64 @pattern ^[\w+=,.@-]+$, PolicyArn required arnType @length 20-2048}, output {} (Unit), errors InvalidInput(400)/LimitExceeded(409)/NoSuchEntity(404)/PolicyNotAttachable(400)/ServiceFailure(500); CreateAccessKey input {UserName existingUserNameType}, output {AccessKey required}, errors LimitExceeded(409)/NoSuchEntity(404)/ServiceFailure(500), AccessKey.AccessKeyId -> accessKeyIdType @length 16-128 @pattern ^[\w]+$; ListRoles errors only ServiceFailure (httpError 500, awsQueryError ServiceFailure). No message text is modelled anywhere, so every quoted sentence is recorded behavior only.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout, then replay simparity-behavioral-aws-v1.
2. Cause 1: iam.CreateUser(UserName='cp-<unique>'), then iam.AttachUserPolicy(UserName='cp-<unique>', PolicyArn='arn:aws:iam::aws:policy/IAMUserChangePassword').
   Expected: HTTP 200, empty output; ListAttachedUserPolicies(UserName='cp-<unique>') then lists (arn:aws:iam::aws:policy/IAMUserChangePassword, IAMUserChangePassword).
   Observed: HTTP 404 NoSuchEntity 'Policy arn:aws:iam::aws:policy/IAMUserChangePassword does not exist or is not attachable.'
   Then let the three checks run past setup so their real assertions are exercised: ChangePassword by a caller with no login profile must answer NoSuchEntity with its exact message (as must GetLoginProfile for it), ChangePassword with a wrong OldPassword must be refused, and ChangePassword by a user with a login profile must update it.
3. Cause 2: iam.CreateUser(UserName='k-<unique>'), then iam.CreateAccessKey(UserName='k-<unique>') and inspect AccessKey.AccessKeyId — it must be 20 characters beginning with the literal 'AKIA', not 'EMULATOR...'. iam.ListAccessKeys(UserName='k-<unique>') must project the identical form, and the key's Status/CreateDate round trip plus GetAccessKeyLastUsed's never-used projection must then be exercised.
4. Cause 3: iam.CreateUser(UserName='reqreg-<unique>') + iam.CreateAccessKey for it, attach no policy, then sign iam.ListRoles with that key alone.
   Expected: HTTP 403, Error.Code 'AccessDenied', Error.Message exactly 'User: arn:aws:iam::<account>:user/reqreg-<unique> is not authorized to perform: iam:ListRoles on resource: arn:aws:iam::<account>:role/ because no identity-based policy allows the iam:ListRoles action' and NOTHING after it.
   Observed: the '. Go to https://us-east-1.console.aws.amazon.com/iam/home?region=us-east-1#/authorization-details/<id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <id>' sentence is appended. Confirm the sibling family of 20261119T085411Z-iam-every-accessdenied-refusal-message-stops-at-action.md still KEEPS the trailer, so the fix is per denial recording, not a blanket on/off. Then let the check continue to its real subject: global IAM is served only from us-east-1 and the same call against another region is refused.
5. Re-replay the six check ids in trace_ids and confirm they pass.
