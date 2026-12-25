---
name: Tether Android 远控原型
description: 四套离线模拟界面的配色与交互
colors:
  queue: "#09775f"
  queue-dark: "#65dfbc"
  dock: "#5a40cf"
  dock-dark: "#b8a4ff"
  island: "#15685d"
  island-dark: "#81d9be"
  tabs: "#2454bc"
  tabs-dark: "#97baff"
typography:
  body: { fontFamily: '-apple-system, BlinkMacSystemFont, "PingFang SC", "Microsoft YaHei", sans-serif', fontSize: "15px", lineHeight: 1.5 }
components:
  approval: { height: "43px", rounded: "13px" }
  session: { backgroundColor: "{colors.dock}", rounded: "16px", padding: "8px 10px" }
  capsule: { backgroundColor: "#141917", textColor: "#fafaf8", rounded: "34px", padding: "0 17px" }
  filter: { backgroundColor: "{colors.tabs}", rounded: "22px", padding: "0 13px" }
  pending: { backgroundColor: "#cc343e", textColor: "#fff", rounded: "12px", padding: "0 10px" }
---

# Tether Android 远控原型

## Overview

**离开电脑后的工作台**

四个版本独立模拟任务、审批和消息。切换版本保留各自的草稿，刷新页面清空演示状态。

- 状态同时显示文字和颜色。
- 手势操作保留可点击的入口。

## Colors

上方色值对应手机内的 `--accent`，深色主题使用同名的 `-dark` 值。队列进度条交替使用薄荷绿和蓝色，待处理请求用暖橙，拒绝和停止用红色。V8 用红色标签标出待审批和待回答的活页。外层引导页单独使用 `studio.css` 的配色。

## Typography

正文用系统无衬线字体，命令用 13px 等宽字体。V7 用宋体标题和 16px、1.85 倍行高的消息正文，工具步骤沿左侧竖线展开。

## Layout

预览视口为 393 × 852，窗口宽度低于 760px 时引导移到手机下方。手机内的正文独立滚动，底部保留输入或导航区。

## Components

| 版本 | 视觉重点 | 交互 |
| --- | --- | --- |
| V5 队列 | 青绿强调色，暖橙审批卡置顶 | 右滑允许本次，左滑拒绝。「始终允许」需点按钮。点运行中任务查看对话、变更和执行步骤。 |
| V6 操控台 | 紫色触发球，选中的会话用紫底 | 点触发球切换面板，或上滑展开、下滑收起。横滑浏览会话，点卡片切换。 |
| V7 实时岛 | 暖白阅读区，墨绿时间轴，顶部深色胶囊 | 岛内处理跨会话请求，收起后点胶囊查看动态。点加号派发任务。 |
| V8 空间活页 | 两列预览，蓝绿描边标记运行中任务 | 左滑或点关闭按钮。任务运行中或等待处理时，可选「仅关闭活页卡」或「停止任务并关闭」。从全部会话重新打开活页。 |
