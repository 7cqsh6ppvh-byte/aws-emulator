Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ds__secretsmanager.create-hybrid-ad-secret-pending-deletion-rejected-until-restored
Issue-Key: ds__secretsmanager.create-hybrid-ad-secret-pending-deletion-rejected-until-restored|_converge#12|AssertionError|raise AssertionError(f"{what} never converged; last read {value!r}")
Issue-Commit: 2a29ef9dc578d351ab7296609ec477ae4ab67fd5

# ds CreateHybridAD refuses a secret that is SCHEDULED FOR DELETION as InvalidParameterException "Invalid Secret ARN(s): <arn>." instead of ClientException "Customer does not have IAM permission(s) to access required Amazon Secrets Manager resources."

> _Note: this issue was identified against the code base at commit `2a29ef9dc578d351ab7296609ec477ae4ab67fd5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateHybridAD

## Description
REOPENS 20261202T193203Z-ds-createhybridad-refuses-an-unresolvable-secretarn-as-clientexception.md: its fix left the call refused. That report covered ONE cause of the secret-refusal path — a SecretArn that resolves to no secret at all — and its fix (InvalidParameterException + "Invalid Secret ARN(s): <arn>.") is now applied to EVERY negative answer the owner of secrets gives, including a secret that exists and is merely scheduled for deletion, which AWS refuses under a different modeled error with different text.

Cause 1 of 1: a credentials secret whose deletion is scheduled (DescribeSecret carries DeletedDate, GetSecretValue is refused InvalidRequestException "You can't perform this operation on the secret because it was marked for deletion.") is a secret the service cannot read the credentials from, not a SecretArn value that is not valid, and it is refused as its own class.

AWS: Smithy (services/service-com-amazonaws-directoryservice-directoryservice-20150416): CreateHybridAD binds ClientException, EntityDoesNotExistException, InvalidParameterException, ADAssessmentLimitExceededException, DirectoryLimitExceededException, UnsupportedOperationException (all client, httpError 400 defaulted) and ServiceException (500). CreateHybridADRequest$SecretArn is @required with pattern ^arn:aws:secretsmanager:[a-z0-9-]+:\d{12}:secret:[a-zA-Z0-9/_+=.@-]+-[a-zA-Z0-9]{6}$; ClientException is documented "A client exception has occurred.", InvalidParameterException "One or more parameters are not valid.". The model does not say which class this cause takes, so for the class and the sentence this is recorded behavior only: the recorded answer for a well-formed SecretArn naming a secret of this account whose deletion has been scheduled is HTTP 400 with __type "ClientException" and Message "Customer does not have IAM permission(s) to access required Amazon Secrets Manager resources." — that whole sentence is FIXED text with no request- or state-derived parts (the directory-service envelope then appends " : RequestId: <per-run request id>", which is not a requirement and which the check strips). Hypothesis: AWS reports the withheld value as an access fault because it does not disclose the secret's lifecycle state to the caller. The same recording shows the refusal is transient: once RestoreSecret clears DeletedDate, the identical CreateHybridAD call reaches the assessment lookup and is refused EntityDoesNotExistException "Assessment Id <the AssessmentId sent> does not exist." (that post-restore expectation already passes).

Emulator: answers HTTP 400 (status correct) with __type "InvalidParameterException" and Message "Invalid Secret ARN(s): <the ARN the request sent>." — the wrong error class and a sentence whose fixed prefix and interpolated request ARN belong to the unresolvable-reference cause. The replayed check re-reads up to 30 times waiting for the ClientException and never sees it: last read ('InvalidParameterException', 'Invalid Secret ARN(s): arn:aws:secretsmanager:<region>:<account>:secret:<name>-<suffix>.'). The emulator reaches this answer because the secret-defect decision folds GetSecretValue's InvalidRequestException (the marked-for-deletion refusal) into the same "names no usable secret" set as ResourceNotFoundException and so raises the UnresolvableArn defect.

Why: a client that catches ClientException around CreateHybridAD — the class AWS throws when the credentials secret cannot be read, and the signal to restore the secret and retry — never catches it, and an SDK consumer sees InvalidParameterException instead, i.e. "re-supply SecretArn", which is exactly the wrong remedy: the ARN is correct and the secret only has to be restored. Orchestration that distinguishes a typo'd/absent reference from a recoverable deletion window cannot tell the two apart, and the message tells the operator the ARN is invalid when it is not.

Fix: the secret-refusal classification of the CreateHybridAD handler's state module — the SecretDefect decision must separate a reference that resolves to NO secret (InvalidParameterException, ARN named) from a secret whose current value the owner withholds because deletion is scheduled (ClientException with the recorded fixed sentence), instead of mapping every client-side GetSecretValue refusal to UnresolvableArn; plus the handler's defect-to-wire-error mapping that picks the modeled error shape, and the unit rows that pin the two classes.

Traces: ds__secretsmanager.create-hybrid-ad-secret-pending-deletion-rejected-until-restored. Related open issue, which this does NOT duplicate and which does not carry this replay key: 20261128T090000Z-directory-service-createhybridad-secret-refusal-sentence-is-emulator-authored.md (it asserts the ClientException CLASS is already right for the entries/withheld causes and asks only for the sentence; for THIS cause the class itself regressed to InvalidParameterException, and the recording supplies the exact ClientException text above). Code: services/service-com-amazonaws-directoryservice-directoryservice-20150416/src/state/hybrid_ad.rs (SECRET_ABSENT_ERROR_CODES at lines 252-256 folds "InvalidRequestException" in; secret_defect at lines 216-238 raises SecretDefect::UnresolvableArn for it; invalid_secret_arns at lines 102-108; the enum's own doc at lines 110-127 states the two-cause rule this cause breaks).

## Evidence
Failing check (mismatch): ds__secretsmanager.create-hybrid-ad-secret-pending-deletion-rejected-until-restored

Replay output:
  AssertionError: CreateHybridAD seeing the scheduled deletion never converged; last read
  ('InvalidParameterException', 'Invalid Secret ARN(s): arn:aws:secretsmanager:us-west-2:000000000000:secret:sim2real-xsvc-hybdel-f2605eb0f43f-6YMnfk.')

Expected (recorded AWS answer for a secret scheduled for deletion), HTTP 400:
  __type  = "ClientException"
  Message = "Customer does not have IAM permission(s) to access required Amazon Secrets Manager resources."  (entirely fixed text; the " : RequestId: <uuid>" envelope suffix is per-run and is stripped by the check)

Actual (emulator), HTTP 400:
  __type  = "InvalidParameterException"
  Message = "Invalid Secret ARN(s): <the SecretArn the request sent>."  (fixed prefix "Invalid Secret ARN(s): " + terminating ".", with the ARN read off the request — the shape of the unresolvable-reference refusal)

The secret name/suffix, Region, account id and request id in the quoted line are per-run values and are not part of the finding; the divergence is the error class and the message's fixed text. The same check's earlier and later phases pass: before the delete, the live secret reaches the assessment lookup and is refused EntityDoesNotExistException "Assessment Id da-9a3f2e71c0b84d5e16 does not exist.", and after RestoreSecret clears DeletedDate the assessment-lookup refusal returns — so only the deletion-scheduled window diverges.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. secretsmanager:CreateSecret with SecretString {"customerAdAdminDomainUsername":"domjoin","customerAdAdminDomainPassword":"<any>"}; keep the returned ARN.
3. ds:CreateHybridAD with that ARN and any pattern-conforming AssessmentId (^da-[0-9a-f]{18}$) that does not exist -> HTTP 400 EntityDoesNotExistException "Assessment Id <id> does not exist." (correct today).
4. secretsmanager:DeleteSecret with RecoveryWindowInDays=7 on that ARN; poll DescribeSecret until DeletedDate is present.
5. Repeat the ds:CreateHybridAD call from step 3. Observe HTTP 400 __type "InvalidParameterException", Message "Invalid Secret ARN(s): <arn>. : RequestId: ..." instead of __type "ClientException", Message "Customer does not have IAM permission(s) to access required Amazon Secrets Manager resources. : RequestId: ...".
6. secretsmanager:RestoreSecret on the ARN and repeat: the call must again be refused EntityDoesNotExistException for the assessment (this part already holds).
7. Equivalently: replay check ds__secretsmanager.create-hybrid-ad-secret-pending-deletion-rejected-until-restored.
