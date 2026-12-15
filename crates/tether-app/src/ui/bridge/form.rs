use tether_bots::{
    BotConfigField, BotConfigFieldKind, BotConfigSnapshot, BotConfigValue, BotError, BotManager,
};

pub(super) enum SavedFieldValue {
    Public(Option<BotConfigValue>),
    Secret { configured: bool },
}

impl SavedFieldValue {
    pub(super) fn from_snapshot(field: &BotConfigField, snapshot: &BotConfigSnapshot) -> Self {
        if field.secret {
            Self::Secret {
                configured: snapshot.configured_secrets.contains(field.id.as_ref()),
            }
        } else {
            Self::Public(snapshot.values.get(field.id.as_ref()).cloned())
        }
    }

    pub(super) fn placeholder(&self) -> &'static str {
        if matches!(self, Self::Secret { configured: true }) {
            "••••••••••••"
        } else {
            ""
        }
    }

    pub(super) fn input_text(&self) -> String {
        match self {
            Self::Public(Some(BotConfigValue::Text(value))) => value.clone(),
            Self::Public(Some(BotConfigValue::Port(port))) => port.to_string(),
            _ => String::new(),
        }
    }
}

pub(super) struct FieldChange {
    pub(super) field: BotConfigField,
    value: Option<BotConfigValue>,
}

impl FieldChange {
    pub(super) fn from_input(
        field: &BotConfigField,
        saved: &SavedFieldValue,
        input: &str,
    ) -> Result<Option<Self>, String> {
        let trimmed = input.trim();
        let value = if trimmed.is_empty() {
            if field.secret {
                return Ok(None);
            }
            if field.required && field.default.is_none() {
                return Err(format!("请填写{}", field.label));
            }
            None
        } else if !field.secret && field.kind == BotConfigFieldKind::Port {
            let invalid_port = || format!("{}须为 0–65535 的整数", field.label);
            if !trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(invalid_port());
            }
            Some(BotConfigValue::Port(
                trimmed.parse().map_err(|_| invalid_port())?,
            ))
        } else {
            Some(BotConfigValue::Text(input.into()))
        };
        if matches!(saved, SavedFieldValue::Public(current)
            if current.as_ref() == value.as_ref().or(field.default.as_ref()))
        {
            return Ok(None);
        }
        Ok(Some(Self {
            field: field.clone(),
            value,
        }))
    }

    pub(super) fn clear(field: &BotConfigField) -> Self {
        Self {
            field: field.clone(),
            value: None,
        }
    }

    pub(super) fn save(
        self,
        manager: &BotManager,
        bot_id: &str,
    ) -> Result<SavedFieldValue, BotError> {
        let saved = if self.field.secret {
            SavedFieldValue::Secret {
                configured: self.value.is_some(),
            }
        } else {
            SavedFieldValue::Public(self.value.clone().or_else(|| self.field.default.clone()))
        };
        manager.set_config_value(bot_id, &self.field.id, self.value)?;
        Ok(saved)
    }
}
