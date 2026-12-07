use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ContextUsage {
    pub used_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_tokens: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TokenBreakdown {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
}

impl TokenBreakdown {
    pub(crate) fn effective_output_tokens(&self) -> Option<u64> {
        match (self.output_tokens, self.reasoning_tokens) {
            (Some(output), Some(reasoning)) => {
                let remainder = self
                    .total_tokens
                    .zip(self.input_tokens)
                    .and_then(|(total, input)| total.checked_sub(input)?.checked_sub(output));
                Some(if remainder == Some(reasoning) {
                    output + reasoning
                } else {
                    output
                })
            }
            (output, reasoning) => output.or(reasoning),
        }
    }

    pub(crate) fn checked_sum(&self, next: &Self) -> Self {
        let add = |a: Option<u64>, b: Option<u64>| a?.checked_add(b?);
        Self {
            input_tokens: add(self.input_tokens, next.input_tokens),
            cached_input_tokens: add(self.cached_input_tokens, next.cached_input_tokens),
            cache_write_tokens: add(self.cache_write_tokens, next.cache_write_tokens),
            output_tokens: add(self.output_tokens, next.output_tokens),
            reasoning_tokens: add(self.reasoning_tokens, next.reasoning_tokens),
            total_tokens: add(self.total_tokens, next.total_tokens),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnMetrics {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttft_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_text_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_and_wait_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tps: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionUsage {
    pub model: Option<String>,
    pub context: Option<ContextUsage>,
    pub last_turn: Option<TokenBreakdown>,
    pub session_total: Option<TokenBreakdown>,
    pub updated_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_turn_metrics: Option<TurnMetrics>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountState {
    Ok,
    SignedOut,
    Unsupported,
    Error,
    #[default]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccountPlan {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccountLimit {
    pub id: String,
    pub label: String,
    pub used_percent: Option<f64>,
    pub used: Option<f64>,
    pub limit: Option<f64>,
    pub unit: Option<String>,
    pub window_minutes: Option<u64>,
    pub resets_at_ms: Option<i64>,
    pub reached: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RunnerAccountInfo {
    pub runner_id: String,
    pub state: AccountState,
    pub plan: Option<AccountPlan>,
    pub limits: Vec<AccountLimit>,
    pub updated_at_ms: Option<i64>,
    pub message: Option<String>,
}
