Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rtbfabric.associate-and-disassociate-certificate-lifecycle rtbfabric.create-requester-gateway-invalid-vpc-pattern-rejected rtbfabric.get-requester-gateway-not-found
Issue-Shape-Id: com.amazonaws.rtbfabric#RTBFabric
Issue-Key: iam|CreateServiceLinkedRole|AccessDenied
Issue-Commit: 3d90268d0049b87ab90e11a45a5baa798cc5ca02

# rtbfabric gateway checks blocked: CreateServiceLinkedRole refuses the rtbfabric.amazonaws.com service principal with AccessDenied

> _Note: this issue was identified against the code base at commit `3d90268d0049b87ab90e11a45a5baa798cc5ca02`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateServiceLinkedRole

## Description
Cause 1 of 1: the service-linked-role registry the emulator's IAM CreateServiceLinkedRole consults does not carry the `rtbfabric.amazonaws.com` service principal, so every rtbfabric check that has to establish AWSServiceRoleForRTBFabric before creating a gateway is refused at that first call and never reaches rtbfabric at all. Failing checks: rtbfabric.associate-and-disassociate-certificate-lifecycle, rtbfabric.create-requester-gateway-invalid-vpc-pattern-rejected, rtbfabric.get-requester-gateway-not-found.

AWS: Smithy (services/service-com-amazonaws-iam-awsidentitymanagementv20100508) — CreateServiceLinkedRole takes a required AWSServiceName (groupNameType, @length 1-128, @pattern ^[\w+=,.@-]+$), documented as "the service principal for the Amazon Web Services service to which this role is attached ... for example: elasticbeanstalk.amazonaws.com", and returns CreateServiceLinkedRoleResponse carrying the created Role on HTTP 200. Its ONLY modeled errors are InvalidInputException (httpError 400, awsQueryError InvalidInput), LimitExceededException (409, LimitExceeded), NoSuchEntityException (404, NoSuchEntity) and ServiceFailureException (500, ServiceFailure) — there is no AccessDenied in the operation's closure. AWS RTB Fabric is a service that publishes a service-linked role (AWSServiceRoleForRTBFabric) for the principal rtbfabric.amazonaws.com, which is exactly why the recorded rtbfabric checks create it before CreateRequesterGateway/CreateResponderGateway: on AWS this call answers HTTP 200 with the minted role, or — when the account already holds it — the modeled InvalidInput duplicate refusal ("Service role name <RoleName> has been taken in this account, please try a different suffix."). Both of those are accepted by the checks (they tolerate codes InvalidInput / AlreadyExists); recorded behavior only for the fact that the principal is accepted at all.

Emulator: HTTP 403 with error code `AccessDenied` and message `rtbfabric.amazonaws.com is not a valid AWS service name (Service Principal)`. In that message the fixed text is "<AWSServiceName> is not a valid AWS service name (Service Principal)" and the only variable part is the AWSServiceName copied from the request — i.e. the emulator is classifying a real, role-publishing AWS service principal as naming no AWS service. Two things diverge: (a) the principal is rejected when AWS accepts it, and (b) the refusal is carried by an error code, AccessDenied, that this operation does not model, so even a legitimately-unsupported principal would be reported outside the operation's modeled error set instead of through InvalidInputException (400).

Why: a client cannot bootstrap RTB Fabric at all. AWSServiceRoleForRTBFabric is a prerequisite for CreateRequesterGateway/CreateResponderGateway, so a caller following AWS's documented setup gets a hard 403 AccessDenied on step one — an error class that reads as a credentials/permissions problem rather than an unsupported input, is not in the operation's modeled errors so SDK error handling cannot match it, and is not retryable. Every downstream rtbfabric control-plane behavior (gateway creation, certificate association, not-found semantics) becomes unreachable, and the AccessDenied wrongly tells operators their credentials are at fault.

Fix: the iam crate's service-linked-role registry and the CreateServiceLinkedRole handler that gates on it — register rtbfabric.amazonaws.com with its published role name (AWSServiceRoleForRTBFabric) in the registry the handler looks the principal up in, so the create mints the role under the reserved service-role path and answers 200 with the Role (and the modeled InvalidInput duplicate message on a second create). Separately, the handler's "unknown principal" branch should refuse through a modeled client error of the operation (InvalidInputException, 400) rather than an unmodeled AccessDenied.

Traces: rtbfabric.associate-and-disassociate-certificate-lifecycle, rtbfabric.create-requester-gateway-invalid-vpc-pattern-rejected and rtbfabric.get-requester-gateway-not-found all abort at iam.create_service_linked_role(AWSServiceName="rtbfabric.amazonaws.com"). The gating lookup and the AccessDenied return are at services/service-com-amazonaws-iam-awsidentitymanagementv20100508/src/ops/create_service_linked_role.rs:212-218 (crate::state::published_service_linked_role_name / crate::state::PUBLISHED_SERVICE_LINKED_ROLE_NAMES), with the message template at lines 101-103 of the same file. The one existing open iam issue naming this family, 20261029T234938Z-iam-deleteservicelinkedrole-answers-404-nosuchentity-for-an-existing.md, is about DeleteServiceLinkedRole's lookup and does not cover this create-side registry gap.

## Evidence
Behavioral suite simparity-behavioral-aws-v1: 7/10 passed, 3 errored, all 3 under service heading `### rtbfabric` and all with the identical terminal exception:

  botocore.exceptions.ClientError: An error occurred (AccessDenied) when calling the CreateServiceLinkedRole operation: rtbfabric.amazonaws.com is not a valid AWS service name (Service Principal)

Expected (AWS): HTTP 200 with CreateServiceLinkedRoleResponse.Role for AWSServiceName=rtbfabric.amazonaws.com, or the modeled InvalidInput (400) duplicate refusal if AWSServiceRoleForRTBFabric already exists. The checks' helper explicitly tolerates only codes InvalidInput / AlreadyExists:

    try:
        iam.create_service_linked_role(AWSServiceName="rtbfabric.amazonaws.com")
    except ClientError as exc:
        if exc.response["Error"]["Code"] not in ("InvalidInput", "AlreadyExists"):
            raise

Actual (emulator): HTTP 403, Error.Code=AccessDenied, Error.Message="rtbfabric.amazonaws.com is not a valid AWS service name (Service Principal)". AccessDenied is not among the operation's modeled errors per smithy_query(query="operation", operation="CreateServiceLinkedRole"): {InvalidInputException 400/InvalidInput, LimitExceededException 409/LimitExceeded, NoSuchEntityException 404/NoSuchEntity, ServiceFailureException 500/ServiceFailure}.

Source confirmation: create_service_linked_role.rs returns Scaffolded::access_denied(not_a_valid_service_name(..)) whenever crate::state::published_service_linked_role_name(&input.aws_service_name) yields None — i.e. the principal is simply absent from the registry; the handler's own comment states the registry "is the catalog of the role AWS publishes per service principal".

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Run the behavioral suite (simparity-behavioral-aws-v1).
3. Any of the three rtbfabric checks (e.g. rtbfabric.get-requester-gateway-not-found) calls, via its _ensure_rtbfabric_slr helper:
     iam.create_service_linked_role(AWSServiceName="rtbfabric.amazonaws.com")
   Equivalently: aws iam create-service-linked-role --aws-service-name rtbfabric.amazonaws.com against the emulator endpoint.
4. Observe HTTP 403 AccessDenied "rtbfabric.amazonaws.com is not a valid AWS service name (Service Principal)". AWS answers HTTP 200 with the AWSServiceRoleForRTBFabric Role (or modeled InvalidInput 400 if it already exists), so the check aborts before issuing any rtbfabric call.
5. Repeat the same call with AWSServiceName=elasticbeanstalk.amazonaws.com to confirm the registered-principal path works and that only the rtbfabric principal is missing.
