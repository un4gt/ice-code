//! The native conversation survives its live provider session and execution attempt.

use ice::provider::ProviderDriver;

use super::*;

pub(super) fn session_id(run_id: Uuid) -> String {
    format!("session:{run_id}")
}

pub(super) fn project(
    projection: &mut Value,
    thread: &Thread,
    workspace: Option<&Workspace>,
    catalogs: &ProviderCatalogs,
    usage: Option<ice::orchestration::ContextUsage>,
) {
    let (Some(native_thread), Some(catalog)) = (
        thread.native_id.as_deref(),
        catalogs.get(&thread.model.instance_id),
    ) else {
        return;
    };
    let driver = catalog.driver.driver_kind();
    let instance = &thread.model.instance_id;
    let compacted = usage.is_none()
        && thread.local_runs().last().is_some_and(|run| {
            run.model == thread.model
                && run.provider_thread_id == thread.native_id
                && run.completed_compaction()
        });
    let supports_compaction = thread.supports_manual_compaction(catalog.driver, usage.as_ref());
    projection["providerThreads"] = json!([{
        "id":native_thread, "driver":driver, "providerInstanceId":instance, "providerSessionId":null,
        "appThreadId":thread.id, "ownerNodeId":null, "nativeConversationHeadRef":null,
        "nativeThreadRef":{"driver":driver, "nativeId":native_thread, "strength":"strong"},
        "status":if thread.metadata.archived_at.is_some() { "archived" } else { "idle" },
        "firstRunOrdinal":null, "lastRunOrdinal":null, "handoffIds":[],
        "supportsManualCompaction":supports_compaction, "contextCompacted":compacted,
        "contextUsage":usage,
        "forkedFrom":null, "createdAt":thread.created_at, "updatedAt":thread.updated_at
    }]);
    let Some(run) = thread.runs.last().filter(|run| {
        run.status == RunStatus::Running
            && !run.stop_requested
            && run.chat_message_id().is_some()
            && run.provider_thread_id.as_deref() == Some(native_thread)
            && run.model == thread.model
    }) else {
        return;
    };
    let Some(native_turn) = &run.provider_turn_id else {
        return;
    };
    let Some(cwd) = thread.metadata.worktree_path.as_ref().or_else(|| {
        workspace?
            .projects
            .get(&thread.project_id)
            .map(|project| &project.root)
    }) else {
        return;
    };
    let Some(projected) = projection["runs"].as_array_mut().and_then(|runs| {
        runs.iter_mut()
            .rev()
            .find(|entry| entry["status"] == "running")
    }) else {
        return;
    };
    let session = session_id(run.id);
    let attempt = format!("attempt:{}", run.id);
    let ordinal = projected["ordinal"].clone();
    projected["activeAttemptId"] = json!(attempt);
    projected["rootNodeId"] = json!(run.id);
    projection["attempts"] = json!([{
        "id":attempt, "runId":run.id, "attemptOrdinal":1, "rootNodeId":run.id,
        "providerInstanceId":instance, "providerThreadId":native_thread, "providerTurnId":native_turn,
        "reason":if run.restart_of.is_some() { "steering_restart" } else { "initial" },
        "status":"running", "startedAt":run.started_at, "completedAt":null
    }]);
    projection["nodes"] = json!([{
        "id":run.id, "threadId":thread.id, "runId":run.id, "parentNodeId":null, "rootNodeId":run.id,
        "kind":"root_turn", "status":"running", "countsForRun":true,
        "providerThreadId":native_thread, "providerTurnId":native_turn, "nativeItemRef":null,
        "runtimeRequestId":null, "checkpointScopeId":null, "startedAt":run.started_at, "completedAt":null
    }]);
    projection["providerSessions"] = json!([{
        "id":session, "driver":driver, "providerInstanceId":instance, "status":"running",
        "cwd":cwd, "model":run.model.model, "capabilities":capabilities(catalog.driver, instance),
        "createdAt":run.requested_at, "updatedAt":thread.updated_at, "lastError":null
    }]);
    projection["providerTurns"] = json!([{
        "id":native_turn, "providerThreadId":native_thread, "nodeId":run.id, "runAttemptId":attempt,
        "nativeTurnRef":{"driver":driver, "nativeId":native_turn, "strength":"strong"},
        "ordinal":ordinal, "status":"running", "startedAt":run.started_at, "completedAt":null
    }]);
    let provider = &mut projection["providerThreads"][0];
    provider["providerSessionId"] = json!(session);
    provider["status"] = json!("active");
    provider["lastRunOrdinal"] = ordinal;
}

// The V2 client requires a complete capability set. Advertise only operations
// available through this server. Compaction-time steering is buffered by delivery.
fn capabilities(driver: ProviderDriver, instance: &str) -> Value {
    let codex = driver == ProviderDriver::Codex;
    // Other instances can still fork through the environment's portable handoff.
    let native_fork = codex && instance == crate::orchestration::CODEX_INSTANCE;
    let steer = driver.supports_steer();
    let interactions = driver.interaction_capabilities();
    json!({
        "sessions": {
            "supportsMultipleProviderThreadsPerSession":false, "supportsModelSwitchInSession":codex,
            "supportsProviderSwitchingViaHandoff":false, "supportsRuntimeModeSwitchInSession":codex,
            "pendingRequestsSurviveRestart":false
        },
        "threads": {
            "canCreateEmptyThread":false, "canReadThreadSnapshot":false, "canRollbackThread":false,
            "canForkThread":native_fork, "canForkFromTurn":native_fork, "canForkFromSubagentThread":false,
            "exposesNativeThreadId":true
        },
        "turns": {
            "exposesNativeTurnId":true, "emitsTurnStarted":true, "emitsTurnCompleted":true,
            "supportsInterrupt":true, "supportsActiveSteering":steer, "activeSteeringDuringCompaction":steer,
            "supportsSteeringByInterruptRestart":false, "supportsQueuedMessages":true,
            "terminalStatusQuality":"strong"
        },
        "streaming": {
            "streamsAssistantText":true, "streamsReasoning":codex, "streamsToolOutput":codex,
            "streamsPlanText":false, "emitsMessageCompleted":true
        },
        "tools": {
            "exposesToolItemIds":true, "emitsToolStarted":true, "emitsToolCompleted":true,
            "emitsToolOutput":true, "supportsMcpTools":codex, "supportsDynamicToolCallbacks":false
        },
        "approvals": {
            "supportsCommandApproval":interactions.command_approval, "supportsFileReadApproval":false,
            "supportsFileChangeApproval":interactions.file_change_approval,
            "supportsApplyPatchApproval":interactions.apply_patch_approval,
            "approvalsHaveNativeRequestIds":true, "approvalCallbacksAreLiveOnly":true,
            "approvalsCanOriginateFromSubagents":false
        },
        "planning": {
            "emitsPlanUpdated":codex, "emitsTodoList":false, "emitsProposedPlan":false,
            "supportsStructuredQuestions":interactions.structured_questions, "planDeltasHaveItemIds":false
        },
        "subagents": {
            "supportsSubagents":codex, "exposesSubagentThreadIds":codex, "emitsSubagentLifecycle":codex,
            "canWaitForSubagents":false, "canCloseSubagents":false, "canForkSubagentThread":false
        },
        "context": {
            "acceptsSystemContext":false, "acceptsDeveloperContext":false, "acceptsSyntheticUserContext":true,
            "canGenerateSummaries":false, "canConsumeHandoffSummaries":false, "supportsDeltaHandoff":false,
            "supportsFullThreadHandoff":false, "maxRecommendedHandoffChars":null
        },
        "checkpointing": {
            "appCanCheckpointFilesystem":false, "supportsNestedCheckpointScopes":false,
            "providerCanRollbackConversation":false, "providerRollbackReturnsSnapshot":false,
            "providerCanReadConversationSnapshot":false
        },
        "identity": {
            "nativeThreadIds":"strong", "nativeTurnIds":"strong", "nativeItemIds":"none", "nativeRequestIds":"none"
        },
        "runtimePolicy":{"enforcement":if driver == ProviderDriver::Pi { "client-boundary" } else { "native" }}
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_and_question_flags_follow_the_driver_even_for_custom_instances() {
        use ProviderDriver::*;

        for (driver, patch, questions) in [
            (Codex, true, true),
            (Claude, false, true),
            (Pi, false, true),
            (OpenCode, false, true),
            (Antigravity, false, true),
            (Acp, false, false),
        ] {
            let flags = capabilities(driver, "custom-instance");
            let approvals = &flags["approvals"];
            assert_eq!(approvals["supportsCommandApproval"], true, "{driver:?}");
            assert_eq!(approvals["supportsFileChangeApproval"], true, "{driver:?}");
            assert_eq!(approvals["supportsApplyPatchApproval"], patch, "{driver:?}");
            assert_eq!(
                flags["planning"]["supportsStructuredQuestions"], questions,
                "{driver:?}"
            );
        }
    }
}
