package xyz.tether.mobile

import androidx.compose.ui.unit.dp
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class LanRoutingTest {
    private val info = HostInfo("mac-test", "Mac")
    private val slot = PluginSlot("tools", "right_panel")
    private val tools = PluginSummary("tools", enabled = true, state = "running", slots = listOf("right_panel"))
    private val relay = EndpointState(
        authentication = 12, phase = ConnectionPhase.CONNECTED, hostKey = info.hostId, hostInfo = info,
        route = RouteState.RELAY_ACTIVE,
        sessionState = SessionState(
            latestSeq = 9, streamId = "feed", snapshotGeneration = 5,
            timeline = TimelineWindow("session"),
            workspacePages = mapOf(SessionPageKey("ws", SessionFilter.All) to LoadedSessions(listOf("session"), 1, 1, false)),
            plugins = listOf(tools),
            pluginViews = mapOf(slot to JsonObject(emptyMap())),
            pendingSurfaces = listOf(PluginEvent("tools", kind = "dialog")),
        ),
    )

    private fun event(seq: Long) = AppFrame.Event(seq, "ignored", JsonObject(emptyMap()))
    private fun auth(latest: Long, vararg replay: Long) =
        AppFrame.Ok(info, latest, Snapshot(), replay.map(::event), "feed")

    @Test fun lanLossFallsBackImmediatelyButRevocationStopsBothRoutes() {
        val pinned = SavedHost("wss://relay", info.hostId, null, "device", info, lanCertFingerprint = "ab".repeat(32))
        assertEquals(Recovery.FALLBACK, recoveryAfter(null, true, pinned, false))
        assertEquals(Recovery.FALLBACK, recoveryAfter("lan_pin_mismatch", true, pinned, true))
        assertEquals(Recovery.STOP, recoveryAfter("invalid_device_token", true, pinned, true))
        assertEquals(Recovery.STOP, recoveryAfter("invalid_device_token", false, pinned, true))
        assertEquals(Recovery.STOP, recoveryAfter("relay_access_denied", false, pinned, true))
        assertEquals(Recovery.RETRY, recoveryAfter(null, false, pinned, true))
        assertEquals(Recovery.RETRY, recoveryAfter(null, true, pinned.copy(relay = null), true))
        assertEquals(Recovery.STOP, recoveryAfter(null, true, pinned.copy(relay = null), false))
    }

    @Test fun cellularAndUnpinnedUseRelayAndCandidateTriggersAreConflated() = runTest {
        val old = SavedHost("wss://relay", info.hostId, null, "device", info)
        val pinned = old.copy(lanCertFingerprint = "ab".repeat(32))
        assertFalse(canProbeLan(old, true))
        assertFalse(canProbeLan(pinned, false))
        assertTrue(canProbeLan(pinned, true))
        val probes = LanProbes()
        val waiting = async { probes.awaitTrigger(false) }
        advanceTimeBy(600_000)
        assertFalse(waiting.isCompleted)
        probes.signal(ProbeTrigger.NETWORK, null, info.hostId)
        assertEquals(ProbeTrigger.NETWORK, waiting.await())
        probes.signal(ProbeTrigger.SERVICE, info.hostId, info.hostId)
        probes.signal(ProbeTrigger.SERVICE, info.hostId, info.hostId)
        assertEquals(ProbeTrigger.SERVICE, probes.awaitTrigger(true))
        probes.signal(ProbeTrigger.SERVICE, "another", info.hostId)
        for (expected in listOf(15_000L, 30_000L, 60_000L, 120_000L, 240_000L, 300_000L, 300_000L)) {
            val start = currentTime
            assertEquals(ProbeTrigger.TIMER, probes.awaitTrigger(true))
            assertEquals(expected, currentTime - start)
        }
        probes.signal(ProbeTrigger.FOREGROUND, null, info.hostId)
        assertEquals(ProbeTrigger.FOREGROUND, probes.awaitTrigger(true))
        val start = currentTime
        probes.awaitTrigger(true)
        assertEquals(15_000L, currentTime - start)
    }

    @Test fun continuousPromotionPreservesTimelineAndPagesButRemountsAndDropsOldForms() = runTest {
        val mounts = PluginMounts()
        val windows = PluginWindows()
        windows.show(slot)
        val layout = windows.layout(1280.dp, listOf(tools), true)
        val dialogs = PluginDialogs()
        dialogs.bind(relay).add(PluginForm(JsonObject(mapOf("dialog" to JsonObject(emptyMap())))))
        mounts.reconcile(relay, layout)
        assertTrue(mounts.reconcile(relay, layout).mount.isEmpty())
        val promoted = LanCatchUp("feed", 8, auth(10, 9, 10)).awaitPromotion({ relay }) {
            error("完整重放不应等待")
        }!!
        assertEquals(ConnectionPhase.CONNECTED, promoted.phase)
        assertEquals(13L, promoted.authentication)
        assertEquals(LAN_TRANSPORT, promoted.hostInfo?.transport)
        assertEquals(10L, promoted.sessionState.latestSeq)
        assertEquals(5L, promoted.sessionState.snapshotGeneration)
        assertSame(relay.sessionState.timeline, promoted.sessionState.timeline)
        assertEquals(relay.sessionState.workspacePages, promoted.sessionState.workspacePages)
        assertTrue(promoted.sessionState.pluginViews.isEmpty())
        assertTrue(promoted.sessionState.pendingSurfaces.isEmpty())
        assertTrue(dialogs.bind(promoted).isEmpty())
        assertEquals(setOf(slot), mounts.reconcile(promoted, layout).mount)
    }

    @Test fun laggingCandidateMustCatchMovingRelayWithinTwoSeconds() = runTest {
        var active = relay
        val frames = ArrayDeque(listOf(event(8), AppFrame.Event(0, "plugins.surface_event", JsonObject(emptyMap())), event(9), event(10)))
        val promoted = LanCatchUp("feed", 7, auth(7)).awaitPromotion({ active }) {
            delay(400)
            active = relay.copy(sessionState = relay.sessionState.copy(latestSeq = 10))
            frames.removeFirst()
        }
        assertEquals(10L, promoted?.sessionState?.latestSeq)
        assertEquals(1600L, currentTime)
        assertNull(LanCatchUp("feed", 9, auth(8)).awaitPromotion({ active }) { awaitCancellation() })
        assertEquals(3600L, currentTime)
        assertEquals(12L, active.authentication)
    }

    @Test fun changedFeedOrMissingReplayNeverInstallsCandidateSnapshot() = runTest {
        assertThrows(IllegalArgumentException::class.java) { LanCatchUp("feed", 7, auth(9, 8)) }
        assertThrows(IllegalArgumentException::class.java) { LanCatchUp("feed", 7, auth(9, 9)) }
        assertThrows(IllegalArgumentException::class.java) { LanCatchUp("different", 9, auth(9)) }
        assertThrows(IllegalArgumentException::class.java) { LanCatchUp(null, 9, auth(9).copy(streamId = null)) }
        val gap = runCatching { LanCatchUp("feed", 7, auth(7)).awaitPromotion({ relay }) { event(9) } }
        assertTrue(gap.exceptionOrNull() is IllegalArgumentException)
        assertEquals("feed", relay.sessionState.streamId)
        assertEquals(5L, relay.sessionState.snapshotGeneration)
    }

    @Test fun nsdFailureReleasesBeforeRetryAndStaleCallbackCannotCloseNewRegistration() = runTest {
        val callbacks = mutableListOf<() -> Unit>()
        val closed = mutableListOf<Int>()
        val registration = launch {
            maintainNsd { failure ->
                callbacks.add(failure)
                val attempt = callbacks.size
                AutoCloseable { closed.add(attempt) }
            }
        }
        runCurrent()
        callbacks.single().invoke()
        runCurrent()
        assertEquals(listOf(1), closed)
        advanceTimeBy(4_999)
        assertEquals(1, callbacks.size)
        advanceTimeBy(1)
        runCurrent()
        assertEquals(2, callbacks.size)
        callbacks.first().invoke()
        advanceTimeBy(10_000)
        assertEquals(listOf(1), closed)
        registration.cancelAndJoin()
        assertEquals(listOf(1, 2), closed)
    }

    @Test fun synchronousNsdFailureCannotLeaveWaiterOrRestartAfterBackgrounding() = runTest {
        var starts = 0
        var releases = 0
        val job = launch {
            maintainNsd { failed ->
                starts++
                failed()
                AutoCloseable { releases++ }
            }
        }
        advanceTimeBy(5_001)
        assertEquals(2, starts)
        assertEquals(starts, releases)
        job.cancelAndJoin()
        advanceTimeBy(10_000)
        assertEquals(2, starts)
    }

    @Test fun responseAlreadyHandedToSuspendedReaderSurvivesPromotion() = runTest {
        val old = LinkRequests()
        val active = LinkRequests()
        val priorWrite = old.register("id")
        val secondWrite = old.register("second")
        val newRead = active.register("id")
        val frames = Channel<RelayFrame>(Channel.RENDEZVOUS)
        val dispatched = mutableListOf<RelayFrame>()
        val reader = async {
            while (true) dispatched.add(old.nextFrame(frames) { it } ?: break)
        }
        runCurrent()
        // 零缓冲通道发送成功证明响应已交给旧读协程，测试调度器尚未恢复它。
        val reply = AppFrame.RpcResponse("id", true, JsonPrimitive("old"))
        assertTrue(frames.trySend(RelayFrame.Forward(reply)).isSuccess)
        assertFalse(priorWrite.isCompleted)
        old.beginDrain()
        val guard = async {
            old.awaitDrain()
            frames.cancel()
        }
        runCurrent()
        assertEquals(JsonPrimitive("old"), priorWrite.await())
        assertFalse(guard.isCompleted)
        assertThrows(IllegalStateException::class.java) { old.register("late") }
        frames.send(RelayFrame.Forward(event(10)))
        frames.send(RelayFrame.Forward(AppFrame.Event(0, "plugins.surface_event", JsonObject(emptyMap()))))
        frames.send(RelayFrame.HostStatus(info.hostId, false))
        frames.send(RelayFrame.Forward(reply.copy(id = "second")))
        guard.await()
        reader.await()
        assertTrue(dispatched.isEmpty())
        assertEquals(JsonPrimitive("old"), secondWrite.await())
        assertFalse(newRead.isCompleted)
        active.complete(AppFrame.RpcResponse("id", true, JsonPrimitive("new")))
        assertEquals(JsonPrimitive("new"), newRead.await())
        assertEquals(0L, currentTime)
    }

    @Test fun drainingStopsOnCloseOrDeadlineWithoutPropagatingOldTransportFailure() = runTest {
        val old = LinkRequests()
        val pending = old.register("lost")
        val frames = Channel<RelayFrame>()
        old.beginDrain()
        frames.close(java.io.IOException("中继已断开"))
        assertNull(old.nextFrame(frames) { it })
        old.awaitDrain()
        assertTrue(pending.isCancelled)
        assertEquals(0L, currentTime)

        val stalled = LinkRequests()
        val expired = stalled.register("lost")
        stalled.beginDrain()
        stalled.awaitDrain()
        assertEquals(45_000L, currentTime)
        stalled.fail("closed")
        assertTrue(expired.isCancelled)
    }
}
