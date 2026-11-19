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
    },
    ContainerInventory {
        before: Vec<Option<String>>,
        after: Vec<Option<String>>,
    },
    Entity {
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
