Issue-Severity: LOW
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cleanrooms__cleanroomsml__cloudformation.deploy-cfn-cleanroomsml-association-nonexistent-algorithm-rejected
Issue-Key: cleanrooms__cleanroomsml__cloudformation.deploy-cfn-cleanroomsml-association-nonexistent-algorithm-rejected|run#22|AssertionError|assert got == want, f"handler reason {got!r}, expected {want!r}"
Issue-Commit: b10bf7fe499e7585ae08645fb67770744205210e

# The emulator's ambient AWS account id is the degenerate all-zeros string 000000000000, so an account-masking client sees a 12-digit run eaten out of an otherwise-faithful CleanRoomsML NotFound handler reason

> _Note: this issue was identified against the code base at commit `b10bf7fe499e7585ae08645fb67770744205210e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateConfiguredModelAlgorithmAssociation

## Description
Cause 1 of 1: the caller identity the emulator serves uses the all-zero 12-digit account id, which AWS never allocates, so that value is a substring of ordinary identifiers and is consumed by any client that redacts or substitutes the caller's own account id.

NOTE: this is the same root cause as open issue 20261113T201216Z-cloudformation-route53-the-emulator-s-ambient-aws-account-identifier-is.md (and 20261205T000944Z-kinesis-the-emulator-s-ambient-aws-account-id.md), observed here through a different service pair and a different failing check; the suite did not mark this check as owned by either, so it is filed with its own replay key and should be closed together with them.

AWS:      CleanRoomsML refuses CreateConfiguredModelAlgorithmAssociation naming a well-formed configured-model-algorithm ARN that does not exist with HTTP 404 ResourceNotFoundException; CloudFormation's AWS::CleanRoomsML::ConfiguredModelAlgorithmAssociation handler surfaces that as the resource's CREATE_FAILED reason `Resource handler returned message: "Configured Model Algorithm: <arn> not found. (Service: CleanRoomsMl, Status Code: 404, Request ID: <id>) (SDK Attempt Count: <n>)" (RequestToken: <token>, HandlerErrorCode: NotFound)`. Fixed text: "Configured Model Algorithm: ", " not found." and the SDK suffix "(Service: CleanRoomsMl, Status Code: 404, Request ID: <id>) (SDK Attempt Count: <n>)"; the only variable part is the configuredModelAlgorithmArn copied verbatim from the request, and the HandlerErrorCode is NotFound. Smithy: CreateConfiguredModelAlgorithmAssociation declares ResourceNotFoundException with httpError 404, and its configuredModelAlgorithmArn member is pattern ^arn:aws[-a-z]*:cleanrooms-ml:[-a-z0-9]+:[0-9]{12}:configured-model-algorithm/[-a-zA-Z0-9_/.]+$ — the account segment is twelve decimal digits. The model says nothing about WHICH account id an emulated caller reports (com.amazonaws.sts#accountType is an unconstrained string): recorded/documented behavior only — the account id a caller reports through sts:GetCallerIdentity and in the account segment of every ARN it owns is an identifier AWS allocates to that account, and is never the all-zero sentinel.

Emulator: the refusal itself is faithful — HTTP 404, HandlerErrorCode NotFound, the fixed text and SDK suffix match, and the ARN is echoed verbatim. What diverges is the identity the emulator speaks for: its ambient account id is the digit string "000000000000". The check masks the caller's own account out of the handler reason before comparing (text.replace(account, "<account>")), so those twelve zeros are consumed twice out of the echoed algorithm id (the 32-character all-zeros id the template asks for) and the compared reason becomes "Configured Model Algorithm: arn:aws:cleanrooms-ml:us-west-2:<account>:configured-model-algorithm/<account><account>00000000 not found. ..." instead of "... /00000000000000000000000000000000 not found. ...". Derivation: the observed string differs from the expected one by exactly two twelve-zero runs replaced with the mask token, leaving eight zeros — only possible when the emulator's account value is itself "000000000000"; no other account value appears in, or would be removed from, this message.

Why:      a client that embeds, redacts or pattern-matches the caller's account id — log scrubbers, ARN parsers, cross-account policy comparators, test harnesses like this one — collides with unrelated digit runs in other identifiers, because an all-zero account id is a substring of many perfectly ordinary ids and is not an identifier AWS would ever hand out. The same value flows into every ARN the emulator mints (including the cleanrooms-ml ARNs whose own modeled pattern expects an allocated 12-digit account), so anything that treats the account segment as a real account, or rejects the reserved all-zero value, misbehaves against the emulator while working against AWS.

Fix:      the emulator's ambient caller identity / default account value — the account the STS identity resolution reports (services/service-com-amazonaws-sts-awssecuritytokenservicev20110615/src/ops/get_caller_identity.rs reads it from the shared identity state) and the value the engine stamps into every minted ARN. It should be a non-degenerate allocated-looking 12-digit account id rather than 000000000000. Nothing in the CleanRoomsML CreateConfiguredModelAlgorithmAssociation handler, its ResourceNotFoundException serializer, or the CloudFormation resource handler needs to change: that refusal already matches AWS, as does the rollback outcome the rest of the check asserts.

Traces:   cleanrooms__cleanroomsml__cloudformation.deploy-cfn-cleanroomsml-association-nonexistent-algorithm-rejected — the control stack deploys to CREATE_COMPLETE, the bad stack reaches ROLLBACK_COMPLETE, and only the account-masked handler-reason comparison fails.

## Evidence
Failing check: cleanrooms__cleanroomsml__cloudformation.deploy-cfn-cleanroomsml-association-nonexistent-algorithm-rejected

AssertionError: handler reason ('Configured Model Algorithm: arn:aws:cleanrooms-ml:us-west-2:<account>:configured-model-algorithm/<account><account>00000000 not found. (Service: CleanRoomsMl, Status Code: 404, Request ID: <id>) (SDK Attempt Count: <n>)', 'NotFound'), expected ('Configured Model Algorithm: arn:aws:cleanrooms-ml:us-west-2:<account>:configured-model-algorithm/00000000000000000000000000000000 not found. (Service: CleanRoomsMl, Status Code: 404, Request ID: <id>) (SDK Attempt Count: <n>)', 'NotFound')

Expected (AWS): with an allocated 12-digit account id, nothing inside the echoed algorithm ARN is masked, so an account-redacting client reads the reason as "Configured Model Algorithm: arn:<partition>:cleanrooms-ml:<region>:<account>:configured-model-algorithm/<the requested id, verbatim> not found. (Service: CleanRoomsMl, Status Code: 404, Request ID: <id>) (SDK Attempt Count: <n>)" with HandlerErrorCode NotFound.

Actual (emulator): same status (404), same HandlerErrorCode (NotFound), same fixed text, same echoed ARN — but the emulator's account value "000000000000" is a substring of the echoed algorithm id, so the account mask replaces two twelve-zero runs inside it and yields "<account><account>00000000". The mask-token positions prove the emulator's account id is the twelve-character all-zero string.

## Steps to Reproduce
1. Boot the emulator and call sts:GetCallerIdentity — observe Account == "000000000000".
2. Create a CloudFormation stack (Capabilities=[CAPABILITY_IAM]) whose template declares an IAM role, an AWS::CleanRooms::Collaboration, an AWS::CleanRooms::Membership and an AWS::CleanRoomsML::ConfiguredModelAlgorithmAssociation whose ConfiguredModelAlgorithmArn is a well-formed but nonexistent arn:${AWS::Partition}:cleanrooms-ml:${AWS::Region}:${AWS::AccountId}:configured-model-algorithm/00000000000000000000000000000000.
3. Wait for the stack to reach ROLLBACK_COMPLETE and read DescribeStackEvents for the CREATE_FAILED row of the Association resource.
4. The ResourceStatusReason is correct, but replacing the caller's account id with a placeholder (as any account-redacting client does) removes twenty-four of the echoed id's thirty-two zeros, because the emulator's account id is itself twelve zeros.
5. Replay: cleanrooms__cleanroomsml__cloudformation.deploy-cfn-cleanroomsml-association-nonexistent-algorithm-rejected.
