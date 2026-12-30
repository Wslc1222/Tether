use std::collections::VecDeque;

use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

const CAPACITY: usize = 2_000;

#[derive(Serialize)]
pub(crate) struct Event {
    #[serde(rename = "type")]
    kind: &'static str,
    pub seq: u64,
    pub event: String,
    pub data: Value,
}

pub(crate) struct Feed {
    stream_id: String,
    latest: u64,
    events: VecDeque<Event>,
}

impl Default for Feed {
    fn default() -> Self {
        Self {
            stream_id: Uuid::new_v4().to_string(),
            latest: 0,
            events: VecDeque::new(),
        }
    }
}

impl Feed {
    pub(crate) fn stream_id(&self) -> &str {
        &self.stream_id
    }

    pub(crate) fn rotate_stream(&mut self) {
        // 切换快照基线，在线客户端的事件序号仍然连续。
        self.stream_id = Uuid::new_v4().to_string();
    }

    pub(crate) fn covers(&self, seq: u64) -> bool {
        self.events
            .front()
            .is_none_or(|oldest| seq >= oldest.seq - 1)
    }

    pub(crate) fn latest(&self) -> u64 {
        self.latest
    }

    pub(crate) fn push(&mut self, event: String, data: Value) -> &Event {
        self.latest += 1;
        if self.events.len() == CAPACITY {
            self.events.pop_front();
        }
        self.events.push_back(Event {
            kind: "event",
            seq: self.latest,
            event,
            data,
        });
        self.events.back().unwrap()
    }

    pub(crate) fn after(&self, seq: u64) -> impl Iterator<Item = &Event> {
        self.events.iter().filter(move |event| event.seq > seq)
    }

    pub(crate) fn missed(&self, seq: u64, stream_id: Option<&str>) -> Vec<&Event> {
        if stream_id.is_some_and(|id| id != self.stream_id) || seq == 0 || !self.covers(seq) {
            return Vec::new();
        }
        self.after(seq).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn new_feeds_use_distinct_v4_stream_ids_and_resume_only_matching_streams() {
        let previous = Feed::default();
        let mut current = Feed::default();
        assert_ne!(previous.stream_id(), current.stream_id());
        assert_eq!(
            Uuid::parse_str(current.stream_id())
                .unwrap()
                .get_version_num(),
            4
        );
        current.push("core.session_event".into(), json!(1));
        current.push("core.session_event".into(), json!(2));

        assert!(current.missed(1, Some(previous.stream_id())).is_empty());
        assert_eq!(current.missed(1, Some(current.stream_id()))[0].seq, 2);
        assert_eq!(current.missed(1, None)[0].seq, 2);
    }

    #[test]
    fn retained_events_resume_in_order_and_old_cursors_require_a_snapshot() {
        let mut feed = Feed::default();
        for index in 0..CAPACITY + 3 {
            let event = feed.push("core.session_event".into(), json!(index));
            assert_eq!(event.seq, index as u64 + 1);
        }
        assert_eq!(feed.latest(), 2003);
        assert!(feed.missed(0, None).is_empty());
        assert!(feed.missed(2, None).is_empty());
        assert!(feed.missed(2004, None).is_empty());
        assert_eq!(feed.missed(3, None).len(), CAPACITY);
        let replay = feed.missed(2001, None);
        assert_eq!(replay[0].seq, 2002);
        assert_eq!(replay[1].data, json!(2002));
    }
}
