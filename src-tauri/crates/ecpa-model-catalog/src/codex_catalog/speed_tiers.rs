use super::{first_array, optional_string};
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct ServiceTier {
    id: String,
    name: String,
    description: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeedTiers {
    services: Vec<ServiceTier>,
    default: Option<String>,
}

fn service_id(value: &str) -> &str {
    match value.trim() {
        "fast" => "priority",
        other => other,
    }
}

impl ServiceTier {
    fn parse(value: &Value) -> Option<Self> {
        let id = service_id(value.get("id")?.as_str()?);
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')) {
            return None;
        }
        Some(Self {
            id: id.into(),
            name: optional_string(value, &["name"])?,
            description: value.get("description")?.as_str()?.trim().into(),
        })
    }

    fn legacy(value: &Value) -> Option<Self> {
        let id = service_id(value.as_str()?);
        let (name, description) = match id {
            "priority" => ("Fast", "Faster responses, increased usage"),
            "ultrafast" => ("Ultrafast", "The fastest available responses for latency-sensitive work."),
            _ => return None,
        };
        Some(Self { id: id.into(), name: name.into(), description: description.into() })
    }
}

impl SpeedTiers {
    pub fn from_model(model: &Value) -> Option<Self> {
        let services = first_array(model, &["service_tiers", "serviceTiers"]);
        let raw = services.or_else(|| first_array(model, &["additional_speed_tiers", "additionalSpeedTiers"]))?;
        let parse = if services.is_some() { ServiceTier::parse } else { ServiceTier::legacy };
        let mut seen = HashSet::new();
        let services: Vec<_> = raw.iter().filter_map(parse).filter(|tier| seen.insert(tier.id.clone())).collect();
        if !raw.is_empty() && services.is_empty() { return None; }
        let default = optional_string(model, &["default_service_tier", "defaultServiceTier"])
            .map(|value| service_id(&value).to_string()).filter(|id| seen.contains(id));
        Some(Self { services, default })
    }

    pub fn is_empty(&self) -> bool { self.services.is_empty() }

    pub fn intersect(&mut self, other: &Self) {
        self.services.retain(|tier| other.services.iter().any(|candidate| candidate.id == tier.id));
        if self.default != other.default { self.default = None; }
    }

    pub(super) fn apply(&self, model: &mut Map<String, Value>) {
        let speeds: Vec<_> = self.services.iter().map(|tier| match tier.id.as_str() {
            "priority" => "fast",
            id => id,
        }).collect();
        model.insert("service_tiers".into(), json!(self.services));
        model.insert("additional_speed_tiers".into(), json!(speeds));
        model.insert("default_service_tier".into(), json!(self.default));
    }
}
