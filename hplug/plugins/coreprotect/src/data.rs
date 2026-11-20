use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Actor {
    pub name: String,
    pub uuid: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Block {
    pub state: String,
    pub nbt: Option<String>,
}
impl Block {
    pub fn air() -> Self {
        Self {
            state: "minecraft:air".into(),
            nbt: None,
        }
    }
    pub fn material(&self) -> &str {
        self.state.split('[').next().unwrap_or(&self.state)
    }
    pub fn is_air(&self) -> bool {
        matches!(
            self.material(),
            "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"
        )
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Change {
    Block {
        before: Block,
        after: Block,
    },
    Container {
        slot: usize,
        before: Option<String>,
        after: Option<String>,
    },
    /// Legacy container records store a quantity, without a slot snapshot.
    ContainerDelta {
        material: String,
        amount: u32,
        added: bool,
        #[serde(default)]
        stack: Option<String>,
    },
    ContainerInventory {
        before: Vec<Option<String>>,
        after: Vec<Option<String>>,
    },
    PlayerInventory {
        uuid: String,
        ender: bool,
        before: Vec<Option<String>>,
        after: Vec<Option<String>>,
    },
    PlayerInventoryPair {
        uuid: String,
        before: Vec<Option<String>>,
        after: Vec<Option<String>>,
        ender_before: Vec<Option<String>>,
        ender_after: Vec<Option<String>>,
    },
    Entity {
        #[serde(default)]
        placed: bool,
        kind: String,
        uuid: String,
        nbt: String,
    },
    Chat(String),
    Command(String),
    Session(bool),
    Sign {
        front: bool,
        lines: Vec<String>,
    },
    Interaction(String),
    Item {
        added: bool,
        stack: String,
        amount: u32,
    },
    EnderTransfer {
        withdrawn: bool,
        stack: String,
        amount: u32,
    },
    Username {
        old: String,
        new: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub time: i64,
    pub actor: Actor,
    pub world: String,
    pub pos: [i32; 3],
    pub change: Change,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Record {
    pub source: usize,
    pub table: String,
    pub rowid: i64,
    pub change_id: Option<i64>,
    pub time: i64,
    pub actor: String,
    #[serde(default)]
    pub actor_uuid: Option<String>,
    pub world: String,
    pub pos: [i32; 3],
    pub action: i64,
    pub material: String,
    pub detail: String,
    pub rolled_back: i64,
    pub change: Option<Change>,
    /// Uninterpreted Java metadata must never silently become an empty inventory or default entity.
    pub opaque_metadata: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Step {
    pub record: Record,
    pub reverse: bool,
    #[serde(default)]
    pub mark_rolled: Option<bool>,
    #[serde(default = "default_rollback_bit")]
    pub rollback_bit: i64,
}
fn default_rollback_bit() -> i64 {
    1
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Applied {
    pub step: Step,
    /// Snapshot of what actually changed, used for precise undo after conflict checks.
    pub before: Change,
    pub after: Change,
}
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
pub fn material(s: &str) -> String {
    let s = s.trim().to_ascii_lowercase();
    if s.contains(':') {
        s
    } else {
        format!("minecraft:{s}")
    }
}
pub fn world_alias(s: &str) -> &str {
    match s {
        "minecraft:overworld" => "world",
        "minecraft:the_nether" => "world_nether",
        "minecraft:the_end" => "world_the_end",
        _ => s,
    }
}
pub fn dimension(s: &str) -> &str {
    match s {
        "world" => "minecraft:overworld",
        "world_nether" => "minecraft:the_nether",
        "world_the_end" => "minecraft:the_end",
        _ => s,
    }
}

impl Change {
    /// Approximate owned payload allocation size without serialization.
    pub fn bytes(&self) -> usize {
        let strings = |v: &[Option<String>]| {
            v.iter()
                .filter_map(Option::as_ref)
                .map(String::len)
                .sum::<usize>()
        };
        match self {
            Change::Block { before, after } => {
                before.state.len()
                    + after.state.len()
                    + before.nbt.as_ref().map_or(0, String::len)
                    + after.nbt.as_ref().map_or(0, String::len)
            }
            Change::Container { before, after, .. } => {
                before.as_ref().map_or(0, String::len) + after.as_ref().map_or(0, String::len)
            }
            Change::ContainerInventory { before, after }
            | Change::PlayerInventory { before, after, .. } => {
                strings(before)
                    + strings(after)
                    + (before.len() + after.len()) * std::mem::size_of::<Option<String>>()
            }
            Change::PlayerInventoryPair {
                uuid,
                before,
                after,
                ender_before,
                ender_after,
            } => {
                uuid.len()
                    + [before, after, ender_before, ender_after]
                        .iter()
                        .map(|v| strings(v) + v.len() * std::mem::size_of::<Option<String>>())
                        .sum::<usize>()
            }
            Change::ContainerDelta {
                material, stack, ..
            } => material.len() + stack.as_ref().map_or(0, String::len),
            Change::Entity {
                kind, uuid, nbt, ..
            } => kind.len() + uuid.len() + nbt.len(),
            Change::Chat(s) | Change::Command(s) | Change::Interaction(s) => s.len(),
            Change::Sign { lines, .. } => {
                lines.iter().map(String::len).sum::<usize>()
                    + lines.len() * std::mem::size_of::<String>()
            }
            Change::Item { stack, .. } | Change::EnderTransfer { stack, .. } => stack.len(),
            Change::Username { old, new } => old.len() + new.len(),
            Change::Session(_) => 0,
        }
    }
}
impl Entry {
    pub fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.actor.name.len()
            + self.actor.uuid.as_ref().map_or(0, String::len)
            + self.world.len()
            + self.change.bytes()
    }
}
