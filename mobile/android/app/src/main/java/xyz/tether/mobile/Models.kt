@file:OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)

package xyz.tether.mobile

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNames
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonTransformingSerializer

@Serializable
data class SessionOrigin(
    val type: String = "local",
    @SerialName("bot_id") @JsonNames("brain_id") val botId: String? = null,
)

@Serializable
enum class SessionStatus {
    @SerialName("idle") Idle,
    @SerialName("running") Running,
    @SerialName("completed") Completed,
    @SerialName("failed") Failed,
    @SerialName("cancelled") Cancelled,
}

@Serializable
enum class PermissionMode {
    @SerialName("cli_default") CliDefault,
    @SerialName("read_only") ReadOnly,
    @SerialName("auto_execute") AutoExecute,
    @SerialName("full_access") FullAccess,
}

@Serializable
data class Session(
    val id: String,
    val title: String,
    @SerialName("workspace_id") val workspaceId: String,
    @SerialName("runner_id") val runnerId: String,
    val origin: SessionOrigin = SessionOrigin(),
    val status: SessionStatus = SessionStatus.Idle,
    @SerialName("has_bot_prompt") @JsonNames("has_brain_prompt") val hasBotPrompt: Boolean = false,
    @SerialName("external_session_id") val externalSessionId: String? = null,
    val model: String? = null,
    @SerialName("thinking_level") val thinkingLevel: String? = null,
    val unread: Boolean = false,
    @SerialName("created_at_ms") val createdAtMs: Long = 0,
    @SerialName("updated_at_ms") val updatedAtMs: Long = 0,
    @SerialName("last_attention_at_ms") val lastAttentionAtMs: Long? = null,
    val usage: SessionUsage? = null,
    @SerialName("permission_mode") val permissionMode: PermissionMode? = null,
)

@Serializable
data class Workspace(
    val id: String,
    val name: String,
    val path: String,
    @SerialName("access_mode") val accessMode: String? = null,
    @SerialName("default_runner") val defaultRunner: String? = null,
    @SerialName("group_id") val groupId: String? = null,
    @SerialName("sort_order") val sortOrder: Long = 0,
)

@Serializable
data class WorkspaceGroup(val id: String, val name: String, @SerialName("sort_order") val sortOrder: Long = 0)

@Serializable
data class ServiceTier(val id: String, val label: String)

@Serializable
data class RunnerBrand(
    @SerialName("icon_svg") val iconSvg: String? = null,
    @SerialName("accent_light") val accentLight: Long? = null,
    @SerialName("accent_dark") val accentDark: Long? = null,
)

@Serializable
data class RunnerInfo(
    val id: String,
    @SerialName("display_name") val displayName: String,
    val available: Boolean,
    @SerialName("service_tiers") val serviceTiers: List<ServiceTier> = emptyList(),
    @SerialName("model_service_tiers") val modelServiceTiers: Map<String,List<ServiceTier>> = emptyMap(),
    @SerialName("binary_path") val binaryPath: String? = null,
    @SerialName("detected_models") val detectedModels: List<String> = emptyList(),
    @SerialName("default_model") val defaultModel: String? = null,
    @SerialName("default_thinking_level") val defaultThinkingLevel: String? = null,
    @SerialName("thinking_levels") val thinkingLevels: List<String> = emptyList(),
    @SerialName("model_thinking_levels") val modelThinkingLevels: Map<String, List<String>> = emptyMap(),
    @SerialName("supports_images") val supportsImages: Boolean = false,
    @SerialName("supports_steer") val supportsSteer: Boolean = false,
    val brand: RunnerBrand? = null,
) {
    fun thinkingLevelsFor(model: String?): List<String> = modelThinkingLevels[model ?: defaultModel] ?: thinkingLevels
}

@Serializable
data class ContextUsage(
    @SerialName("used_tokens") val usedTokens: Long,
    @SerialName("window_tokens") val windowTokens: Long? = null,
)

@Serializable
data class TokenBreakdown(
    @SerialName("input_tokens") val inputTokens: Long? = null,
    @SerialName("cached_input_tokens") val cachedInputTokens: Long? = null,
    @SerialName("cache_write_tokens") val cacheWriteTokens: Long? = null,
    @SerialName("output_tokens") val outputTokens: Long? = null,
    @SerialName("reasoning_tokens") val reasoningTokens: Long? = null,
    @SerialName("total_tokens") val totalTokens: Long? = null,
)

@Serializable
data class SessionUsage(
    val model: String? = null,
    val context: ContextUsage? = null,
    @SerialName("last_turn") val lastTurn: TokenBreakdown? = null,
    @SerialName("session_total") val sessionTotal: TokenBreakdown? = null,
    @SerialName("updated_at_ms") val updatedAtMs: Long = 0,
)

@Serializable
enum class AccountState {
    @SerialName("ok") Ok,
    @SerialName("signed_out") SignedOut,
    @SerialName("unsupported") Unsupported,
    @SerialName("error") Error,
    @SerialName("unknown") Unknown,
}

@Serializable
data class AccountPlan(val id: String, val label: String)

@Serializable
data class AccountLimit(
    val id: String,
    val label: String,
    @SerialName("used_percent") val usedPercent: Double? = null,
    val used: Double? = null,
    val limit: Double? = null,
    val unit: String? = null,
    @SerialName("window_minutes") val windowMinutes: Long? = null,
    @SerialName("resets_at_ms") val resetsAtMs: Long? = null,
    val reached: Boolean = false,
)

@Serializable
data class RunnerAccountInfo(
    @SerialName("runner_id") val runnerId: String,
    val state: AccountState = AccountState.Unknown,
    val plan: AccountPlan? = null,
    val limits: List<AccountLimit> = emptyList(),
    @SerialName("updated_at_ms") val updatedAtMs: Long? = null,
    val message: String? = null,
)

@Serializable
enum class BotConnectionState {
    @SerialName("disconnected") Disconnected,
    @SerialName("local_ready") LocalReady,
    @SerialName("connected") Connected,
    @SerialName("error") Error,
}

@Serializable
data class BotDescriptor(val id: String, @SerialName("display_name") val displayName: String)

@Serializable
data class BotStatus(
    @SerialName("bot_id") @JsonNames("brain_id") val botId: String,
    @SerialName("display_name") val displayName: String,
    val state: BotConnectionState = BotConnectionState.Disconnected,
    val detail: String? = null,
)

@Serializable
data class BotList(
    @JsonNames("brains") val bots: List<BotDescriptor> = emptyList(),
    val statuses: List<BotStatus> = emptyList(),
)

@Serializable
data class ApprovalOption(val id: String, val label: String, val allow: Boolean)

@Serializable
data class PendingApproval(
    @SerialName("approval_id") val approvalId: String,
    @SerialName("session_id") val sessionId: String,
    @SerialName("request_id") val requestId: String,
    val title: String,
    val detail: String? = null,
    val options: List<ApprovalOption> = emptyList(),
)

@Serializable
data class UserQuestionOption(val value: String, val label: String, val description: String? = null)

@Serializable
data class UserQuestion(
    val id: String,
    val header: String? = null,
    val prompt: String,
    val options: List<UserQuestionOption> = emptyList(),
    @SerialName("multi_select") val multiSelect: Boolean = false,
    @SerialName("allow_custom") val allowCustom: Boolean = false,
    val secret: Boolean = false,
)

@Serializable
data class PendingUserQuestion(
    @SerialName("question_id") val questionId: String,
    @SerialName("session_id") val sessionId: String,
    @SerialName("request_id") val requestId: String,
    val message: String? = null,
    val questions: List<UserQuestion>,
)

@Serializable
data class UserQuestionAnswer(
    val id: String,
    val selected: List<String> = emptyList(),
    @SerialName("custom_text") val customText: String? = null,
)

@Serializable
data class ImageAttachment(val path: String, @SerialName("mime_type") val mimeType: String, val name: String? = null)

@Serializable
data class SessionEvent(
    val id: String,
    @SerialName("session_id") val sessionId: String,
    @SerialName("request_id") val requestId: String? = null,
    @SerialName("timestamp_ms") val timestampMs: Long,
    val kind: SessionEventKind,
)

@Serializable
sealed interface SessionEventKind {
    @Serializable
    @SerialName("prompt")
    data class Prompt(val sender: String, val text: String, val images: List<ImageAttachment> = emptyList()) : SessionEventKind

    @Serializable
    @SerialName("thought_delta")
    data class ThoughtDelta(val text: String) : SessionEventKind

    @Serializable
    @SerialName("assistant_delta")
    data class AssistantDelta(val text: String) : SessionEventKind

    @Serializable
    @SerialName("tool_call")
    data class ToolCall(@SerialName("tool_name") val toolName: String, val summary: String, val ok: Boolean? = null) : SessionEventKind

    @Serializable
    @SerialName("completed")
    data class Completed(val summary: String, @SerialName("changed_files") val changedFiles: List<String> = emptyList()) : SessionEventKind

    @Serializable
    @SerialName("failed")
    data class Failed(val message: String) : SessionEventKind

    @Serializable
    @SerialName("cancelled")
    data object Cancelled : SessionEventKind
}

@Serializable
data class Snapshot(
    val plugins: List<PluginSummary> = emptyList(),
    val workspaces: List<Workspace> = emptyList(),
    @SerialName("workspace_groups") val workspaceGroups: List<WorkspaceGroup> = emptyList(),
    val sessions: List<Session> = emptyList(),
    @SerialName("session_total") val sessionTotal: Int? = null,
    @SerialName("list_revision") val listRevision: Long = 0,
    @SerialName("workspace_session_totals") val workspaceSessionTotals: Map<String, Int> = emptyMap(),
    @SerialName("workspace_activity") val workspaceActivity: Map<String, WorkspaceActivity> = emptyMap(),
    val runners: List<RunnerInfo> = emptyList(),
    val accounts: List<RunnerAccountInfo> = emptyList(),
    @JsonNames("brains") val bots: List<BotDescriptor> = emptyList(),
    @SerialName("bot_statuses") @JsonNames("brain_statuses") val botStatuses: List<BotStatus> = emptyList(),
    @SerialName("pending_approvals")
    @Serializable(with = PendingApprovalsSerializer::class)
    val pendingApprovals: List<PendingApproval> = emptyList(),
    @SerialName("pending_questions")
    @Serializable(with = PendingQuestionsSerializer::class)
    val pendingQuestions: List<PendingUserQuestion> = emptyList(),
    val usages: Map<String, SessionUsage> = emptyMap(),
    @SerialName("permission_mode") val permissionMode: PermissionMode = PermissionMode.CliDefault,
)

@Serializable
data class WorkspaceActivity(
    val pending: Int = 0,
    val running: Int = 0,
    @SerialName("latest_updated_at_ms") val latestUpdatedAtMs: Long = 0,
)

@Serializable
data class SessionPage(
    val sessions: List<Session>,
    val total: Int,
    val offset: Int,
    @SerialName("next_offset") val nextOffset: Int,
    @SerialName("has_more") val hasMore: Boolean,
    val revision: Long = 0,
)

object PendingApprovalsSerializer : JsonTransformingSerializer<List<PendingApproval>>(
    ListSerializer(PendingApproval.serializer()),
) {
    override fun transformDeserialize(element: JsonElement): JsonElement =
        if (element is JsonObject) JsonArray(element.values.toList()) else element
}

object PendingQuestionsSerializer : JsonTransformingSerializer<List<PendingUserQuestion>>(
    ListSerializer(PendingUserQuestion.serializer()),
) {
    override fun transformDeserialize(element: JsonElement): JsonElement =
        if (element is JsonObject) JsonArray(element.values.toList()) else element
}

sealed interface EventPayload {
    data object Ignored : EventPayload
}

@Serializable
internal data class SessionUpdated(val session: Session) : EventPayload

@Serializable
internal data class MobileSummaryUpdated(
    @SerialName("session_total") val sessionTotal: Int,
    @SerialName("list_revision") val listRevision: Long,
    @SerialName("workspace_session_totals") val workspaceSessionTotals: Map<String, Int>,
    @SerialName("workspace_activity") val workspaceActivity: Map<String, WorkspaceActivity>,
) : EventPayload

@Serializable
internal data class SessionDeleted(@SerialName("session_id") val sessionId: String) : EventPayload

@Serializable
data class SessionEventAppended(val event: SessionEvent) : EventPayload

@Serializable
internal data class UsageUpdated(@SerialName("session_id") val sessionId: String, val usage: SessionUsage) : EventPayload

@Serializable
internal data class AccountUpdated(val account: RunnerAccountInfo) : EventPayload

@Serializable
internal data class RunnersUpdated(val runners: List<RunnerInfo>) : EventPayload

@Serializable
internal data class WorkspaceChanged(
    val workspaces: List<Workspace>,
    @SerialName("workspace_groups") val workspaceGroups: List<WorkspaceGroup> = emptyList(),
) : EventPayload

@Serializable
data class PermissionModeUpdated(val mode: PermissionMode = PermissionMode.CliDefault) : EventPayload

@Serializable
data class ApprovalUpdated(@SerialName("session_id") val sessionId: String, val approval: PendingApproval? = null) : EventPayload

@Serializable
data class QuestionUpdated(@SerialName("session_id") val sessionId: String, val question: PendingUserQuestion? = null) : EventPayload

@Serializable
internal data class BotStatusChanged(val status: BotStatus) : EventPayload
