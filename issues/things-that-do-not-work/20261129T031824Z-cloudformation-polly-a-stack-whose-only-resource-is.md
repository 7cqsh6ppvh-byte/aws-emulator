Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__polly.cfn-polly-lexicon-attributes-and-getatt-read-back-then-not-found-after-delete
Issue-Key: cloudformation__polly.cfn-polly-lexicon-attributes-and-getatt-read-back-then-not-found-after-delete|run#8|AssertionError|assert created == "CREATE_COMPLETE", (
Issue-Commit: 34b3534f05050f63bbe7bf08922dbda3b89b0e7d

# cloudformation__polly: a stack whose only resource is AWS::Polly::Lexicon settles ROLLBACK_COMPLETE after the lexicon is created, so the resource type is undeployable

> _Note: this issue was identified against the code base at commit `34b3534f05050f63bbe7bf08922dbda3b89b0e7d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
Cause 1 of 1: a CloudFormation stack declaring a single AWS::Polly::Lexicon resource plus Outputs that Ref it and Fn::GetAtt its Arn, Alphabet, LanguageCode and LastModified attributes never reaches CREATE_COMPLETE. The resource itself is provisioned successfully (the event stream records Lex CREATE_COMPLETE), and only then the stack rolls back: Lex DELETE_COMPLETE, stack ROLLBACK_COMPLETE.
Failing check: cloudformation__polly.cfn-polly-lexicon-attributes-and-getatt-read-back-then-not-found-after-delete.

AWS: recorded behavior only — CloudFormation's AWS::Polly::Lexicon is not described by the CloudFormation Smithy model (it models the stack API, not resource schemas), and Polly's own model (services/service-com-amazonaws-polly-parrot-v1/smithy-model/com-amazonaws-polly-parrot-v1.json) declares PutLexicon(Name, Content) and LexiconAttributes{Alphabet, LanguageCode, LastModified, LexiconArn, LexemesCount, Size}. The recording shows CreateStack accepting such a template and DescribeStacks reporting StackStatus=CREATE_COMPLETE, with the stack's Outputs resolving: Ref <logical id> to the LexiconArn that ListLexicons reports for the declared Name, GetAtt Arn to that same ARN, GetAtt Alphabet to the alphabet of the submitted PLS document ("ipa" for the check's lexicon), GetAtt LanguageCode to its xml:lang ("en-US"), and GetAtt LastModified to the same instant GetLexicon reports. GetLexicon then returns the declared Name and the Content byte-for-byte, with LexemesCount = the number of <lexeme> elements and Size = the byte length of Content. Deleting the stack deletes the lexicon at Polly, after which GetLexicon answers LexiconNotFoundException "Lexicon not found".
Emulator: CreateStack is accepted and the Lex resource reaches CREATE_COMPLETE, but the stack then rolls the resource back and terminates ROLLBACK_COMPLETE, so DescribeStacks never reports CREATE_COMPLETE and the stack has no Outputs. Decisive event rows recorded by the replay: [('Lex', 'CREATE_COMPLETE'), ('Lex', 'DELETE_COMPLETE'), ('<stack name>', 'ROLLBACK_COMPLETE')]. Because the failure is raised AFTER the resource succeeded and BEFORE any stack Output is read, the stack-level step that fails is the one between them. Hypothesis: the AWS::Polly::Lexicon provider's schema does not expose the four read-only attributes the Outputs reference, so Fn::GetAtt resolution fails the stack (the same shape of failure as the already-filed "Requested attribute <name> does not exist in schema" rollback in 20261127T205541Z-athena-codebuild-dynamodb-ec2-ecs-kinesi-cloudformation-rejects-fn-getatt-dnsentries-on-aws-ec2.md, which is a different resource type and not this defect); the ResourceStatusReason the emulator records for the rollback is the authoritative answer and must be inspected when fixing.
Why: the resource type is unusable from CloudFormation. Any template that provisions a pronunciation lexicon as part of a stack — the normal way a Polly lexicon is managed — ends in a rolled-back stack, so a client gets no stack, no Outputs, and no lexicon, and cannot reach the downstream behavior at all (Ref/GetAtt identity against Polly's own ListLexicons/GetLexicon answer, and the physical delete of the lexicon when the stack is deleted, are both left unverified by this failure).
Fix: the AWS::Polly::Lexicon resource provider in CloudFormation's resource-provider registry and the stack's Output/Fn::GetAtt resolution for it — the provider must publish Arn, Alphabet, LanguageCode and LastModified as readable attributes (and LexemesCount/Size as the typed integers CloudFormation cannot export as string Outputs), sourced from Polly's GetLexicon/ListLexicons state, and stack completion must not roll back a stack whose resources all succeeded. The resource providers are not in services/service-com-amazonaws-cloudformation-cloudformation/src/ops (that directory is generated per stack operation); the provider registry lives outside this crate's ops and could not be cited by file and line here.
Traces: cloudformation__polly.cfn-polly-lexicon-attributes-and-getatt-read-back-then-not-found-after-delete.

## Evidence
Behavioral suite replay against this checkout: 55/68 passed (80.9%); cloudformation__polly 1/2 (50%), 1 failed. bootstrap_signal=false — the emulator served every call.

cloudformation__polly.cfn-polly-lexicon-attributes-and-getatt-read-back-then-not-found-after-delete [mismatch]
  expected: DescribeStacks StackStatus == 'CREATE_COMPLETE'
  actual:   AssertionError: expected CREATE_COMPLETE, got 'ROLLBACK_COMPLETE': [('Lex', 'CREATE_COMPLETE'), ('Lex', 'DELETE_COMPLETE'), ('sim2real-behav-cfn-pollylex-<suffix>', 'ROLLBACK_COMPLETE')]
  (the stack name and the lexicon name are per-run values; the sequence is the requirement: a resource that reached CREATE_COMPLETE must not be deleted and the stack must not roll back)

Template replayed (AWSTemplateFormatVersion 2010-09-09):
  Resources.Lex = {Type: AWS::Polly::Lexicon, Properties: {Name: <=20-char name, Content: <PLS 1.0 document, alphabet="ipa" xml:lang="en-US", one <lexeme><grapheme>W3C</grapheme><alias>World Wide Web Consortium</alias></lexeme>>}}
  Outputs = LexRef: {Ref: Lex}, LexArn: {Fn::GetAtt: [Lex, Arn]}, LexAlphabet: {Fn::GetAtt: [Lex, Alphabet]}, LexLanguageCode: {Fn::GetAtt: [Lex, LanguageCode]}, LexLastModified: {Fn::GetAtt: [Lex, LastModified]}

Assertions the rollback prevented from ever running (all still required): Ref Lex == the LexiconArn ListLexicons reports for the declared Name; GetAtt Arn == that ARN == GetLexicon's LexiconAttributes.LexiconArn; GetAtt Alphabet == 'ipa'; GetAtt LanguageCode == 'en-US'; GetAtt LastModified == LexiconAttributes.LastModified; GetLexicon's Lexicon.Content identical to the declared Content; LexemesCount == 1; Size == len(Content); after DeleteStack, GetLexicon raises LexiconNotFoundException with message 'Lexicon not found'.

## Steps to Reproduce
Boot the emulator from this checkout, then:

1. CreateStack(StackName=<unique>, TemplateBody=<the template above: one AWS::Polly::Lexicon with Name and a valid PLS 1.0 Content, and the five Outputs Ref/GetAtt Arn/Alphabet/LanguageCode/LastModified>).
2. Poll DescribeStacks(StackName=<StackId>) every 2 s until a terminal status. Expected CREATE_COMPLETE; the emulator reports ROLLBACK_COMPLETE.
3. DescribeStackEvents(StackName=<StackId>) and read the ResourceStatusReason of the row that turns the stack to ROLLBACK_IN_PROGRESS — that reason names the stack-level step that fails after Lex reached CREATE_COMPLETE (expected to be the Fn::GetAtt/Output resolution of Arn/Alphabet/LanguageCode/LastModified).
4. After the fix, the stack must CREATE_COMPLETE and its Outputs must equal Polly's own answers: ListLexicons' LexiconArn for the declared Name, GetLexicon's LexiconAttributes.Alphabet ('ipa'), .LanguageCode ('en-US') and .LastModified, with GetLexicon returning the declared Content unchanged, LexemesCount=1 and Size=len(Content).
5. DeleteStack and wait for DELETE_COMPLETE; GetLexicon(Name=<the declared name>) must then fail with LexiconNotFoundException / 'Lexicon not found'.

Re-replay to confirm: cloudformation__polly.cfn-polly-lexicon-attributes-and-getatt-read-back-then-not-found-after-delete.
