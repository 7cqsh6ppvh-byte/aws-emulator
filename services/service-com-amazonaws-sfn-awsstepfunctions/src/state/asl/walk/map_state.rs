// SPDX-License-Identifier: CC0-1.0

//! The `Map` state's own walk: how one state reads its items, runs them and reports the
//! Map Run a DISTRIBUTED one starts.
//!
//! One concern of the interpreter, held in a file of its own beside the rest of the walk
//! ([`super`]); the items themselves are run by [`crate::state::asl::map_items`].

use super::*;

impl Interpreter<'_> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn map_state(
        &mut self,
        name: &str,
        state: &Map<String, Value>,
        language: &'static str,
        raw: Value,
        effective: Value,
        context: &Value,
        at: Duration,
    ) -> Result<StateStep, Fault> {
        self.push_entered("MapStateEntered", name, at, &raw);
        // A `Map` state inside the turn of another `Map`'s item records a Map Run of its
        // own, reads the dataset its `ItemReader` names and runs items of its own, so
        // from here that turn may no longer hand a call over and be put down: what this
        // state has already done would be undone with it
        // ([`Interpreter::perform_call`]). The ITEMS of this state are a turn each, and
        // each of those sets its own ([`super::map_items`]).
        self.probing = None;
        let (processor, distributed) = map_processor(name, state).map_err(|failure| failure.at(at))?;
        // "ExecutionType — the execution type [...] its child workflow executions run
        // as": the children of a Distributed Map run as the type that member names, and
        // as the type of the state machine the processor is written in where it names
        // none — the same resolution `DescribeStateMachine` reports for the labeled
        // state machine ARN of this `Map` state. It is what the resource type of each
        // child's own ARN is ([`crate::state::child_execution_arn`]). The two values the
        // language defines are matched exactly, which is all a definition can carry: a
        // value outside them is refused when the definition is created
        // ([`super::diagnose`]).
        let express_children = processor
            .get("ProcessorConfig")
            .and_then(|config| config.get("ExecutionType"))
            .and_then(Value::as_str)
            .map_or(self.express, |named| {
                named == crate::state::STATE_MACHINE_TYPE_EXPRESS
            });
        let (processor_states, processor_start) =
            states_of(processor, &format!("the 'ItemProcessor' of state '{name}'"))
                .map_err(|failure| failure.at(at))?;
        // "A user-defined or an auto-generated string that identifies a Map state":
        // the field the Map Run's own ARN carries, the field the ARN of the CHILD state
        // machine the Map Run runs carries, and the field the ARN of every child
        // execution it starts carries too — so one reading
        // ([`crate::state::map_run_identity::map_state_label`]) serves them all.
        let label = crate::state::map_run_identity::map_state_label(
            &self.machine_name,
            name,
            state.get("Label").and_then(Value::as_str),
        );
        // Which DISTRIBUTED Map state of this walk this one is, in ENTRY order: the Map
        // Run it starts is recorded once its items are done, and the list it goes in is
        // read in this order rather than that one. An inline `Map` starts no Map Run, so
        // it takes no place in that list and is not counted here.
        let entered = self.map_runs_entered;
        // And WHICH entry into a state of this label it is, which is what the Map Run
        // the attempt being continued already started is matched by: a Distributed Map
        // nested inside another is entered once per outer item, and each of those
        // entries is a Map Run of its own.
        let occurrence = self
            .map_runs_entered_by_label
            .get(&label)
            .copied()
            .unwrap_or(0);
        if distributed {
            self.map_runs_entered = self.map_runs_entered.saturating_add(1);
            self.map_runs_entered_by_label
                .insert(label.clone(), occurrence.saturating_add(1));
        }
        // "ItemBatcher — specifies how to batch the items": a state that declares one
        // hands each iteration a BATCH of its items rather than one item, and the
        // `ItemSelector` is applied to each item on the way into its batch.
        let batcher = state.get("ItemBatcher");
        let concurrency = self
            .map_concurrency(state, language, &effective, context)
            .map_err(|failure| failure.at(at))?;
        let tolerated_count = self
            .number_member(
                state,
                language,
                "ToleratedFailureCount",
                &effective,
                context,
                0.0,
            )
            .map_err(|failure| failure.at(at))? as u64;
        let tolerated_percentage = self
            .number_member(
                state,
                language,
                "ToleratedFailurePercentage",
                &effective,
                context,
                0.0,
            )
            .map_err(|failure| failure.at(at))?;

        // A Distributed Map "starts a Map Run", a resource of its own, so the Map Run
        // this state runs as is resolved AS THE STATE IS ENTERED: its items' own
        // results are written under its id ([`crate::state::result_writer`]) and the
        // state's output names its ARN, so neither can wait for the store to mint one.
        // A walk CONTINUING an attempt is handed the Map Run that attempt already
        // started ([`Tasks::map_run`]), which keeps the ARN a client is holding.
        let resumed = match distributed {
            true => self.tasks.map_run(occurrence, &label),
            false => None,
        };
        let map_run_arn = match &resumed {
            Some(resumed) => resumed.arn.clone(),
            None => self.fresh_map_run_arn(&label),
        };
        // "ResultWriter — specifies the Amazon S3 location where Step Functions writes
        // all child workflow execution results": the results it writes are a MAP RUN's,
        // and an inline `Map` starts none — so a state that declares one without a
        // DISTRIBUTED processor describes a dataset there is no run to write, and the
        // state is not run for it rather than run as though the member were not there.
        if !distributed && state.contains_key("ResultWriter") {
            return Err(runtime(format!(
                "the 'Map' state '{name}' carries a 'ResultWriter', which writes the results of a \
                 Map Run, while its processor declares no 'DISTRIBUTED' mode and so starts no Map \
                 Run, so nothing was run for it"
            ))
            .at(at));
        }
        // A DISTRIBUTED `Map` "starts a Map Run", a resource of its own, and the parent
        // execution's history is where that run is named: its items run as CHILD
        // workflow executions with histories of their own, so what the parent records
        // about the fan-out is the RUN rather than the states inside it. ONE pair of
        // events per Map Run — recorded here, where the run's ARN is resolved, and closed
        // once the state has reached its outcome — because ONE Map Run is what the state
        // starts however many attempts its `Retry` makes at it, which is also what the
        // record this state stores reports ([`StartedMapRun`]). An inline `Map` starts no
        // Map Run and writes neither event.
        if distributed {
            self.push_detailed(
                crate::state::EVENT_MAP_RUN_STARTED,
                name,
                at,
                crate::state::EventDetails {
                    map_run_arn: Some(map_run_arn.clone()),
                    ..crate::state::EventDetails::default()
                },
            );
        }
        // "Step Functions starts a child workflow execution for each item": those
        // executions are started BY the service, as the state machine's own execution
        // role, so a role that may not start them is a Map Run that fails having
        // started NONE of them. Asked before the state's items are read, because
        // nothing of the run happens without that grant.
        if distributed {
            if let Some(failure) = self.child_start_denial() {
                self.map_runs.push((
                    entered,
                    StartedMapRun {
                        arn: map_run_arn.clone(),
                        label: label.clone(),
                        status: crate::state::MAP_RUN_STATUS_FAILED,
                        started_at: at,
                        stopped_at: at,
                        max_concurrency: crate::state::reported_max_concurrency(
                            i64::try_from(concurrency).unwrap_or(i64::MAX),
                        ),
                        tolerated_failure_count: i64::try_from(tolerated_count)
                            .unwrap_or(i64::MAX),
                        tolerated_failure_percentage: tolerated_percentage as f32,
                        // Nothing was iterated and nothing was started: the run failed
                        // before its first child, which is what makes a missing grant
                        // tell apart from a granted one.
                        total_items: 0,
                        total_executions: 0,
                        items: Vec::new(),
                        children: Vec::new(),
                        // A run that failed on entry is working on nothing, so no child
                        // of it waits at anything and no child of it can be continued.
                        suspended: false,
                        processor_definition: None,
                    },
                ));
                self.closed_map_run(name, &map_run_arn, Some(&failure), at);
                self.push(crate::state::EVENT_MAP_STATE_FAILED, name, at);
                return self.catch_or_fail(
                    (name, "MapStateExited"),
                    state,
                    language,
                    &raw,
                    &effective,
                    failure,
                    context,
                    at,
                );
            }
        }

        // The tally belongs to the LAST attempt: a retried `Map` state resets it, so
        // what is reported is what the attempt the state ended on did.
        let mut tally = MapTally::default();
        // Where this state's results are written, for a Distributed Map that declares a
        // `ResultWriter`: the destination is read, and the results written, by the
        // attempt that produced them.
        let writer = match distributed {
            true => state.get("ResultWriter"),
            false => None,
        };
        // What the attempt the state ended on WROTE: the document the state puts out
        // for having written its results, which is not the results themselves.
        let mut written: Option<Value> = None;
        // How many items the attempt the state ended on iterated, which is what the Map
        // Run reports: every attempt reads the state's item source again, so the figure
        // belongs to the attempt rather than to the state.
        let mut total_items = 0usize;
        // And how many ITERATIONS it ran, which is one per child workflow execution: a
        // state that batches its items runs one iteration per batch.
        let mut total_executions = 0usize;
        let (outcome, end) = self.with_retries(state, at, &mut |me, at| {
            // Every attempt at this state reads its item source again — a `Retry`
            // re-runs the state, and reading the dataset an `ItemReader` names is part
            // of what the state DOES — so a read that failed is this attempt's failure
            // and the next attempt reads it afresh.
            let read = me
                .map_items(name, state, language, &effective, context)
                .and_then(|items| match batcher {
                    None => Ok(items),
                    Some(batcher) => me.batched_items(
                        name, state, language, batcher, items, &effective, context,
                    ),
                });
            let items = match read {
                Ok(items) => items,
                Err(failure) => return (Err(failure), at),
            };
            // Every attempt iterates those items, so every attempt writes its own
            // `MapStateStarted` — carrying "the size of the array for Map state
            // iterations". The event of a FAILURE is the STATE's rather than the
            // attempt's, and is recorded once after the last attempt.
            me.push_detailed(
                crate::state::EVENT_MAP_STATE_STARTED,
                name,
                at,
                crate::state::EventDetails {
                    length: Some(i32::try_from(items.len()).unwrap_or(i32::MAX)),
                    ..crate::state::EventDetails::default()
                },
            );
            let plan = MapPlan {
                items: &items,
                name,
                label: &label,
                states: processor_states,
                start_at: processor_start,
                selector: match batcher {
                    // A batched state's selector was spent on the items BEFORE they
                    // were placed in their batches, so the batch an iteration is handed
                    // is already the document it runs on.
                    Some(_) => None,
                    None => state.get("ItemSelector").or_else(|| state.get("Parameters")),
                },
                language,
                distributed,
                express_children,
                batched: batcher.is_some(),
                concurrency,
                tolerated_count,
                tolerated_percentage,
                // What the attempt being CONTINUED already ran each item as, for a
                // redrive: the items whose child execution succeeded are not run again.
                resumed: resumed.as_ref().map(|resumed| resumed.items.as_slice()),
            };
            // "The total number of items processed" is a count of the state's ITEMS, which
            // a batched state holds more of than it has iterations ([`item_total`]).
            total_items = crate::state::asl::map_items::item_total(&plan);
            total_executions = plan.items.len();
            // This attempt's own members read `$$.State.RetryCount`, so they are
            // evaluated with the context of the attempt they are on.
            let context = with_retry_count(context, me.retry_count);
            let (mut outcome, end) = me.run_map_items(&plan, &effective, &context, at, &mut tally);
            // An iteration's offset into the run is this walk's LOGICAL clock, which the
            // calls its states made do not advance — so an item whose work really took
            // time finished at an instant later than its offset says. Each child
            // execution's own offset is therefore raised to the span this walk has REALLY
            // spent, read ONCE here, before anything reports a child: the records the
            // store keeps and the results a `ResultWriter` writes are both derived from
            // this offset ([`Interpreter::settle`]), so they cannot disagree, and neither
            // reports a child as having stopped at an instant inside the work it did.
            let spent = crate::state::now()
                .duration_since(me.start)
                .unwrap_or_default();
            // An iteration that SUSPENDED has not finished, so the span this walk
            // really spent says nothing about it: what it reports is where it got to,
            // which is the offset its own task was scheduled at.
            for child in &mut tally.children {
                if child.waiting.is_none() {
                    child.finished_at = child.finished_at.max(spent);
                }
            }
            // An attempt one of whose items is waiting at an activity task of its own has
            // produced NO result: the Map Run is still working on its items, so there is
            // nothing to write for them and the state has not succeeded. What it reached
            // is reported below, where the state suspends ([`ParkedMapRun`]).
            if tally.children.iter().any(|child| child.waiting.is_some()) {
                written = None;
                return (outcome, end);
            }
            // "ResultWriter — specifies the Amazon S3 location where Step Functions
            // writes all child workflow execution results": writing them is part of
            // what this ATTEMPT does, so it happens here — whichever status the items
            // reached, because the results of a failed run are written too — and a
            // write that could not be made is the attempt's own failure, which the
            // state's `Retry` answers for exactly as it answers for its items'. A run
            // that had already failed keeps its own failure, which happened first.
            written = None;
            if let Some(writer) = writer {
                match me.write_results(
                    name, language, writer, &map_run_arn, &tally, &effective, &context,
                ) {
                    Ok(document) => written = Some(document),
                    Err(failure) => {
                        if outcome.is_ok() {
                            outcome = Err(failure);
                        }
                    }
                }
            }
            // An attempt that SUCCEEDED is the state's outcome — of its items AND of the
            // results it wrote for them — so it records the event the state succeeded
            // by. A FAILED attempt is not: the state fails once, after the last attempt
            // its `Retry` made, which is recorded below.
            if outcome.is_ok() {
                me.push(crate::state::EVENT_MAP_STATE_SUCCEEDED, name, end);
            }
            (outcome, end)
        });
        // The state has FAILED, which it records once: here, after the last attempt its
        // `Retry` made.
        if outcome.is_err() {
            self.push(crate::state::EVENT_MAP_STATE_FAILED, name, end);
        }
        // Or one of this state's items is waiting at an activity task of its own: the
        // child workflow execution it runs as suspended there, so the Map Run is still
        // working on its items and this state has no result yet. What the state has done
        // so far is recorded — the run, the items it finished, the children it started
        // and the task each suspended child waits at — and the walk stops here: the
        // states after this one run when the Map Run has finished its items
        // ([`ParkedMapRun`], [`crate::state::map_run_clock`]).
        let suspended = tally.children.iter().any(|child| child.waiting.is_some());
        if suspended {
            let mut finished_items = std::mem::take(&mut tally.items);
            finished_items.sort_by_key(|item| item.finished_at);
            self.map_runs.push((
                entered,
                StartedMapRun {
                    arn: map_run_arn.clone(),
                    label: label.clone(),
                    // "A Map Run whose items have not all finished yet": the status the
                    // items will produce is not known, because they have not produced it.
                    status: crate::state::MAP_RUN_STATUS_RUNNING,
                    started_at: at,
                    stopped_at: end,
                    max_concurrency: crate::state::reported_max_concurrency(
                        i64::try_from(concurrency).unwrap_or(i64::MAX),
                    ),
                    tolerated_failure_count: i64::try_from(tolerated_count).unwrap_or(i64::MAX),
                    tolerated_failure_percentage: tolerated_percentage as f32,
                    total_items: i64::try_from(total_items).unwrap_or(i64::MAX),
                    total_executions: i64::try_from(total_executions).unwrap_or(i64::MAX),
                    items: finished_items,
                    children: std::mem::take(&mut tally.children),
                    suspended: true,
                    // The walk that CONTINUES a suspended child is run against the
                    // processor this state declares, which is that child's own state
                    // machine: it travels with the run so the reply to a worker's token
                    // can be interpreted from the state it answers.
                    processor_definition: Some(
                        child_definition(processor, self.language).to_string(),
                    ),
                },
            ));
            self.parked_map_run = Some(ParkedMapRun {
                state_name: name.to_string(),
                raw_input: raw,
                map_run_arn,
                at: end,
            });
            return Ok(StateStep {
                // The state has produced nothing: what it will put out is built from
                // what its items produce, which the entry that finds them done does.
                value: Value::Null,
                at: end,
                next: Next::Suspended,
            });
        }
        // A Distributed Map "starts a Map Run", a resource of its own; an INLINE Map
        // starts none, so only the distributed mode records one.
        if distributed {
            // The Map Run is CLOSED where the state it belongs to reached its outcome:
            // that outcome is the run's own, so the event reports the status the run
            // ended at and the failure a run that failed ended with, exactly as the
            // record `DescribeMapRun` answers from reports them.
            self.closed_map_run(name, &map_run_arn, outcome.as_ref().err(), end);
            // Held in the order the iterations FINISHED, which is the order the Map
            // Run counts them in: items of one batch run at once, so the one that
            // finished first is not always the one that started first.
            let mut finished_items = std::mem::take(&mut tally.items);
            finished_items.sort_by_key(|item| item.finished_at);
            // Where this state's Map Run belongs in the walk's list is decided by the
            // position its state holds among the Map states ENTERED, never by a
            // position in the list captured before the items ran: the same list is
            // pruned WHILE they run, by the failure of a nested `Parallel` or `Map`
            // ([`Interpreter::abort_units`]), so a position taken at entry no longer
            // names the same place.
            self.map_runs.push((
                entered,
                StartedMapRun {
                    arn: map_run_arn,
                    label: label.clone(),
                    status: if outcome.is_ok() {
                        crate::state::MAP_RUN_STATUS_SUCCEEDED
                    } else {
                        crate::state::MAP_RUN_STATUS_FAILED
                    },
                    started_at: at,
                    stopped_at: end,
                    max_concurrency: crate::state::reported_max_concurrency(
                        i64::try_from(concurrency).unwrap_or(i64::MAX),
                    ),
                    tolerated_failure_count: i64::try_from(tolerated_count).unwrap_or(i64::MAX),
                    tolerated_failure_percentage: tolerated_percentage as f32,
                    total_items: i64::try_from(total_items).unwrap_or(i64::MAX),
                    total_executions: i64::try_from(total_executions).unwrap_or(i64::MAX),
                    items: finished_items,
                    // One child execution per item of the attempt the state ended
                    // on, which is what `ListExecutions` reports for this Map Run.
                    children: std::mem::take(&mut tally.children),
                    // Every item of this run is done: the state reached its outcome,
                    // so no child of it is waiting at a task of its own.
                    suspended: false,
                    processor_definition: None,
                },
            ));
        }
        match outcome {
            Ok(results) => {
                // What the state produced: where its results were WRITTEN for a run
                // that declared a `ResultWriter`, and the results themselves for every
                // other one. The state's own result-side data flow is applied to
                // whichever document that is.
                let produced = written.unwrap_or(results);
                let value = self
                    .produced(state, language, &raw, &effective, Some(produced), context, true)
                    .map_err(|failure| failure.at(end))?;
                self.push_exited("MapStateExited", name, end, &value);
                Ok(StateStep {
                    value,
                    at: end,
                    next: self
                        .next_of(state)
                        .map_err(|failure| failure.at(end))?,
                })
            }
            Err(failure) => self.catch_or_fail(
                (name, "MapStateExited"),
                state,
                language,
                &raw,
                &effective,
                failure,
                context,
                end,
            ),
        }
    }
}

/// The state machine definition the CHILD workflow executions of a Distributed `Map`
/// state run: the `ItemProcessor` the state declares, as a definition of its own.
///
/// "ItemProcessor ... contains the StartAt and States fields": those are what a state
/// machine definition is made of, so the processor IS the child's definition — with its
/// `ProcessorConfig` left out, because that member says how the children RUN (their mode
/// and their workflow type) rather than anything a walk of one reads, and with the query
/// language the state machine THIS state belongs to is written in stated on it, because a
/// state of the processor that declares none takes the state machine's language — never
/// the one the enclosing `Map` state declares for itself.
///
/// It is what the walk continuing a suspended child is run against
/// ([`StartedMapRun::processor_definition`]): a worker's reply is the result of one state
/// of this definition, and the states after it are this definition's own.
fn child_definition(processor: &Value, language: &'static str) -> Value {
    let Some(object) = processor.as_object() else {
        return processor.clone();
    };
    let mut definition = object.clone();
    definition.remove("ProcessorConfig");
    definition
        .entry("QueryLanguage")
        .or_insert_with(|| Value::String(language.to_string()));
    Value::Object(definition)
}
