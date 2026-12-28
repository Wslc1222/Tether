//! 工具正文只接受类型化的展示字段。按 JSON 实际大小计费，包含转义开销。
use crate::{SessionEventKind as Event, ToolCallContent as Content};
use std::collections::{HashMap, HashSet};

pub(crate) const EVENT_LIMIT: usize = 128 * 1024;
const TURN_LIMIT: usize = 1024 * 1024;
const MARK: &str = "\n… 已截断 …\n";

fn clip(s: &mut String, limit: usize) -> bool {
    if s.len() <= limit {
        return false;
    }
    let side = (limit - MARK.len()) / 2;
    s.replace_range(
        s.floor_char_boundary(side)..s.ceil_char_boundary(s.len() - side),
        MARK,
    );
    s.shrink_to_fit();
    true
}
fn bytes<T: serde::Serialize>(value: &T) -> usize {
    serde_json::to_vec(value).unwrap().len()
}

impl Content {
    fn shrink(&mut self, limit: usize) {
        let (cut, original, truncated, original_bytes) = match self {
            Self::Text {
                text,
                truncated,
                original_bytes,
            } => {
                let n = text.len();
                (clip(text, limit), n, truncated, original_bytes)
            }
            Self::Terminal {
                command,
                output,
                truncated,
                original_bytes,
                ..
            } => {
                let n = output.len();
                let cut = clip(output, limit.min(32768));
                let cmd = command.as_mut().is_some_and(|c| clip(c, limit.min(8192)));
                (cut || cmd, n, truncated, original_bytes)
            }
            Self::Diff {
                old_text,
                new_text,
                patch,
                truncated,
                original_bytes,
                ..
            } => {
                let mut n = 0;
                let mut cut = false;
                for text in [old_text, new_text, patch].into_iter().flatten() {
                    n += text.len();
                    cut |= clip(text, limit);
                }
                (cut, n, truncated, original_bytes)
            }
        };
        if cut {
            *truncated = Some(true);
            original_bytes.get_or_insert(original);
        }
    }
}

fn omitted() -> Content {
    Content::Text {
        text: "工具详情超过预算，已截断".into(),
        truncated: Some(true),
        original_bytes: None,
    }
}

impl Event {
    pub fn normalized(mut self) -> Self {
        self.normalize();
        self
    }

    fn normalize(&mut self) {
        match self {
            Self::Plan { entries } => {
                entries.truncate(100);
                for entry in entries.iter_mut() {
                    clip(&mut entry.content, 8192);
                }
                let mut left = EVENT_LIMIT - 64;
                entries.retain(|entry| {
                    let size = bytes(entry) + 1;
                    if size > left {
                        return false;
                    }
                    left -= size;
                    true
                });
            }
            Self::ToolCall {
                status,
                ok,
                tool_name,
                summary,
                call_id,
                locations,
                content,
                ..
            } => {
                if let Some(status) = status {
                    *ok = status.ok();
                }
                if let Some(id) = call_id {
                    clip(id, 1024);
                }
                clip(tool_name, 1024);
                clip(summary, 8192);
                let mut seen = HashSet::new();
                let mut available = 48 * 1024;
                locations.retain(|loc| {
                    if seen.len() >= 128 || !seen.insert(loc.clone()) {
                        return false;
                    }
                    let size = bytes(loc) + 1;
                    if size > available {
                        return false;
                    }
                    available -= size;
                    true
                });
                let mut items = std::mem::take(content);
                let mut remaining = EVENT_LIMIT - bytes(self) - 256;
                let Self::ToolCall { content, .. } = self else {
                    unreachable!()
                };
                let overflow = items.len() > 32;
                items.truncate(if overflow { 31 } else { 32 });
                for mut item in items {
                    let mut limit = 65536;
                    loop {
                        item.shrink(limit);
                        let size = bytes(&item) + 1;
                        if size <= remaining {
                            remaining -= size;
                            content.push(item);
                            break;
                        }
                        if limit <= 256 {
                            content.push(omitted());
                            return;
                        }
                        limit /= 2;
                    }
                }
                if overflow {
                    content.push(omitted());
                }
            }
            _ => {}
        }
    }
}

#[derive(Default)]
pub(crate) struct TurnBudget {
    used: usize,
    pub(crate) latest: HashMap<String, Event>,
    plan: Option<Vec<crate::PlanEntry>>,
}

impl TurnBudget {
    /// 返回 false 表示快照未改变或已过时，不落盘也不广播。
    pub(crate) fn accept(&mut self, event: &mut Event) -> bool {
        event.normalize();
        if let Event::ToolCall {
            call_id: Some(id), ..
        } = event
        {
            if !id.is_empty() && self.latest.get(id) == Some(&*event) {
                return false;
            }
        }
        match event {
            Event::Plan { entries } => {
                if self.plan.as_ref() == Some(entries) {
                    return false;
                }
                self.plan = Some(entries.clone());
            }
            Event::ToolCall {
                call_id,
                ok,
                content,
                ..
            } => {
                let id = call_id.as_ref().filter(|id| !id.is_empty()).cloned();
                let previous = id.as_ref().and_then(|id| self.latest.get(id));
                if ok.is_none() && matches!(previous, Some(Event::ToolCall { ok: Some(_), .. })) {
                    return false;
                }
                let mut cost = if content.is_empty() {
                    0
                } else {
                    bytes(content)
                };
                if self.used + cost > TURN_LIMIT {
                    self.used = TURN_LIMIT;
                    *content = vec![omitted()];
                    cost = 0;
                }
                if cost == 0 && previous == Some(event) {
                    return false;
                }
                self.used += cost;
                if let Some(id) = id {
                    self.latest.insert(id, event.clone());
                }
            }
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn bounded_snapshots_preserve_utf8_and_status_and_skip_stale_events() {
        let legacy = json!({"type":"tool_call","tool_name":"sh","summary":"测试","ok":null});
        let old: Event = serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!(serde_json::to_value(old).unwrap(), legacy);
        let text = format!("开始{}结束", "🌕".repeat(30000));
        let mut budget = TurnBudget::default();
        let mut limited = false;
        for n in 0..42 {
            let mut tool:Event=serde_json::from_value(json!({"type":"tool_call","tool_name":"sh","summary":"日志","call_id":n.to_string(),"status":"completed","ok":false,
                "content":[{"type":"terminal","output":text}],
                "locations":[{"path":"文件","line":1},{"path":"文件","line":1}]
            })).unwrap();
            assert!(budget.accept(&mut tool));
            assert!(bytes(&tool) <= EVENT_LIMIT);
            assert!(!budget.accept(&mut tool.clone()));
            let Event::ToolCall {
                content,
                locations,
                ok,
                call_id,
                ..
            } = tool
            else {
                panic!()
            };
            assert_eq!(locations.len(), 1);
            assert_eq!(ok, Some(true));
            assert_eq!(call_id.unwrap(), n.to_string());
            match &content[0] {
                Content::Terminal {
                    output,
                    truncated: Some(true),
                    original_bytes: Some(n),
                    ..
                } => {
                    assert!(
                        output.len() <= 32768
                            && output.starts_with("开始")
                            && output.ends_with("结束")
                    );
                    assert_eq!(*n, text.len());
                }
                Content::Text {
                    truncated: Some(true),
                    ..
                } => limited = true,
                _ => panic!(),
            }
        }
        assert!(limited && budget.used <= TURN_LIMIT);
        let mut stale:Event=serde_json::from_value(json!({"type":"tool_call","tool_name":"sh","summary":"","call_id":"1","status":"in_progress"})).unwrap();
        assert!(!budget.accept(&mut stale));
        let huge: Event = serde_json::from_value(
            json!({"type":"tool_call","tool_name":"edit","summary":"\0".repeat(20000),
                "content":vec![json!({"type":"diff","path":"x","patch":text});34],
                "locations":(0..200).map(|i|json!({"path":i.to_string()})).collect::<Vec<_>>()
            }),
        )
        .unwrap();
        let huge = huge.normalized();
        assert!(bytes(&huge) <= EVENT_LIMIT);
        let Event::ToolCall {
            content, locations, ..
        } = huge
        else {
            panic!()
        };
        assert!(content.len() <= 32);
        assert_eq!(locations.len(), 128);
        assert!(
            matches!(&content[0],Content::Diff{patch:Some(p),truncated:Some(true),original_bytes:Some(n),..} if p.len()<=65536&&*n==text.len())
        );
        let plan: Event = serde_json::from_value(
            json!({"type":"plan","entries":vec![json!({"content":"检查","status":"pending"});120]}),
        )
        .unwrap();
        assert!(matches!(plan.normalized(),Event::Plan{entries} if entries.len()==100));
    }
}
