Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__ecs__ssm.fargate-task-role-without-ssm-get-parameter-is-denied-the-latency-flag
Issue-Key: cloudwatch__ecs__ssm.fargate-task-role-without-ssm-get-parameter-is-denied-the-latency-flag|_poll#30|AssertionError|raise AssertionError(f"{description} not met within {timeout_s}s; last {last!r}")
Issue-Commit: e5a9a5f3eb862fafd3db3d8449cfebdadcfa7ad2

# ecs: a container program that defines a SHELL FUNCTION never defines it, so every call of that function is a command-not-found and none of the AWS calls in its body are made

> _Note: this issue was identified against the code base at commit `e5a9a5f3eb862fafd3db3d8449cfebdadcfa7ad2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RunTask

## Description
Cause 1 of 1: the ECS container session does not perform a shell FUNCTION DEFINITION, so a container program that factors its work into a function runs none of the commands in that function's body — the function name resolves to nothing for the rest of the run, and every call of it is answered as a command the session has no program for. Failing check id: cloudwatch__ecs__ssm.fargate-task-role-without-ssm-get-parameter-is-denied-the-latency-flag.

AWS: recorded behavior only — no Smithy member describes container execution. The model states only that the program is an argument vector handed to the image: ContainerDefinition$entryPoint is "The entry point that's passed to the container. This parameter maps to Entrypoint in the docker container create command and the --entrypoint option to docker run", and ContainerDefinition$command is the command passed to the container. On AWS that vector is run by the real program the image holds, so when the entry point is ["bash", "-c"] the whole program is read by bash and EVERY form of the shell language bash admits runs — including a function definition (`name() { list; }`) and the later calls of that function. A program whose only AWS-calling command sits inside such a function therefore makes those calls on every iteration.

Emulator: `services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/state/container_shell.rs` parses the program with `brush-parser` and then walks a fixed set of forms. A function definition is not one of them: `run_command` matches only `ast::Command::Simple` and `ast::Command::Compound`, and every other `ast::Command` variant — the function-definition one included — falls into `_ => self.declined()`, which answers EXIT_COMMAND_NOT_FOUND (127) and records the run as having reached a form it does not perform; `run_nested_compound_command`'s own docs state it outright ("Every other compound form — an arithmetic command, a function definition — is one this container does not perform"). Because the definition is declined rather than performed, no function is registered in the session, so each later call of that name is also declined (`declined_command`), and the commands in the body never run. In the replayed check, both Fargate tasks' publisher programs define `put() { aws cloudwatch put-metric-data … ; }` and then call `put "…"` inside a `while true` loop; neither task ever published a single datapoint, and the check's differential barrier — which polls until the control task has at least 3 `FlagReads{Result=ok}` samples and the denied task at least 3 `FlagReads{Result=denied}` samples — timed out with `AssertionError: the control reading the flag and the denied task reporting refusals not met within 420s; last (0, 0)`. The `denied` task needs nothing but `cloudwatch:PutMetricData`, which its role carries, so its zero is not a permission outcome: the call was never made.

Why: a client whose containerised workload is written the way real workloads are — one helper function wrapping the metric/trace/log publication, called from several branches — observes a task that reaches RUNNING, reports no error, and emits nothing at all. Every observation built on that workload is then silently empty: no metric series appears, so alarms stay INSUFFICIENT_DATA, dashboards stay blank, and any permission differential (the role that may read a parameter vs. the role that may not) is indistinguishable from the role that works, because both sides publish zero. This is the failure direction that hides breakage rather than surfacing it.

Fix: the container session's command walk in `state::container_shell` — `run_command` must perform the function-definition form by binding the name to its body in the session, and simple-command resolution must look up a session-defined function before declining a name, running its body as a compound list under the existing step, nesting and byte budgets (positional parameters of the call, and `return`, belong with it). Alternatively adopt the shared `service_common::posix_shell_session` walk the module docs already point at, if that walk performs functions. Add a test that drives a container program which defines a function wrapping an `aws` command and calls it from a loop, and asserts the call was really made.

Related but not covering: the open issue `20261126T000000Z-ecs-the-container-session-declines-the-shell-form-a-recorded-publisher-program-is-written-in.md` reports the same SHAPE of defect for its sibling check and hypothesises here-documents and `date` as the declined forms; those two forms are now described as performed by this module (shared `posix_shell_files` here-input, and the clock program), and the form this check's program uses is a function definition, which that issue does not name. The suite did not mark this check as owned by it.

Traces: cloudwatch__ecs__ssm.fargate-task-role-without-ssm-get-parameter-is-denied-the-latency-flag.

## Evidence
Failing check: [mismatch] cloudwatch__ecs__ssm.fargate-task-role-without-ssm-get-parameter-is-denied-the-latency-flag

Expected (AWS): both Fargate tasks run their `bash -c` publisher program; the task role carrying `ssm:GetParameter` publishes `FlagReads{Result=ok}` and `APILatency{Service=Quartz,Operation=ReportPerson}` each iteration, the task role withholding it publishes `FlagReads{Result=denied}` and no latency. The check polls `cloudwatch:GetMetricStatistics` until the ok-count and the denied-count are each >= 3.

Actual (emulator): the polled pair never moves off zero —
  AssertionError: the control reading the flag and the denied task reporting refusals not met within 420s; last (0, 0)
No datapoint was published by EITHER task, including the task whose role carries `cloudwatch:PutMetricData` and needs no other permission, so the refusal is not an authorization outcome.

The program both tasks run factors its only publishing command into a shell function:
  put() { aws cloudwatch put-metric-data --namespace "$NS" --metric-data "$1" || echo "put failed"; }
  while true; do … put "[{\"MetricName\":\"FlagReads\",…}]" … sleep 2; done

Emulator code path: services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/state/container_shell.rs
  - run_command (~line 2336): matches `ast::Command::Simple` and `ast::Command::Compound(..)` only; `_ => self.declined()` (~line 2347) catches the function-definition variant.
  - declined() (~line 1431): sets `unperformed = true` and returns EXIT_COMMAND_NOT_FOUND = 127 (~line 324).
  - run_nested_compound_command docs (~line 1543): "Every other compound form — an arithmetic command, a function definition — is one this container does not perform."
Nothing registers a function, so the later `put …` calls are declined by name as well and the `aws cloudwatch put-metric-data` in the body is never performed.

Smithy (ecs, com-amazonaws-ecs-amazonec2containerservicev20141113): ContainerDefinition$entryPoint — "The entry point that's passed to the container. This parameter maps to Entrypoint in the docker container create command and the --entrypoint option to docker run." No member constrains which shell forms a program may use; AWS runs the image's real shell.

## Steps to Reproduce
1. `ssm:PutParameter` a String parameter, and create two IAM roles trusted by `ecs-tasks.amazonaws.com`: one with `cloudwatch:PutMetricData` + `ssm:GetParameter` on that parameter, one with `cloudwatch:PutMetricData` only.
2. `ecs:RegisterTaskDefinition` (FARGATE, awsvpc) for each role with `entryPoint: ["bash", "-c"]` and a `command` whose program DEFINES A FUNCTION and calls it, e.g.
     put() { aws cloudwatch put-metric-data --namespace "$NS" --metric-data "$1" || echo "put failed"; }
     while true; do put '[{"MetricName":"FlagReads","Dimensions":[{"Name":"Result","Value":"ok"}],"Value":1,"Unit":"Count"}]'; sleep 2; done
   plus a `logConfiguration` using the `awslogs` driver.
3. `ecs:RunTask` both task definitions and poll `cloudwatch:GetMetricStatistics` on the namespace for `FlagReads` with `Statistics=["SampleCount"]`, `Period=60`: no datapoint ever appears for either task, for up to 420 s.
4. `logs:GetLogEvents` on the tasks' streams: the lines the function body would have written are absent, and `ecs:DescribeTasks` reports no exit code for the container (the run is marked as having reached a form the session does not perform).
5. Rewrite the SAME program with the function body inlined at each call site: the `aws cloudwatch put-metric-data` calls are then performed and the datapoints appear — isolating the function-definition form as the cause.
6. Re-replay check id cloudwatch__ecs__ssm.fargate-task-role-without-ssm-get-parameter-is-denied-the-latency-flag to confirm the fix.
