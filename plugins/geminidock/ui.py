"""两个宿主槽位共用的诊断视图。"""


def panel(info, diag, workspace, count, message, preparing, auto_approve=True):
    def text(value):
        return {"kind": "text", "value": value}

    available = info["available"]
    detecting = diag.get("detecting", False)
    mount = diag.get("mount")
    reason = ""
    if not workspace:
        mount_label = "请先在左侧选择工作区"
        reason = "尚未选择工作区"
    elif detecting:
        mount_label = "检测中"
        reason = "正在检测工作区"
    elif mount == "":
        mount_label = "未关联（请在 Gemini.app「设置 → 任务 → 关联的文件夹」添加此工作区或其父目录）"
        reason = "工作区尚未关联"
    elif mount is None:
        mount_label = "探测失败（请点击「刷新检测」重试）"
        reason = "无法确认挂载目录"
    else:
        mount_label = mount
    if preparing:
        reason = "正在预建槽位"
    elif workspace and not detecting and not available:
        reason = "GeminiDock 尚未就绪"

    children = [
        {"kind": "badge", "label": "检测中" if detecting else "可用" if available else "未就绪",
         "tone": "neutral" if detecting else "success" if available else "warning"},
        text(info["binary_path"] or ("正在查找 GeminiDock" if detecting else "未找到 GeminiDock")),
        text(diag.get("check", "正在检测权限" if detecting else "辅助功能权限未知")),
        text("Gemini.app · " + diag.get("app", "未知")),
        text("全局界面当前模型 · " + (diag.get("model") or "读取不到")),
        text("候选模型 · " + "、".join(info["detected_models"])),
        text(f"活跃任务 · {count}"),
        {"kind": "divider"},
        text(workspace or "当前未聚焦工作区"),
        text("挂载目录 · " + mount_label),
        text("共享池 · " + diag.get("pool", "未知")),
    ]
    for notice in (diag.get("error"), message):
        if notice:
            children.append(text(notice))
    children.extend([
        {"kind": "button", "label": "刷新检测", "action_id": "refresh"},
        {"kind": "button", "label": "为当前工作区预建 1 个槽位", "action_id": "prepare",
         "disabled": bool(reason)},
    ])
    if reason:
        children.append(text("暂不可预建 · " + reason))
    permission_hint = (
        "已开启自动允许已知任务内权限请求（按规则跳过常见高危确认）。"
        if auto_approve
        else "已关闭自动允许权限申请，需在 Gemini.app 手动确认。"
    )
    children.extend([
        text("预建槽位进入共享池。新会话首轮另建专属对话，文件夹菜单可能短暂闪现。"),
        text("不支持只读、图片或实时插话。" + permission_hint),
    ])
    return {"kind": "column", "gap": "sm", "children": children}
