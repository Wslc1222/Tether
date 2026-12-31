#!/usr/bin/env python3
"""task-board 声明式 UI 协议、立体视觉与清单契约单元测试。

使用纯 Python 标准库运行，直接读取仓库中的 JSON Schema 校验：
- 看板四列、单列筛选、Linear 分组列表、选中态与侧栏生成的 ui.render 帧；
- node_style 仅出现在 schema 允许的原语上，且所有字段/取值/范围符合定义；
- 所有颜色均使用语义 Token（$...），不写死十六进制色值或明暗单色；
- 保留旧 text.style 与现有拖拽、MCP CRUD、关联会话跳转行为；
- task-board 与 mobile-bridge 两份 plugin.toml 满足清单约束。
"""

from __future__ import annotations

import json
import re
import sys
import tempfile
import unittest
from pathlib import Path
from typing import Any

PLUGIN_DIR = Path(__file__).resolve().parent
REPO_ROOT = PLUGIN_DIR.parent.parent
sys.path.insert(0, str(PLUGIN_DIR))

import main as task_board  # noqa: E402

PROTOCOL_SCHEMA_PATH = REPO_ROOT / "schemas" / "plugin-protocol-v3.schema.json"
MANIFEST_SCHEMA_PATH = REPO_ROOT / "schemas" / "plugin-manifest-v3.schema.json"
MOBILE_MANIFEST_PATH = REPO_ROOT / "plugins" / "mobile-bridge" / "plugin.toml"
TASK_BOARD_MANIFEST_PATH = PLUGIN_DIR / "plugin.toml"

HEX_COLOR_RE = re.compile(r"#[0-9a-fA-F]{3,8}\b")


def load_toml_minimal(path: Path) -> dict[str, Any]:
    """优先使用 Python 3.11+ tomllib，3.9/3.10 下用最小解析器覆盖插件清单结构。"""
    try:
        import tomllib  # type: ignore[import-not-found]

        return tomllib.loads(path.read_text(encoding="utf-8"))
    except ImportError:
        pass

    data: dict[str, Any] = {}
    current: dict[str, Any] = data
    for raw_line in path.read_text(encoding="utf-8").splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("[[") and line.endswith("]]"):
            keys = [k.strip() for k in line[2:-2].split(".")]
            target: Any = data
            for k in keys[:-1]:
                if isinstance(target, list):
                    target = target[-1]
                target = target.setdefault(k, {})
            if isinstance(target, list):
                target = target[-1]
            arr = target.setdefault(keys[-1], [])
            item: dict[str, Any] = {}
            arr.append(item)
            current = item
            continue
        if line.startswith("[") and line.endswith("]"):
            keys = [k.strip() for k in line[1:-1].split(".")]
            target = data
            for k in keys:
                if isinstance(target, list):
                    target = target[-1]
                target = target.setdefault(k, {})
            current = target
            continue
        if "=" in line:
            key, val_raw = line.split("=", 1)
            key = key.strip()
            val_raw = val_raw.strip()
            if val_raw == "true":
                value: Any = True
            elif val_raw == "false":
                value = False
            elif val_raw.startswith('"') and val_raw.endswith('"'):
                value = json.loads(val_raw)
            elif val_raw.startswith("[") and val_raw.endswith("]"):
                value = json.loads(val_raw)
            elif val_raw.isdigit():
                value = int(val_raw)
            else:
                value = val_raw
            current[key] = value
    return data


def _extract_node_style_kinds(schema: dict[str, Any]) -> set[str]:
    """从 UiNode schema 提取允许 node_style 的 kind 集合。"""
    defs = schema["$defs"]
    allowed: set[str] = set()

    def collect(obj: dict[str, Any], inherited_kind: str | None = None) -> None:
        if "$ref" in obj:
            ref_name = obj["$ref"].rsplit("/", 1)[-1]
            if ref_name in defs:
                collect(defs[ref_name], inherited_kind)
            return
        props = obj.get("properties") or {}
        kind_const = (props.get("kind") or {}).get("const") or inherited_kind
        if "node_style" in props and isinstance(kind_const, str):
            allowed.add(kind_const)
        for branch_key in ("if", "then", "else"):
            branch = obj.get(branch_key)
            if isinstance(branch, dict):
                collect(branch, kind_const)
        for list_key in ("allOf", "oneOf", "anyOf"):
            for sub in obj.get(list_key) or []:
                if isinstance(sub, dict):
                    collect(sub, kind_const)

    node_def = defs["UiNode"]
    for variant in node_def.get("oneOf") or node_def.get("anyOf") or []:
        if isinstance(variant, dict):
            collect(variant)
    return allowed


def _is_number(value: Any) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool)


def _validate_color_ref(value: Any, allowed_tokens: set[str], path: str) -> list[str]:
    errors: list[str] = []
    if isinstance(value, str):
        if value not in allowed_tokens:
            errors.append(f"{path}: 非法 ColorRef token {value!r}")
        if HEX_COLOR_RE.search(value):
            errors.append(f"{path}: 不允许硬编码十六进制颜色 {value!r}")
    else:
        errors.append(f"{path}: 应优先使用语义 Token 字符串，收到 {value!r}")
    return errors


def _validate_spacing_array(value: Any, min_val: float, max_val: float, allowed_lens: tuple[int, ...], path: str) -> list[str]:
    if _is_number(value):
        return [] if min_val <= value <= max_val else [f"{path}: 数值越界 {value}"]
    if isinstance(value, list) and len(value) in allowed_lens:
        errs = []
        for idx, item in enumerate(value):
            if not _is_number(item) or not (min_val <= item <= max_val):
                errs.append(f"{path}[{idx}]: 数值越界或非数字 {item!r}")
        return errs
    return [f"{path}: 非法间距/圆角值 {value!r}"]


def _validate_node_style(style: Any, schema: dict[str, Any], path: str) -> list[str]:
    if not isinstance(style, dict):
        return [f"{path}: node_style 必须是对象"]
    defs = schema["$defs"]
    ns_props = defs["NodeStyle"]["properties"]
    inter_props = defs["InteractionStyle"]["properties"]
    color_tokens = set(defs["ColorRef"]["oneOf"][0]["enum"])

    errors: list[str] = []
    unknown = set(style.keys()) - set(ns_props.keys())
    if unknown:
        errors.append(f"{path}: 未知 node_style 字段 {sorted(unknown)}")

    for color_key in ("bg", "border_color", "text_color"):
        if color_key in style and style[color_key] is not None:
            errors.extend(_validate_color_ref(style[color_key], color_tokens, f"{path}.{color_key}"))

    if "padding" in style and style["padding"] is not None:
        errors.extend(_validate_spacing_array(style["padding"], 0, 4096, (2, 4), f"{path}.padding"))
    if "margin" in style and style["margin"] is not None:
        errors.extend(_validate_spacing_array(style["margin"], -4096, 4096, (2, 4), f"{path}.margin"))
    if "radius" in style and style["radius"] is not None:
        errors.extend(_validate_spacing_array(style["radius"], 0, 4096, (4,), f"{path}.radius"))

    if "border_width" in style and style["border_width"] is not None:
        bw = style["border_width"]
        if not _is_number(bw) or not (0 <= bw <= 128):
            errors.append(f"{path}.border_width: 越界 {bw!r}")

    if "elevation" in style and style["elevation"] is not None:
        if style["elevation"] not in ("none", "card", "raised", "floating"):
            errors.append(f"{path}.elevation: 非法值 {style['elevation']!r}")

    if "inner_highlight" in style and style["inner_highlight"] is not None:
        if not isinstance(style["inner_highlight"], bool):
            errors.append(f"{path}.inner_highlight: 必须是布尔值")

    if "opacity" in style and style["opacity"] is not None:
        op = style["opacity"]
        if not _is_number(op) or not (0 <= op <= 1):
            errors.append(f"{path}.opacity: 越界 {op!r}")

    if "gradient" in style and style["gradient"] is not None:
        grad = style["gradient"]
        if not isinstance(grad, dict) or set(grad.keys()) != {"from", "to", "angle_deg"}:
            errors.append(f"{path}.gradient: 必须仅包含 from/to/angle_deg")
        else:
            errors.extend(_validate_color_ref(grad["from"], color_tokens, f"{path}.gradient.from"))
            errors.extend(_validate_color_ref(grad["to"], color_tokens, f"{path}.gradient.to"))
            if not _is_number(grad["angle_deg"]) or not (-360 <= grad["angle_deg"] <= 360):
                errors.append(f"{path}.gradient.angle_deg: 越界 {grad['angle_deg']!r}")

    if "transition" in style and style["transition"] is not None:
        tr = style["transition"]
        if not isinstance(tr, dict) or set(tr.keys()) != {"duration", "easing"}:
            errors.append(f"{path}.transition: 必须仅包含 duration/easing")
        else:
            if tr["duration"] not in ("fast", "normal", "slow"):
                errors.append(f"{path}.transition.duration: 非法值 {tr['duration']!r}")
            if tr["easing"] not in ("ease", "spring"):
                errors.append(f"{path}.transition.easing: 非法值 {tr['easing']!r}")

    for state_key in ("hover", "active"):
        if state_key in style and style[state_key] is not None:
            inter = style[state_key]
            if not isinstance(inter, dict):
                errors.append(f"{path}.{state_key}: 必须是对象")
                continue
            bad = set(inter.keys()) - set(inter_props.keys())
            if bad:
                errors.append(f"{path}.{state_key}: 未知字段 {sorted(bad)}")
            for color_key in ("bg", "border_color", "text_color"):
                if color_key in inter and inter[color_key] is not None:
                    errors.extend(_validate_color_ref(inter[color_key], color_tokens, f"{path}.{state_key}.{color_key}"))
            if "elevation" in inter and inter["elevation"] is not None:
                if inter["elevation"] not in ("none", "card", "raised", "floating"):
                    errors.append(f"{path}.{state_key}.elevation: 非法值 {inter['elevation']!r}")
            for offset_key in ("translate_x", "translate_y"):
                if offset_key in inter and inter[offset_key] is not None:
                    ov = inter[offset_key]
                    if not _is_number(ov) or not (-4096 <= ov <= 4096):
                        errors.append(f"{path}.{state_key}.{offset_key}: 越界 {ov!r}")
    return errors


def _walk_nodes(node: Any, path: str = "root"):
    if isinstance(node, dict):
        if "kind" in node:
            yield path, node
        for idx, child in enumerate(node.get("children") or []):
            yield from _walk_nodes(child, f"{path}.children[{idx}]")


class TestTaskBoardAndMobileManifest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.protocol_schema = json.loads(PROTOCOL_SCHEMA_PATH.read_text(encoding="utf-8"))
        cls.manifest_schema = json.loads(MANIFEST_SCHEMA_PATH.read_text(encoding="utf-8"))
        cls.node_style_kinds = _extract_node_style_kinds(cls.protocol_schema)

    def _make_plugin(self) -> tuple[task_board.TaskBoardPlugin, tempfile.TemporaryDirectory]:
        tmp = tempfile.TemporaryDirectory()
        plugin = task_board.TaskBoardPlugin()
        emitted: list[dict[str, Any]] = []
        plugin.emit = emitted.append  # type: ignore[method-assign]
        plugin.emitted = emitted  # type: ignore[attr-defined]
        plugin.store.configure(tmp.name)
        plugin.workspaces = {
            "ws-1": {"id": "ws-1", "name": "Tether"},
            "ws-2": {"id": "ws-2", "name": "Docs"},
        }
        plugin.sessions = {
            "sess-1": {
                "id": "sess-1",
                "title": "立体视觉升级",
                "status": "running",
                "workspace_id": "ws-1",
            },
            "sess-2": {
                "id": "sess-2",
                "title": "已完成联调",
                "status": "completed",
                "workspace_id": "ws-2",
            },
        }
        t1 = plugin.store.create(content="编写看板单元测试", workspace_id="ws-1")
        t2 = plugin.store.create(
            content="升级看板立体质感", workspace_id="ws-1", session_id="sess-1", assignee="gemini"
        )
        plugin.store.update(t2["id"], {"status": "in_progress"})
        t3 = plugin.store.create(
            content="确认手机远控作用域", workspace_id="ws-2", session_id="sess-missing"
        )
        plugin.store.update(t3["id"], {"status": "needs_input"})
        t4 = plugin.store.create(content="归档旧任务", workspace_id="ws-2", session_id="sess-2")
        plugin.store.update(t4["id"], {"status": "done"})
        plugin._task_ids = [t1["id"], t2["id"], t3["id"], t4["id"]]  # type: ignore[attr-defined]
        return plugin, tmp

    def _assert_tree_valid(self, root: dict[str, Any]) -> None:
        errors: list[str] = []
        for path, node in _walk_nodes(root):
            kind = node.get("kind")
            if "node_style" in node:
                if kind not in self.node_style_kinds:
                    errors.append(f"{path} ({kind}): schema 不允许 node_style")
                else:
                    errors.extend(_validate_node_style(node["node_style"], self.protocol_schema, f"{path}.node_style"))
        self.assertEqual(errors, [], "\n".join(errors))

    def test_kanban_and_list_and_sidebar_node_styles(self) -> None:
        plugin, tmp = self._make_plugin()
        try:
            # 1. 看板四列
            kanban = plugin.build_main_view()
            self._assert_tree_valid(kanban)

            nodes_by_key = {
                node["key"]: node for _, node in _walk_nodes(kanban) if isinstance(node.get("key"), str)
            }
            for status in task_board.VALID_STATUSES:
                col = nodes_by_key[f"kanban-col-{status}"]
                self.assertEqual(col["drop_accept"], "task_card")
                ns = col["node_style"]
                self.assertEqual(ns["elevation"], "card")
                self.assertTrue(ns["inner_highlight"])
                self.assertEqual(ns["bg"], "$surface.island")

            in_progress_col = nodes_by_key["kanban-col-in_progress"]
            self.assertEqual(in_progress_col["node_style"]["gradient"]["to"], "$tint.soft")

            card_id = plugin._task_ids[1]  # type: ignore[attr-defined]
            card = nodes_by_key[f"task-card-{card_id}"]
            card_ns = card["node_style"]
            self.assertEqual(card_ns["bg"], "$surface.elevated")
            self.assertEqual(card_ns["elevation"], "card")
            self.assertTrue(card_ns["inner_highlight"])
            self.assertEqual(card_ns["hover"]["elevation"], "raised")
            self.assertEqual(card_ns["hover"]["translate_y"], -1)
            self.assertEqual(card_ns["transition"]["duration"], "fast")
            self.assertEqual(card["drag_type"], "task_card")

            toolbar = nodes_by_key["main-toolbar"]
            self.assertEqual(toolbar["node_style"]["bg"], "$surface.island")
            self.assertTrue(toolbar["node_style"]["inner_highlight"])

            # 保留旧 text.style 语义
            text_styles = {
                node.get("style") for _, node in _walk_nodes(kanban) if node.get("kind") == "text"
            }
            self.assertTrue({"label", "body", "caption"}.issubset(text_styles))

            # 2. 单列筛选视图
            plugin.status_filter = "in_progress"
            single_lane = plugin.build_main_view()
            self._assert_tree_valid(single_lane)

            # 3. Linear 分组列表与选中态
            plugin.status_filter = "all"
            plugin.view_mode = "list"
            plugin.selected_task_id = card_id
            list_view = plugin.build_main_view()
            self._assert_tree_valid(list_view)

            list_nodes_by_key = {
                node["key"]: node for _, node in _walk_nodes(list_view) if isinstance(node.get("key"), str)
            }
            selected_row = list_nodes_by_key[f"task-row-{card_id}"]
            self.assertEqual(selected_row["node_style"]["bg"], "$tint.selected")
            self.assertTrue(selected_row["node_style"]["inner_highlight"])
            self.assertIn(f"selected-detail-{card_id}", list_nodes_by_key)

            # 4. 侧栏筛选与操作按钮
            plugin.status_filter = "todo"
            sidebar = plugin.build_left_sidebar()
            self._assert_tree_valid(sidebar)
            sections = [node for _, node in _walk_nodes(sidebar) if node.get("kind") == "section"]
            self.assertEqual(len(sections), 2)
            for sec in sections:
                self.assertEqual(sec["node_style"]["bg"], "$surface.island")
                self.assertEqual(sec["node_style"]["elevation"], "card")
                self.assertTrue(sec["node_style"]["inner_highlight"])
            buttons = [node for _, node in _walk_nodes(sidebar) if node.get("kind") == "button"]
            self.assertTrue(all("node_style" in b for b in buttons))
        finally:
            tmp.cleanup()

    def test_mcp_crud_drag_and_session_navigation(self) -> None:
        plugin, tmp = self._make_plugin()
        try:
            # create_task
            plugin.handle_mcp_call(
                10,
                {
                    "tool_name": "create_task",
                    "caller": "tester",
                    "arguments": {"content": "MCP 新增测试", "session_id": "sess-1"},
                },
            )
            resp = plugin.emitted[-1]  # type: ignore[attr-defined]
            self.assertTrue(resp["ok"])
            new_id = resp["result"]["structured_content"]["task"]["id"]
            self.assertEqual(resp["result"]["structured_content"]["task"]["workspace_id"], "ws-1")

            # update_task
            plugin.handle_mcp_call(
                11,
                {
                    "tool_name": "update_task",
                    "caller": "tester",
                    "arguments": {"task_id": new_id, "status": "in_progress"},
                },
            )
            self.assertTrue(plugin.emitted[-1]["ok"])  # type: ignore[attr-defined]

            # 拖拽流转
            plugin.handle_action(
                {
                    "action_id": "move_task_drop",
                    "payload": {
                        "drag": {"task_id": new_id},
                        "drop": {"status": "needs_input", "before_task_id": None},
                    },
                }
            )
            self.assertEqual(plugin.store.get(new_id)["status"], "needs_input")

            # 关联会话跳转
            plugin.handle_action({"action_id": "open_session", "payload": {"session_id": "sess-1"}})
            nav_frames = [
                f for f in plugin.emitted if f.get("method") == "app.navigate"  # type: ignore[attr-defined]
            ]
            self.assertEqual(len(nav_frames), 1)
            self.assertEqual(nav_frames[0]["params"], {"view": "command", "session_id": "sess-1"})

            # delete_task
            plugin.handle_mcp_call(12, {"tool_name": "delete_task", "arguments": {"task_id": new_id}})
            self.assertTrue(plugin.emitted[-1]["ok"])  # type: ignore[attr-defined]
            self.assertIsNone(plugin.store.get(new_id))
        finally:
            tmp.cleanup()

    def test_manifests_conform_to_schema_constraints(self) -> None:
        valid_slots = set(self.manifest_schema["$defs"]["Slot"]["enum"])
        ha_props = self.manifest_schema["$defs"]["HeaderAction"]["properties"]

        for path in (TASK_BOARD_MANIFEST_PATH, MOBILE_MANIFEST_PATH):
            manifest = load_toml_minimal(path)
            self.assertEqual(manifest.get("protocol_version"), 3, str(path))
            for slot in manifest.get("slots", []):
                self.assertIn(slot, valid_slots, f"{path}: 未知 slot {slot}")
            for action in manifest.get("entries", {}).get("header_actions", []):
                unknown = set(action.keys()) - set(ha_props.keys())
                self.assertEqual(unknown, set(), f"{path}: 未知 header_action 字段 {unknown}")
                placement = action.get("placement", "context")
                if placement == "system":
                    self.assertNotIn("requires", action)
                    if "surfaces" in action:
                        self.assertTrue(all(s == "card" for s in action["surfaces"]))
                if action.get("scope") == "global":
                    self.assertEqual(placement, "system")
                if action.get("mode") == "popover" and "surfaces" in action:
                    self.assertIn("card", action["surfaces"])
                for surf, req_slot in (("card", "popover"), ("panel", "right_panel"), ("tab", "command_tab")):
                    if surf in action.get("surfaces", []):
                        self.assertIn(req_slot, manifest.get("slots", []))

        mobile = load_toml_minimal(MOBILE_MANIFEST_PATH)
        header_actions = mobile["entries"]["header_actions"]
        mobile_status = next(a for a in header_actions if a["id"] == "mobile_status")
        self.assertEqual(mobile_status["placement"], "system")
        self.assertEqual(mobile_status["scope"], "global")
        self.assertEqual(mobile_status["surfaces"], ["card"])

    def test_hidden_left_sidebar_only_updates_badge_and_refreshes_on_reopen(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        try:
            plugin = task_board.TaskBoardPlugin()
            plugin.emitted = []  # type: ignore[attr-defined]
            plugin.emit = lambda frame: plugin.emitted.append(frame)  # type: ignore[method-assign,attr-defined]
            plugin.handle_frame({
                "event": "host.init",
                "params": {
                    "protocol_version": 3,
                    "data_dir": tmp.name,
                    "app": {"active_view": "command"},
                    "snapshot": {
                        "workspaces": [{"id": "ws-1", "name": "工作区"}],
                        "sessions": [{"id": "s-1", "title": "会话一", "status": "idle", "workspace_id": "ws-1"}],
                    },
                },
            })
            task = plugin.store.create(content="关联任务", workspace_id="ws-1", session_id="s-1")
            self.assertEqual(task["status"], "todo")

            plugin.handle_frame({"event": "ui.slot_state", "params": {"slot": "main_view", "visible": False}})
            plugin.handle_frame({"event": "ui.slot_state", "params": {"slot": "left_sidebar", "visible": False}})
            plugin.emitted.clear()  # type: ignore[attr-defined]

            # 两个视图都不可见时，会话状态变化仅更新 rail 角标，不构建 left_sidebar 或 main_view。
            plugin.handle_frame({
                "event": "core.session_updated",
                "params": {"session": {"id": "s-1", "title": "会话一", "status": "running", "workspace_id": "ws-1"}},
            })
            badges = [f for f in plugin.emitted if f.get("event") == "ui.set_badge"]  # type: ignore[attr-defined]
            renders = [f for f in plugin.emitted if f.get("event") == "ui.render"]  # type: ignore[attr-defined]
            self.assertEqual(len(badges), 1)
            self.assertEqual(badges[0]["params"], {"target": "rail", "count": 1})
            self.assertEqual(renders, [])

            # 切回 left_sidebar 可见时补刷一次 left_sidebar。
            plugin.emitted.clear()  # type: ignore[attr-defined]
            plugin.handle_frame({"event": "ui.slot_state", "params": {"slot": "left_sidebar", "visible": True}})
            renders = [f for f in plugin.emitted if f.get("event") == "ui.render"]  # type: ignore[attr-defined]
            self.assertEqual([f["params"]["slot"] for f in renders], ["left_sidebar"])

            # 切回 main_view 可见时补刷一次 main_view 并清零角标。
            plugin.emitted.clear()  # type: ignore[attr-defined]
            plugin.handle_frame({"event": "ui.slot_state", "params": {"slot": "main_view", "visible": True}})
            renders = [f for f in plugin.emitted if f.get("event") == "ui.render"]  # type: ignore[attr-defined]
            badges = [f for f in plugin.emitted if f.get("event") == "ui.set_badge"]  # type: ignore[attr-defined]
            self.assertEqual([f["params"]["slot"] for f in renders], ["main_view"])
            self.assertEqual(badges[-1]["params"], {"target": "rail", "count": 0})
        finally:
            tmp.cleanup()


if __name__ == "__main__":
    unittest.main()
