//! Permission tiers, enforced by the device core (A10). The agent
//! can ask; only the user's stored tiers decide. `Ask` in the
//! headless dev harness resolves to a refusal naming the missing
//! console; in the product it raises an authorization slip
//! (UI_DESIGN.md) and waits for the user.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Allow,
    Ask,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Exec,
    FileRead,
    FileWrite,
    Gui,
}

impl Capability {
    pub fn as_str(&self) -> &'static str {
        match self {
            Capability::Exec => "exec",
            Capability::FileRead => "file_read",
            Capability::FileWrite => "file_write",
            Capability::Gui => "gui",
        }
    }
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "exec" => Some(Capability::Exec),
            "file_read" => Some(Capability::FileRead),
            "file_write" => Some(Capability::FileWrite),
            "gui" => Some(Capability::Gui),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tiers {
    map: HashMap<Capability, Tier>,
}

impl Default for Tiers {
    /// Product defaults (DESIGN.md section 7): reads allowed,
    /// execution and writes ask first.
    fn default() -> Self {
        let mut map = HashMap::new();
        map.insert(Capability::FileRead, Tier::Allow);
        map.insert(Capability::Exec, Tier::Ask);
        map.insert(Capability::FileWrite, Tier::Ask);
        map.insert(Capability::Gui, Tier::Ask);
        Self { map }
    }
}

impl Tiers {
    pub fn get(&self, cap: Capability) -> Tier {
        self.map.get(&cap).copied().unwrap_or(Tier::Ask)
    }
    pub fn set(&mut self, cap: Capability, tier: Tier) {
        self.map.insert(cap, tier);
    }
    /// Gate a capability. Err carries the user-facing reason.
    pub fn check(&self, cap: Capability) -> Result<(), String> {
        match self.get(cap) {
            Tier::Allow => Ok(()),
            Tier::Never => Err(format!("refused: {cap:?} is set to Never on this PC")),
            Tier::Ask => Err(format!(
                "approval required: {cap:?} is set to Ask and no console decision was supplied"
            )),
        }
    }
}
