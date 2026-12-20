//! The real chests and inventories behind a shop. The linked chests are the only stock and the only till: the
//! store's `contents` are a picture of them for menus, never a source of items (as the Paper plugin, which re-read
//! a loaded chest before every trade).

use hplug::{Ctx, ItemStack};

use super::ChestPos;

/// Main inventory slots (Bukkit `getStorageContents`): where payment is taken from and goods are put.
pub const STORAGE: usize = 36;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChestError {
    /// Its dimension or chunk isn't loaded (either half of a double chest): nothing can be read or written.
    Unavailable,
    /// No chest block stands there any more.
    Gone,
}

struct State {
    name: String,
    facing: [i32; 2],
    half: String,
}

fn chest_state(ctx: &mut Ctx, dim: &str, pos: [i32; 3]) -> Result<State, ChestError> {
    let level = ctx.host.level(dim).ok_or(ChestError::Unavailable)?;
    let text = ctx
        .host
        .level_block_state(level, pos)
        .ok_or(ChestError::Unavailable)?;
    let (name, props) = text.split_once('[').unwrap_or((&text, ""));
    if name != "minecraft:chest" && name != "minecraft:trapped_chest" {
        return Err(ChestError::Gone);
    }
    let prop = |key: &str| {
        props
            .trim_end_matches(']')
            .split(',')
            .filter_map(|p| p.split_once('='))
            .find(|p| p.0 == key)
            .map(|p| p.1)
    };
    let facing = match prop("facing") {
        Some("north") => [0, -1],
        Some("south") => [0, 1],
        Some("west") => [-1, 0],
        _ => [1, 0],
    };
    Ok(State {
        name: name.to_string(),
        facing,
        half: prop("type").unwrap_or("single").to_string(),
    })
}

/// The blocks that make up the chest at `pos`: itself, or both halves of a double chest, the right half first (the
/// order of the double chest's slots, as `ChestBlock.combine`).
pub fn chest_blocks(ctx: &mut Ctx, dim: &str, pos: [i32; 3]) -> Result<Vec<[i32; 3]>, ChestError> {
    let own = chest_state(ctx, dim, pos)?;
    // `ChestBlock.getConnectedDirection`: a left half joins clockwise from its facing, a right half the other way.
    let [fx, fz] = own.facing;
    let (step, other_half) = match own.half.as_str() {
        "left" => ([-fz, fx], "right"),
        "right" => ([fz, -fx], "left"),
        _ => return Ok(vec![pos]),
    };
    let at = [pos[0] + step[0], pos[1], pos[2] + step[1]];
    match chest_state(ctx, dim, at) {
        Ok(o) if o.name == own.name && o.facing == own.facing && o.half == other_half => {
            Ok(if own.half == "right" {
                vec![pos, at]
            } else {
                vec![at, pos]
            })
        }
        Err(ChestError::Unavailable) => Err(ChestError::Unavailable),
        _ => Ok(vec![pos]),
    }
}

/// One physical chest block taking part in a trade, as it was and as it is to be.
pub struct Block {
    pub dim: String,
    pub pos: [i32; 3],
    pub before: Vec<Option<ItemStack>>,
    pub after: Vec<Option<ItemStack>>,
}

/// Every block of one trade, each once: two links to one double chest share their slots.
#[derive(Default)]
pub struct Books {
    pub blocks: Vec<Block>,
}

impl Books {
    /// Reads the linked chest, both halves of a double one: the indices of its blocks.
    pub fn open(&mut self, ctx: &mut Ctx, chest: &ChestPos) -> Result<Vec<usize>, ChestError> {
        let mut out = Vec::new();
        for pos in chest_blocks(ctx, &chest.dim, [chest.x, chest.y, chest.z])? {
            if let Some(i) = self
                .blocks
                .iter()
                .position(|b| b.dim == chest.dim && b.pos == pos)
            {
                out.push(i);
                continue;
            }
            let slots = ctx
                .host
                .audit_container(&chest.dim, pos)
                .ok_or(ChestError::Unavailable)?;
            out.push(self.blocks.len());
            self.blocks.push(Block {
                dim: chest.dim.clone(),
                pos,
                before: slots.clone(),
                after: slots,
            });
        }
        Ok(out)
    }

    /// Writes every changed chest and then the buyer's inventory, each only if it still holds what was read. One
    /// that doesn't puts back what was already written, so a trade happens whole or not at all.
    pub fn commit(
        &self,
        ctx: &mut Ctx,
        buyer: u128,
        before: &[Option<ItemStack>],
        after: &[Option<ItemStack>],
    ) -> bool {
        let changed: Vec<&Block> = self.blocks.iter().filter(|b| b.before != b.after).collect();
        let mut written = 0;
        for b in &changed {
            if !ctx
                .host
                .audit_replace_container(&b.dim, b.pos, &b.before, &b.after)
            {
                break;
            }
            written += 1;
        }
        if written == changed.len()
            && matches!(
                ctx.host
                    .audit_replace_player_inventory(buyer, false, before, after),
                Ok(true)
            )
        {
            return true;
        }
        for b in &changed[..written] {
            if !ctx
                .host
                .audit_replace_container(&b.dim, b.pos, &b.after, &b.before)
            {
                ctx.log(format!(
                    "could not put back the chest at {:?} in {} after a failed trade",
                    b.pos, b.dim
                ));
            }
        }
        false
    }
}

/// Bukkit `ItemStack.isSimilar`: the same item with the same components, whatever the count.
pub fn similar(a: &ItemStack, b: &ItemStack) -> bool {
    let mut a = a.clone();
    a.count = b.count;
    a == *b
}

/// The most of `stack` one slot holds: its `max_stack_size` component, else the item's own.
pub fn stack_limit(ctx: &mut Ctx, stack: &ItemStack) -> u32 {
    let own = hplug::item_to_snbt(stack)
        .split_once("max_stack_size\":")
        .and_then(|(_, rest)| {
            rest.trim_start()
                .split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse()
                .ok()
        });
    own.or_else(|| ctx.host.max_stack_size(&stack.item))
        .unwrap_or(1)
        .max(1)
}

pub fn count(slots: &[Option<ItemStack>], like: &ItemStack) -> u64 {
    slots
        .iter()
        .flatten()
        .filter(|s| similar(s, like))
        .map(|s| u64::from(s.count))
        .sum()
}

/// Takes up to `amount` items like `like`, in slot order; what is still wanted.
pub fn remove(slots: &mut [Option<ItemStack>], like: &ItemStack, mut amount: u32) -> u32 {
    for slot in slots {
        if amount == 0 {
            break;
        }
        if let Some(s) = slot
            && similar(s, like)
        {
            let n = s.count.min(amount);
            s.count -= n;
            amount -= n;
            if s.count == 0 {
                *slot = None;
            }
        }
    }
    amount
}

/// Puts up to `amount` of `like` into equal stacks, then into empty slots; what did not fit.
pub fn add(slots: &mut [Option<ItemStack>], like: &ItemStack, mut amount: u32, limit: u32) -> u32 {
    for s in slots.iter_mut().flatten() {
        if similar(s, like) {
            let n = limit.saturating_sub(s.count).min(amount);
            s.count += n;
            amount -= n;
        }
    }
    for slot in slots.iter_mut().filter(|s| s.is_none()) {
        if amount == 0 {
            break;
        }
        let mut s = like.clone();
        s.count = limit.min(amount);
        amount -= s.count;
        *slot = Some(s);
    }
    amount
}
