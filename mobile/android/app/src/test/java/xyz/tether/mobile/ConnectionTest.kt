package xyz.tether.mobile

import java.io.IOException
import java.net.InetAddress
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ConnectionTest {
    private val event = AppFrame.Event(1, "ignored", JsonObject(emptyMap()))

    @Test fun trafficKeepsLinkAliveWithoutInventingLatency() = runTest {
        val pulse = LinkPulse { currentTime }
        val pong = pulse.probe { pulse.inbound(RelayFrame.Pong(it.ts - 1, 0)) }
        repeat(6) {
            advanceTimeBy(15_000)
            pulse.inbound(RelayFrame.Forward(event))
            assertFalse(pulse.idle())
        }
        advanceTimeBy(45_000)
        assertFalse(pulse.idle())
        assertFalse(pong.isCompleted)
        advanceTimeBy(1)
        assertTrue(pulse.idle())
    }

    @Test fun synchronousProbePongAndLatePongUseOnlyTheMatchingProbe() = runTest {
        val pulse = LinkPulse { currentTime }
        var prior = 0L
        val first = pulse.probe { prior = it.ts }
        val current = pulse.probe { ping ->
            pulse.inbound(RelayFrame.Pong(ping.ts - 1, 0))
            pulse.inbound(RelayFrame.Pong(ping.ts, 0))
        }
        assertTrue(current.isCompleted)
        assertEquals(0L, current.await())
        pulse.inbound(RelayFrame.Pong(prior, 0))
        assertFalse(first.isCompleted)
        assertEquals(0L, currentTime)
    }

    @Test fun continuousPingsCannotExtendAuthenticationDeadline() = runTest {
        val pulse = LinkPulse { currentTime }
        val failure = async { runCatching { authDeadline() }.exceptionOrNull() }
        repeat(12) {
            pulse.inbound(RelayFrame.Ping(currentTime))
            advanceTimeBy(1_000)
        }
        assertEquals(ConnReason.AUTH_TIMEOUT, (failure.await() as LinkFailure).reason)
        assertEquals(12_000L, currentTime)
        assertFalse(pulse.idle())
    }

    @Test fun queueEnforcesBothLimitsAndRecoversCapacityInOrder() = runTest {
        val q = InboundQueue()
        val frame = RelayFrame.Forward(event)
        repeat(128) { assertTrue(q.offer(frame, 10)) }
        assertFalse(q.offer(frame, 10))
        repeat(128) { assertSame(frame, q.receive()) }
        val big = 8L * 1024 * 1024
        assertTrue(q.offer(frame, big))
        assertTrue(q.offer(frame, big))
        assertFalse(q.offer(frame, 1))
        q.receive()
        assertTrue(q.offer(frame, big))
    }

    @Test fun duplicatesAndGapsCannotAdvanceReducer() {
        val state = SessionState(latestSeq = 3)
        for (seq in listOf(0L, 2L, 3L, 5L)) {
            val frame = event.copy(seq = seq)
            assertSame(state, SessionReducer.apply(state, frame))
            assertEquals(seq == 5L, frame.hasGapAfter(3))
        }
        assertEquals(4L, SessionReducer.apply(state, event.copy(seq = 4)).latestSeq)
    }

    @Test fun invalidationAndGapShareOneSnapshotBeforeNextOrderedEvent() = runTest {
        val requests = LinkRequests()
        val frames = Channel<RelayFrame>(2)
        var state = SessionState(latestSeq = 3, streamId = "feed")
        val invalidated = event.copy(seq = 0, event = "mobile.snapshot_invalidated")
        assertTrue(invalidated.isSnapshotInvalidated)
        assertFalse(invalidated.copy(seq = 4).isSnapshotInvalidated)
        assertSame(state, SessionReducer.apply(state, invalidated))
        val calls = mutableListOf<String>()
        lateinit var request: String
        for (signal in listOf(invalidated, invalidated, event.copy(seq = 6))) {
            requests.snapshotSync.refresh(this, signal, {}, { method, id ->
                calls.add(method)
                request = id
                requests.register(id).await()
            }, { state }) { state = it }
        }
        runCurrent()
        assertEquals(listOf("mobile.get_snapshot"), calls)
        val result = WireJson.parseToJsonElement("""{"latest_seq":6,"stream_id":"feed","session_total":23}""")
        frames.send(RelayFrame.Forward(AppFrame.RpcResponse(request, true, result)))
        val next = RelayFrame.Forward(event.copy(seq = 7))
        frames.send(next)
        assertSame(next, requests.nextFrame(frames) { it })
        assertEquals(23, state.sessionTotal)
        assertEquals(6L, state.latestSeq)
        assertEquals(1L, state.snapshotGeneration)
        assertFalse(requests.snapshotSync.pending)
    }

    @Test fun rotatedStreamReplacesSnapshotAtomicallyAfterInFlightInvalidation() = runTest {
        val requests = LinkRequests()
        val frames = Channel<RelayFrame>(2)
        val initial = SessionState(latestSeq = 8, streamId = "old", snapshotInvalidated = true)
        var state = initial
        val ids = mutableListOf<String>()
        fun invalidate() {
            requests.snapshotSync.refresh(this, event.copy(seq = 0, event = "mobile.snapshot_invalidated"), {},
                { _, id ->
                    ids.add(id)
                    requests.register(id).await()
                }, { state }) { state = it }
        }
        invalidate()
        runCurrent()
        invalidate()
        invalidate()
        val stale = WireJson.parseToJsonElement("""{"latest_seq":8,"stream_id":"old","session_total":1}""")
        frames.send(RelayFrame.Forward(AppFrame.RpcResponse(ids.single(), true, stale)))
        val next = async { requests.nextFrame(frames) { it } }
        runCurrent()
        assertSame(initial, state)
        assertEquals(2, ids.distinct().size)
        val rotated = WireJson.parseToJsonElement("""{"latest_seq":8,"stream_id":"new","session_total":12}""")
        frames.send(RelayFrame.Forward(AppFrame.RpcResponse(ids.last(), true, rotated)))
        val ordered = RelayFrame.Forward(event.copy(seq = 9))
        frames.send(ordered)
        assertSame(ordered, next.await())
        assertEquals("new", state.streamId)
        assertEquals(8L, state.latestSeq)
        assertEquals(12, state.sessionTotal)
        assertEquals(1L, state.snapshotGeneration)
        assertFalse(state.snapshotInvalidated)
        assertFalse(requests.snapshotSync.pending)
    }

    @Test fun unavailableReleasesReaderAndRetriesWithoutDisconnecting() = runTest {
        val requests = LinkRequests()
        val frames = Channel<RelayFrame>(2)
        val initial = SessionState(latestSeq = 4, streamId = "feed", sessionTotal = 2)
        var state = initial
        val ids = mutableListOf<String>()
        val traces = mutableListOf<ConnReason>()
        requests.snapshotSync.refresh(this, event.copy(seq = 0, event = "mobile.snapshot_invalidated"),
            { traces.add(it) }, { _, id ->
                ids.add(id)
                requests.register(id).await()
            }, { state }) { state = it }
        runCurrent()
        val error = RpcError("unavailable", "稍后重试")
        frames.send(RelayFrame.Forward(AppFrame.RpcResponse(ids.single(), false, error = error)))
        val status = RelayFrame.HostStatus("mac-test", true)
        frames.send(status)
        assertSame(status, requests.nextFrame(frames) { it })
        assertEquals(0L, currentTime)
        assertSame(initial, state)
        assertTrue(ConnReason.SNAPSHOT_UNAVAILABLE in traces)
        advanceTimeBy(1_500)
        assertEquals(1, ids.size)
        runCurrent()
        assertEquals(2, ids.distinct().size)
        val result = WireJson.parseToJsonElement("""{"latest_seq":5,"stream_id":"feed","session_total":7}""")
        frames.send(RelayFrame.Forward(AppFrame.RpcResponse(ids.last(), true, result)))
        frames.send(status)
        assertSame(status, requests.nextFrame(frames) { it })
        assertEquals(7, state.sessionTotal)
        assertEquals(5L, state.latestSeq)
        assertFalse(requests.snapshotSync.pending)
    }

    @Test fun interruptedRefreshUsesAuthSnapshotEvenAtSameCursor() {
        val previous = SessionState(latestSeq = 3, streamId = "feed", snapshotInvalidated = true)
        val ok = AppFrame.Ok(HostInfo("mac-test", "Mac"), 3, Snapshot(
            workspaces = listOf(Workspace("w1", "测试", "/Users/example/test")),
        ), streamId = "feed")
        val restored = SessionReducer.authenticate(previous, ok, 3)
        assertEquals(ok.snapshot.workspaces, restored.workspaces)
        assertFalse(restored.snapshotInvalidated)
        assertEquals(1L, restored.snapshotGeneration)
    }

    @Test fun wifiGraceRequiresSameLinkSameGenerationAndStillOffline() = runTest {
        val original = Any()
        var active = original
        var generation = 4L
        var wifi = false
        fun checkLoss() = async { awaitWifiLoss(original, 4L, { active }, { generation }, { wifi }) }
        val changed = checkLoss()
        advanceTimeBy(2_499)
        active = Any()
        assertFalse(changed.await())
        active = original
        val recovered = checkLoss()
        advanceTimeBy(1_000)
        wifi = true
        assertFalse(recovered.await())
        wifi = false
        generation++
        assertFalse(checkLoss().await())
        generation = 4
        assertTrue(checkLoss().await())
    }

    @Test fun lanDialsInOrderWithOneRoundDeadlineAndStopsOnWrongPin() = runTest {
        val ips = listOf("2001:db8::1", "203.0.113.2", "192.168.1.2").map(InetAddress::getByName)
        val ordered = lanAddresses(ips + ips)
        assertEquals(ips.reversed(), ordered)
        val tried = mutableListOf<InetAddress>()
        val result = dialLan({ ordered }) {
            tried.add(it)
            if (it == ordered.first()) delay(3_000)
            it
        }
        assertEquals(ordered[1], result)
        assertEquals(ordered.take(2), tried)
        assertEquals(2_500L, currentTime)
        tried.clear()
        val pin = runCatching {
            dialLan({ ordered }) {
                tried.add(it)
                if (it == ordered.first()) throw RemoteCallException("lan_pin_mismatch", PIN_WARNING)
                it
            }
        }.exceptionOrNull()
        assertEquals("lan_pin_mismatch", (pin as RemoteCallException).code)
        assertEquals(1, tried.size)
        val start = currentTime
        val timeout = runCatching {
            dialLan({ ordered }) {
                if (it == ordered.first()) throw IOException()
                delay(3_000)
                it
            }
        }.exceptionOrNull()
        assertEquals(ConnReason.LAN_CONNECT_TIMEOUT, (timeout as LinkFailure).reason)
        assertEquals(4_500L, currentTime - start)
    }

    @Test fun onlyStableLanRearmsFastRetry() {
        val retry = LanRetry()
        assertTrue(retry.allow(1))
        assertFalse(retry.allow(29_999))
        assertTrue(retry.allow(30_000))
        assertFalse(retry.allow(1))
    }

    @Test fun inFlightConnectionIsReusedUnlessExplicitlyForced() {
        for (phase in listOf(ConnectionPhase.CONNECTING, ConnectionPhase.AUTHENTICATING, ConnectionPhase.RECONNECTING)) {
            val state = EndpointState(hostKey = "mac", phase = phase)
            assertTrue(state.reuse("mac", false))
            assertFalse(state.reuse("other", false))
            assertFalse(state.reuse("mac", true))
            assertEquals(if (phase == ConnectionPhase.RECONNECTING) "重连中" else "连接中", state.phaseLabel)
            assertEquals("重连中", state.copy(reconnecting = true).phaseLabel)
        }
        assertEquals("已连接", EndpointState(phase = ConnectionPhase.CONNECTED).phaseLabel)
    }
}
