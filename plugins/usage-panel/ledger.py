"""仅依据 Tether 会话累计值和额度快照记账。"""

import sqlite3
import time
from collections import defaultdict
from functools import wraps
from pathlib import Path


DAY = 86_400_000
FIELDS = ("input", "cached_input", "cache_write", "output", "reasoning", "total")
TOKENS = ", ".join(f"{field}_tokens" for field in FIELDS)
MARKS = ", ".join(f"last_{field}" for field in FIELDS)
DIMENSIONS = "workspace_id, runner_id, model, origin_type, bot_id, has_bot_prompt"
DETAIL = f"session_id, {DIMENSIONS}, {TOKENS}"
SCHEMA = f"""
CREATE TABLE IF NOT EXISTS ledger_meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS session_watermarks(
    session_id TEXT PRIMARY KEY, title TEXT, workspace_name TEXT,
    workspace_id TEXT, runner_id TEXT, model TEXT, origin_type TEXT, bot_id TEXT,
    has_bot_prompt INTEGER NOT NULL DEFAULT 0,
    {', '.join(f'last_{f} INTEGER' for f in FIELDS)},
    cached_synced INTEGER NOT NULL DEFAULT 1,
    last_usage_updated_at_ms INTEGER, last_seen_at_ms INTEGER, deleted INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS session_baselines(
    session_id TEXT PRIMARY KEY, recorded_at_ms INTEGER NOT NULL, usage_updated_at_ms INTEGER,
    workspace_id TEXT, runner_id TEXT, model TEXT, origin_type TEXT, bot_id TEXT,
    has_bot_prompt INTEGER NOT NULL DEFAULT 0,
    {', '.join(f'{f}_tokens INTEGER' for f in FIELDS)},
    cache_rate_valid INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS usage_deltas(
    id INTEGER PRIMARY KEY AUTOINCREMENT, timestamp_ms INTEGER NOT NULL, day_key TEXT NOT NULL,
    entry_kind TEXT NOT NULL, span_start_ms INTEGER, session_id TEXT NOT NULL,
    workspace_id TEXT, runner_id TEXT, model TEXT, origin_type TEXT, bot_id TEXT,
    has_bot_prompt INTEGER NOT NULL DEFAULT 0,
    {', '.join(f'{f}_tokens INTEGER' for f in FIELDS)},
    cache_rate_valid INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS delta_time ON usage_deltas(timestamp_ms);
CREATE INDEX IF NOT EXISTS delta_day ON usage_deltas(day_key);
CREATE INDEX IF NOT EXISTS delta_session ON usage_deltas(session_id, timestamp_ms);
CREATE TABLE IF NOT EXISTS account_snapshots(
    id INTEGER PRIMARY KEY AUTOINCREMENT, timestamp_ms INTEGER NOT NULL,
    runner_id TEXT NOT NULL, state TEXT NOT NULL, plan_id TEXT, plan_label TEXT,
    limit_id TEXT NOT NULL, limit_label TEXT, window_minutes INTEGER,
    remaining_percent REAL, resets_at_ms INTEGER, reached INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS account_window ON account_snapshots(runner_id, limit_id, timestamp_ms);
"""


def now_ms():
    return int(time.time() * 1000)


def normalized_input_tokens(breakdown):
    input_tokens = breakdown.get("input_tokens")
    if input_tokens is None:
        return None
    cached = breakdown.get("cached_input_tokens")
    if cached is None or cached <= 0:
        return input_tokens
    cache_write = breakdown.get("cache_write_tokens") or 0
    if cached > input_tokens:
        return input_tokens + cached + cache_write
    output = breakdown.get("output_tokens")
    total = breakdown.get("total_tokens")
    if (
        output is not None
        and total is not None
        and input_tokens + output != total
        and input_tokens + cached + cache_write + output == total
    ):
        return input_tokens + cached + cache_write
    return input_tokens


def remaining_percent(limit):
    if limit.get("reached"):
        return 0.0
    used = limit.get("used_percent")
    if used is None and limit.get("used") is not None and (limit.get("limit") or 0) > 0:
        used = limit["used"] * 100 / limit["limit"]
    return max(0.0, min(100.0, 100.0 - used)) if used is not None else None


def storage_operation(method):
    """读写遇到磁盘异常时，用宿主当前快照重建内存基线，避免把累计值当新增。"""
    @wraps(method)
    def run(self, *args, **kwargs):
        try:
            return method(self, *args, **kwargs)
        except (sqlite3.Error, OSError):
            self._fallback()
            return method(self, *args, **kwargs)
    return run


class Ledger:
    def __init__(self, data_dir, sessions, accounts, workspaces):
        self.sessions = sessions
        self.accounts = accounts
        self.workspaces = workspaces
        self.degraded_reason = None
        self.db = None
        try:
            if data_dir:
                Path(data_dir).mkdir(parents=True, exist_ok=True)
                self._open(Path(data_dir) / "usage_ledger.sqlite3")
            else:
                self.degraded_reason = "未提供数据目录，仅在本次运行中追踪"
                self._open(":memory:")
        except (sqlite3.Error, OSError):
            self._fallback()

    def _fallback(self):
        if self.db is not None:
            self.db.close()
        self.degraded_reason = "账本读写失败，已切换为本次运行的内存记录"
        self._open(":memory:")

    def _open(self, path):
        self.db = sqlite3.connect(path, isolation_level=None)
        self.db.row_factory = sqlite3.Row
        self.db.executescript("PRAGMA busy_timeout=3000; PRAGMA journal_mode=WAL;" + SCHEMA)
        now = now_ms()
        with self.db:
            self.db.execute("BEGIN IMMEDIATE")
            replay = False
            for table, column in (
                ("session_watermarks", "cached_synced"),
                ("usage_deltas", "cache_rate_valid"),
            ):
                columns = {row[1] for row in self.db.execute(f"PRAGMA table_info({table})")}
                if column not in columns:
                    self.db.execute(f"ALTER TABLE {table} ADD COLUMN {column} INTEGER NOT NULL DEFAULT 1")
                    replay = True
            if replay:
                self._replay_cache_alignment()
            self.db.execute("INSERT OR IGNORE INTO ledger_meta VALUES('tracking_started_at_ms', ?)", (now,))
            self.tracking_started_at_ms = int(self.db.execute(
                "SELECT value FROM ledger_meta WHERE key='tracking_started_at_ms'").fetchone()[0])
            missing = [row[0] for row in self.db.execute(
                "SELECT session_id FROM session_watermarks WHERE deleted=0") if row[0] not in self.sessions]
            self.db.executemany("UPDATE session_watermarks SET title=NULL, deleted=1 WHERE session_id=?",
                                [(sid,) for sid in missing])
            for session in self.sessions.values():
                self._record(session, session.get("usage") or {}, "offline_catchup", now)
            self.db.execute("DELETE FROM account_snapshots WHERE timestamp_ms < ?", (now - 90 * DAY,))
            for account in self.accounts.values():
                self._snapshot(account, now)

    def _replay_cache_alignment(self):
        """在启动对账前恢复旧流水的采样边界。一次完整采样只能结束此前的错位。"""
        sessions = self.db.execute("""
            SELECT w.session_id, w.last_input, w.last_cached_input,
                   b.session_id IS NOT NULL, b.input_tokens, b.cached_input_tokens
            FROM session_watermarks w LEFT JOIN session_baselines b USING(session_id)
        """)
        for sid, last_input, last_cached, has_history, initial, cached in sessions:
            synced = (initial is None and cached is None) or (
                initial is not None and cached is not None and 0 <= cached <= initial
            )
            for row_id, inputs, hits in self.db.execute("""
                SELECT id, input_tokens, cached_input_tokens FROM usage_deltas
                WHERE session_id=? ORDER BY timestamp_ms, id
            """, (sid,)):
                has_history = True
                valid = False
                if inputs is not None and hits is not None:
                    valid = synced and 0 <= hits <= inputs
                    synced = True
                elif (inputs or 0) > 0 or (hits or 0) > 0:
                    synced = False
                self.db.execute("UPDATE usage_deltas SET cache_rate_valid=? WHERE id=?", (int(valid), row_id))
            synced = has_history and synced and (last_input is None) == (last_cached is None)
            self.db.execute("UPDATE session_watermarks SET cached_synced=? WHERE session_id=?", (int(synced), sid))

    @storage_operation
    def delete_session(self, sid):
        self.db.execute("UPDATE session_watermarks SET deleted=1, title=NULL WHERE session_id=?", (sid,))

    @storage_operation
    def record_session_usage(self, session, usage, source_kind="realtime"):
        with self.db:
            self.db.execute("BEGIN IMMEDIATE")
            self._record(session, usage, source_kind, now_ms())

    def _record(self, session, usage, kind, now):
        sid = session["id"]
        old = self.db.execute("SELECT * FROM session_watermarks WHERE session_id=?", (sid,)).fetchone()
        last = old["last_usage_updated_at_ms"] if old else None
        ts = usage.get("updated_at_ms")
        if ts is not None and last is not None and ts < last:
            return
        total = usage.get("session_total") or {}
        values = [total.get(f"{field}_tokens") for field in FIELDS]
        values[0] = normalized_input_tokens(total)
        previous = [old[f"last_{field}"] if old else None for field in FIELDS]
        if any(cur is not None and prev is not None and cur < prev
               for cur, prev in zip(values, previous)):
            return

        workspace = session.get("workspace_id")
        origin = session.get("origin") or {}
        dims = (workspace, session.get("runner_id"), usage.get("model") or session.get("model"),
                origin.get("type", "local"), origin.get("bot_id"),
                int(session.get("has_bot_prompt") or origin.get("type") == "bot"))
        has_values = any(v is not None for v in values)
        first = all(v is None for v in previous)
        cur_input, cur_cached = values[0], values[1]
        prev_input, prev_cached = previous[0], previous[1]
        prev_synced = bool(old["cached_synced"]) if old else True
        if first:
            cache_rate_valid = int(
                cur_input is not None and cur_cached is not None
                and cur_input >= 0 and 0 <= cur_cached <= cur_input
            )
            next_synced = int(prev_synced if not has_values else (cur_input is None) == (cur_cached is None))
        else:
            if cur_input is not None and cur_cached is not None:
                next_synced = 1
            elif cur_input is None and cur_cached is None:
                next_synced = int(prev_synced)
            else:
                input_advanced = cur_input is not None and (prev_input is None or cur_input > prev_input)
                cached_advanced = cur_cached is not None and (prev_cached is None or cur_cached > prev_cached)
                next_synced = 0 if (input_advanced or cached_advanced) else int(prev_synced)
        offline = kind == "offline_catchup"
        if has_values and first and offline:
            self.db.execute(f"""INSERT INTO session_baselines(recorded_at_ms,usage_updated_at_ms,{DETAIL})
                VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)""", (now, ts, sid, *dims, *values))
        elif has_values:
            # 已开始追踪后才补齐的字段只建立水位。已知的零差值保留给命中率分母。
            delta = values if first else [
                cur - prev if cur is not None and prev is not None else None
                for cur, prev in zip(values, previous)
            ]
            if not first:
                delta_input, delta_cached = delta[0], delta[1]
                cache_rate_valid = int(
                    prev_synced and delta_input is not None and delta_cached is not None
                    and delta_input >= 0 and 0 <= delta_cached <= delta_input
                )
            if any(delta) and (not offline or ts is not None):
                stamp = now if ts is None else ts
                day = time.strftime("%Y-%m-%d", time.localtime(stamp / 1000))
                self.db.execute(f"""INSERT INTO usage_deltas(timestamp_ms,day_key,entry_kind,span_start_ms,{DETAIL},cache_rate_valid)
                    VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)""",
                    (stamp, day, kind, last if offline else None, sid, *dims, *delta, cache_rate_valid))

        marks = [prev if cur is None else cur for cur, prev in zip(values, previous)]
        name = self.workspaces.get(workspace) or (old["workspace_name"] if old else None)
        self.db.execute(f"""INSERT OR REPLACE INTO session_watermarks(
            session_id,title,workspace_name,{DIMENSIONS},{MARKS},cached_synced,last_usage_updated_at_ms,last_seen_at_ms)
            VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)""",
            (sid, session.get("title"), name, *dims, *marks, next_synced,
             ts if has_values and ts is not None else last, now))

    @storage_operation
    def record_account(self, account):
        now = now_ms()
        with self.db:
            self.db.execute("BEGIN IMMEDIATE")
            self.db.execute("DELETE FROM account_snapshots WHERE timestamp_ms < ?", (now - 90 * DAY,))
            self._snapshot(account, now)

    def _snapshot(self, account, now):
        if account.get("state") == "unknown":
            return
        plan = account.get("plan") or {}
        stamp = account.get("updated_at_ms")
        if stamp is None:
            stamp = now
        if stamp < now - 90 * DAY:
            return
        runner = account["runner_id"]
        limits = account.get("limits") or []
        if not limits and account["state"] != "ok":
            # 失败或登出帧通常不带 limits，仍须记录已观测窗口的状态变化。
            limits = [dict(row) for row in self.db.execute("""
                SELECT DISTINCT limit_id AS id, window_minutes FROM account_snapshots WHERE runner_id=?
            """, (runner,))]
        for limit in limits:
            key = (runner, limit.get("id") or limit.get("label") or "", limit.get("window_minutes"))
            state = (account["state"], plan.get("id"), remaining_percent(limit),
                     limit.get("resets_at_ms"), int(bool(limit.get("reached"))))
            old = self.db.execute("""SELECT timestamp_ms,state,plan_id,remaining_percent,resets_at_ms,reached
                FROM account_snapshots WHERE runner_id=? AND limit_id=? AND window_minutes IS ?
                ORDER BY timestamp_ms DESC,id DESC LIMIT 1""", key).fetchone()
            if old and (stamp < old[0] or (stamp - old[0] < 900_000 and state == old[1:])):
                continue
            self.db.execute("""INSERT INTO account_snapshots(timestamp_ms,runner_id,limit_id,window_minutes,
                state,plan_id,remaining_percent,resets_at_ms,reached,plan_label,limit_label)
                VALUES(?,?,?,?,?,?,?,?,?,?,?)""", (stamp, *key, *state, plan.get("label"), limit.get("label")))

    @storage_operation
    def analyze_account_deltas(self, days, now):
        groups = defaultdict(list)
        cutoff = now - min(days or 90, 90) * DAY
        for row in self.db.execute("""SELECT * FROM account_snapshots
                                    WHERE timestamp_ms BETWEEN ? AND ? AND state != 'unknown'
                                    ORDER BY timestamp_ms,id""", (cutoff, now)):
            groups[row["runner_id"], row["limit_id"], row["window_minutes"]].append(row)
        result = {}
        for key, samples in groups.items():
            start, end = samples[0], samples[-1]
            window_minutes = key[2]
            a, b = start["remaining_percent"], end["remaining_percent"]
            resets = [s["resets_at_ms"] for s in samples if s["resets_at_ms"] is not None]
            levels = [s["remaining_percent"] for s in samples if s["remaining_percent"] is not None]
            delta = None
            if len(samples) < 2 or start["state"] != "ok" or end["state"] != "ok" or a is None or b is None:
                label = "持续追踪中"
            elif any(s["state"] != "ok" for s in samples):
                label = "采样中断"
            elif any(s["plan_id"] != start["plan_id"] for s in samples):
                label = "套餐变更"
            elif (resets and max(resets) - min(resets) > 300_000) or any(
                    y - x > 5 for x, y in zip(levels, levels[1:])):
                label = "已重置周期"
            elif resets and len(resets) != len(samples):
                label = "重置时间不完整"
            elif not resets and window_minutes and (end["timestamp_ms"] - start["timestamp_ms"]) > window_minutes * 60_000:
                label = "周期不可比"
            else:
                delta = b - a
                change = f"{delta:+.2f}".rstrip("0").rstrip(".")
                label = f"{a:g}% → {b:g}%（{change} 个百分点）"
            result[key] = dict(sample_start_ms=start["timestamp_ms"], sample_end_ms=end["timestamp_ms"],
                               label=label, delta=delta, exceeds_retention=not days or days > 90)
        return result

    @storage_operation
    def analyze(self, days, now, *, cumulative=False, runner=None, workspace=None,
                source=None, dimension="model", sort="total_tokens"):
        cutoff = 0 if cumulative or not days else now - days * DAY
        params = {"cutoff": cutoff, "now": now, "runner": runner, "workspace": workspace}
        filters = ["(:runner IS NULL OR runner_id=:runner)", "(:workspace IS NULL OR workspace_id=:workspace)"]
        if source in ("local", "bot"):
            filters.append("origin_type=:source")
            params["source"] = source
        elif source == "participated":
            filters.append("has_bot_prompt=1")
        where = " AND ".join(filters)
        base = f"""SELECT {DETAIL},usage_updated_at_ms AS timestamp_ms,NULL AS day_key,0 AS crossing,
                   CASE WHEN input_tokens IS NOT NULL AND input_tokens >= 0
                        AND cached_input_tokens IS NOT NULL AND cached_input_tokens >= 0
                        AND cached_input_tokens <= input_tokens THEN 1 ELSE 0 END AS cache_rate_valid
                   FROM session_baselines WHERE {where}"""
        entries = f"""SELECT {DETAIL},timestamp_ms,day_key,
                      CASE WHEN span_start_ms < :cutoff THEN 1 ELSE 0 END AS crossing,
                      cache_rate_valid
                      FROM usage_deltas WHERE timestamp_ms BETWEEN :cutoff AND :now AND {where}"""
        if cumulative:
            entries += " UNION ALL " + base
        query = f"WITH entries AS ({entries}) "
        metrics = """
            SUM(total_tokens) AS total_tokens, SUM(output_tokens) AS output_tokens,
            SUM(reasoning_tokens) AS reasoning_tokens, SUM(cache_write_tokens) AS cache_write_tokens,
            SUM(CASE WHEN cache_rate_valid=1 THEN MAX(0,input_tokens-cached_input_tokens) END) AS uncached,
            100.0 * SUM(CASE WHEN cache_rate_valid=1 AND input_tokens>0 THEN cached_input_tokens END) /
              SUM(CASE WHEN cache_rate_valid=1 AND input_tokens>0 THEN input_tokens END) AS hit_rate,
            MAX(timestamp_ms) AS activity"""
        summary = dict(self.db.execute(query + f"""SELECT {metrics}, COUNT(*) AS samples,
            SUM(input_tokens) AS input_tokens,
            SUM(CASE WHEN cache_rate_valid=1 THEN cached_input_tokens END) AS cached_input_tokens,
            MAX(crossing) AS crossing, SUM(CASE WHEN crossing THEN total_tokens END) AS catchup_tokens
            FROM entries""", params).fetchone())
        summary["has_cross_window_catchup"] = bool(summary.pop("crossing"))
        summary["has_baseline"] = bool(self.db.execute(base + " LIMIT 1", params).fetchone())
        summary["days"] = self.db.execute(query + """SELECT day_key,SUM(total_tokens) AS total_tokens
            FROM entries WHERE crossing=0 AND day_key IS NOT NULL GROUP BY day_key ORDER BY day_key DESC""",
            params).fetchall()
        if dimension not in ("model", "workspace_id", "runner_id", "origin_type"):
            raise ValueError("未知拆解维度")
        summary["groups"] = self.db.execute(query + f"""SELECT {dimension} AS name,{metrics}
            FROM entries GROUP BY {dimension} ORDER BY total_tokens DESC""", params).fetchall()
        if sort not in ("total_tokens", "uncached", "output_tokens", "activity"):
            raise ValueError("未知排序字段")
        summary["sessions"] = self.db.execute(query + f""", ranked AS (
            SELECT session_id,{metrics} FROM entries GROUP BY session_id)
            SELECT ranked.*,w.title,w.deleted,w.runner_id,w.workspace_id,w.origin_type,w.bot_id,w.model
            FROM ranked JOIN session_watermarks w USING(session_id)
            ORDER BY {sort} DESC,session_id""", params).fetchall()
        summary["workspaces"] = dict(self.db.execute("""SELECT workspace_id,MAX(workspace_name)
            FROM session_watermarks WHERE workspace_id IS NOT NULL GROUP BY workspace_id"""))
        summary["runners"] = [row[0] for row in self.db.execute(
            "SELECT DISTINCT runner_id FROM session_watermarks WHERE runner_id IS NOT NULL")]
        return summary
