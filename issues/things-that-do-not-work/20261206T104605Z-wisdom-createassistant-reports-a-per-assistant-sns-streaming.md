Issue-Source: trace-sweep-divergence
Issue-Trace: wisdom-assistant-association-error-paths
Issue-Step: setup#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: wisdom-assistant-association-error-paths
Issue-Shape-Id: com.amazonaws.wisdom#WisdomService
Issue-Key: wisdom|CreateAssistant|2xx->2xx|$.assistant.integrationConfiguration.topicIntegrationArn
Issue-Commit: 378ede6d403e982f99ac1bcb7c5e7dec63166b38

# wisdom CreateAssistant reports a per-assistant SNS streaming topic ARN that diverges from the recorded topicIntegrationArn

> _Note: this issue was identified against the code base at commit `378ede6d403e982f99ac1bcb7c5e7dec63166b38`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateAssistant

## Description
One cause.

Cause 1 of 1: CreateAssistant answers 200 with an assistant whose integrationConfiguration.topicIntegrationArn is an Amazon SNS topic ARN the emulator itself mints per assistant, and that value is not the chat-streaming topic ARN the recorded fixture holds for the assistant (fixture wisdom-assistant-association-error-paths, step setup#1).

AWS: Smithy (services/service-com-amazonaws-wisdom-wisdomservice/smithy-model): CreateAssistantRequest models NO member for the integration topic (members are clientToken, name (required), type (required), description, tags, serverSideEncryptionConfiguration), and CreateAssistantResponse.assistant is AssistantData whose optional member integrationConfiguration is AssistantIntegrationConfiguration { topicIntegrationArn: GenericArn, @length 1..2048, @pattern ^arn:[a-z-]+?:[a-z-]+?:[a-z0-9-]*?:([0-9]{12})?:[a-zA-Z0-9-:/]+$ }, documented as "The Amazon Resource Name (ARN) of the integrated Amazon SNS topic used for streaming chat messages." The model states nothing about how the service derives that topic, so for the derivation this is recorded behavior only: the recording reports, for the assistant created at this step, the chat-streaming topic ARN the fixture carries as its topic_arn binding — i.e. the topic ARN that the rest of the fixture resolves against (and that a later read of the same assistant/association reports). The recorded step is a 200 success; no error code or message is involved.

Emulator: the step is a 200/200 status match, and every other member of the assistant matches, but $.assistant.integrationConfiguration.topicIntegrationArn diverges: replay reports value_mismatch, expected the fixture's topic_arn value ('{{topic_arn}}' as the fixture binds it) and got an SNS topic ARN of the form arn:aws:sns:<region>:<account>:wisdom-assistant-<assistantId> (one run: arn:aws:sns:us-west-2:000000000000:wisdom-assistant-be0dfa99-9d87-92ae-cfb8-2d51932bc068 - the region, account and uuid there are per-run values, not part of the requirement). The handler mints a fresh v4 assistant id, then provisions a NEW SNS topic named "<arnNamespace>-assistant-<assistantId>" through the in-process SNS callback and stores whatever ARN SNS answered as the assistant's topicIntegrationArn, so the reported topic is derived from the id this emulator just generated rather than being the topic the recording associates with the assistant. Hypothesis: the recorded chat-streaming topic is not named after the per-assistant id the emulator mints (the recording's topic is a value the fixture binds once and reuses), so an ARN composed from a freshly generated assistant id can never equal it.

Why: topicIntegrationArn is the only thing a client has to subscribe to an assistant's chat-message stream. A client that takes the ARN from CreateAssistant and subscribes, or that correlates the assistant's stream topic with a topic it already knows (as this fixture does: it binds the topic ARN once and asserts the assistant reports that same topic), gets a different topic from the emulator than from AWS - it subscribes to a topic nothing publishes to, and any assertion or wiring that joins the assistant to its recorded streaming topic fails.

Fix: the CreateAssistant handler's topic provisioning and the assistant record it writes - the provision hop and the topic name it asks SNS for, and the topic_integration_arn field the record carries and every later read (GetAssistant/ListAssistants, and the association reads) reports from it. Make the reported streaming topic the one the recording associates with the assistant instead of one composed from the newly minted assistant id.

Traces: wisdom-assistant-association-error-paths#setup#1 (CreateAssistant, 200 vs 200, $.assistant.integrationConfiguration.topicIntegrationArn value_mismatch).

## Evidence
Replay of fixture wisdom-assistant-association-error-paths, step setup#1 (CreateAssistant), verdict mismatch:
  expected_status 200, actual_status 200
  detail: $.assistant.integrationConfiguration.topicIntegrationArn: value_mismatch (expected '{{topic_arn}}', got 'arn:aws:sns:us-west-2:000000000000:wisdom-assistant-be0dfa99-9d87-92ae-cfb8-2d51932bc068')
  divergence_key: service=wisdom|CreateAssistant|status=200->200|keys=$.assistant.integrationConfiguration.topicIntegrationArn
Expected (recording): assistant.integrationConfiguration.topicIntegrationArn is the chat-streaming topic ARN the fixture binds as topic_arn and reuses.
Actual (emulator): an SNS topic ARN composed as arn:aws:sns:<region>:<account>:wisdom-assistant-<freshly-minted-assistantId>; the region/account/uuid in the quoted value are per-run and not themselves the requirement.
Source of the emulator behavior: services/service-com-amazonaws-wisdom-wisdomservice/src/ops/create_assistant.rs lines 255-331 (mints assistant_id, then calls service_common::assistant_streaming_topic::provision and stores the answered ARN) and services/common/src/assistant_streaming_topic.rs lines 39-81 (topic_name = "{service_name}-assistant-{assistant_id}", CreateTopic through the in-process SNS callback).
No currently open wisdom issue covers this: the open wisdom issues concern the content plane (DeleteContent/SearchContent pre-resolution 400s, CreateContent/UpdateContent uploadId wording, SendMessage DATA type) and CloudFormation AWS::Wisdom::* registration, none of them CreateAssistant's integrationConfiguration.

## Steps to Reproduce
1. Boot the emulator built from this checkout and replay the wire corpus fixture wisdom-assistant-association-error-paths.
2. At step setup#1 the replay issues POST /assistants (CreateAssistant) with a name and type=AGENT and no integration member (none is modeled).
3. The emulator answers 200; read assistant.integrationConfiguration.topicIntegrationArn in the response body.
4. Compare it with the fixture's recorded topicIntegrationArn for that step (the fixture's topic_arn binding): the emulator returns arn:aws:sns:<region>:<account>:wisdom-assistant-<assistantId> built from the assistant id it just minted, which is not the recorded streaming topic, so the step is reported as a mismatch on $.assistant.integrationConfiguration.topicIntegrationArn while the status matches 200.
