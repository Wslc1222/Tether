use std::collections::VecDeque;

use serde::Serialize;
use serde_json::Value;

const CAPACITY: usize = 2_000;

#[derive(Serialize)]
pub(crate) struct Event {
    #[serde(rename = "type")]
    kind: &'static str,
    pub seq: u64,
    pub event: String,
    pub data: Value,
}

#[derive(Default)]
pub(crate) struct Feed {
    latest: u64,
    events: VecDeque<Event>,
}

impl Feed {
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

    pub(crate) fn missed(&self, seq: u64) -> Vec<&Event> {
        if seq == 0
            || self
                .events
                .front()
                .is_none_or(|oldest| seq < oldest.seq - 1)
        {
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
    fn retained_events_resume_in_order_and_old_cursors_require_a_snapshot() {
        let mut feed = Feed::default();
        for index in 0..CAPACITY + 3 {
            let event = feed.push("core.session_event".into(), json!(index));
            assert_eq!(event.seq, index as u64 + 1);
        }
        assert_eq!(feed.latest(), 2003);
        assert!(feed.missed(0).is_empty());
        assert!(feed.missed(2).is_empty());
        assert!(feed.missed(2004).is_empty());
        assert_eq!(feed.missed(3).len(), CAPACITY);
        let replay = feed.missed(2001);
        assert_eq!(replay[0].seq, 2002);
        assert_eq!(replay[1].data, json!(2002));
    }
}
