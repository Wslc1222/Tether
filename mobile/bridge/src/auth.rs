use std::time::Duration;

use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use tokio::time::Instant;

const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
const CODE_LENGTH: usize = 6;
const PAIR_TTL: Duration = Duration::from_secs(5 * 60);
const RANDOM_ACCEPT_LIMIT: u8 = (256 / ALPHABET.len() * ALPHABET.len()) as u8;

pub(crate) fn token() -> Result<String, getrandom::Error> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes)?;
    Ok(hex::encode(bytes))
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Identity {
    pub host_id: String,
    pub host_key: String,
    #[serde(default)]
    pub had_secure_relay: bool,
}

impl Identity {
    pub(crate) fn generate() -> Result<Self, getrandom::Error> {
        let mut id = [0; 16];
        getrandom::fill(&mut id)?;
        Ok(Self {
            host_id: format!("mac-{}", hex::encode(id)),
            host_key: token()?,
            had_secure_relay: false,
        })
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Device {
    pub id: String,
    pub name: String,
    pub token: String,
}

pub(crate) fn valid_device(id: &str, name: &str) -> bool {
    !id.trim().is_empty()
        && id.len() <= 128
        && !id.chars().any(char::is_control)
        && !name.trim().is_empty()
        && name.len() <= 256
        && !name.chars().any(char::is_control)
}

impl Device {
    pub(crate) fn authenticates(&self, id: &str, token: &str) -> bool {
        self.id == id && bool::from(self.token.as_bytes().ct_eq(token.as_bytes()))
    }
}

pub(crate) struct PairCode {
    value: String,
    expires: Instant,
}

impl PairCode {
    pub(crate) fn generate(now: Instant) -> Result<Self, getrandom::Error> {
        let mut value = String::with_capacity(CODE_LENGTH);
        while value.len() < CODE_LENGTH {
            let mut random = [0; CODE_LENGTH];
            getrandom::fill(&mut random)?;
            value.extend(
                random
                    .into_iter()
                    .filter(|byte| *byte < RANDOM_ACCEPT_LIMIT)
                    .take(CODE_LENGTH - value.len())
                    .map(|byte| char::from(ALPHABET[usize::from(byte) % ALPHABET.len()])),
            );
        }
        Ok(Self {
            value,
            expires: now + PAIR_TTL,
        })
    }

    pub(crate) fn live(&self, now: Instant) -> Option<&str> {
        (now < self.expires).then_some(self.value.as_str())
    }

    pub(crate) fn remaining(&self, now: Instant) -> u64 {
        self.expires
            .saturating_duration_since(now)
            .as_millis()
            .div_ceil(1000) as u64
    }

    pub(crate) fn consume(code: &mut Option<Self>, answer: &str, now: Instant) -> bool {
        if code
            .as_ref()
            .and_then(|code| code.live(now))
            .is_some_and(|value| bool::from(value.as_bytes().ct_eq(answer.as_bytes())))
        {
            code.take();
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_code_is_case_sensitive_single_use_and_expires_at_five_minutes() {
        let now = Instant::now();
        let mut pair = Some(PairCode::generate(now).unwrap());
        let code = pair.as_ref().unwrap().live(now).unwrap().to_owned();
        assert_eq!(code.len(), 6);
        assert!(code.bytes().all(|byte| ALPHABET.contains(&byte)));
        assert!(!PairCode::consume(&mut pair, "wrong", now));
        assert!(PairCode::consume(
            &mut pair,
            &code,
            now + PAIR_TTL - Duration::from_millis(1)
        ));
        assert!(!PairCode::consume(&mut pair, &code, now));

        let pair_code = PairCode::generate(now).unwrap();
        let code = pair_code.live(now).unwrap().to_owned();
        let mut pair = Some(pair_code);
        assert!(!PairCode::consume(&mut pair, &code, now + PAIR_TTL));
    }
}
