use tether_brains::{
    BrainConfigField, BrainConfigFieldKind, BrainConfigSnapshot, BrainConfigValue, BrainError,
    BrainManager,
};

pub(super) enum SavedFieldValue {
    Public(Option<BrainConfigValue>),
    Secret { configured: bool },
}

impl SavedFieldValue {
    pub(super) fn from_snapshot(field: &BrainConfigField, snapshot: &BrainConfigSnapshot) -> Self {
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
            Self::Public(Some(BrainConfigValue::Text(value))) => value.clone(),
            Self::Public(Some(BrainConfigValue::Port(port))) => port.to_string(),
            _ => String::new(),
        }
    }
}

pub(super) struct FieldChange {
    pub(super) field: BrainConfigField,
    value: Option<BrainConfigValue>,
}

impl FieldChange {
    pub(super) fn from_input(
        field: &BrainConfigField,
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
        } else if !field.secret && field.kind == BrainConfigFieldKind::Port {
            let invalid_port = || format!("{}须为 0–65535 的整数", field.label);
            if !trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(invalid_port());
            }
            Some(BrainConfigValue::Port(
                trimmed.parse().map_err(|_| invalid_port())?,
            ))
        } else {
            Some(BrainConfigValue::Text(input.into()))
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

    pub(super) fn clear(field: &BrainConfigField) -> Self {
        Self {
            field: field.clone(),
            value: None,
        }
    }

    pub(super) fn save(
        self,
        manager: &BrainManager,
        brain_id: &str,
    ) -> Result<SavedFieldValue, BrainError> {
        let saved = if self.field.secret {
            SavedFieldValue::Secret {
                configured: self.value.is_some(),
            }
        } else {
            SavedFieldValue::Public(self.value.clone().or_else(|| self.field.default.clone()))
        };
        manager.set_config_value(brain_id, &self.field.id, self.value)?;
        Ok(saved)
    }
}
