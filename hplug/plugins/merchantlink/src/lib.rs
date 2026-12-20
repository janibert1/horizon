//! Port of nl.jdries.merchantlink.MerchantLinkPlugin (Paper, Java):
//! Player-run merchant shops: stationary invulnerable villager owned by player,
//! linked to physical supply and return chests, with barter pricing, chest protection,
//! full trade simulation with rollback, and server chest GUI.
#![allow(unused_imports, unused_variables, dead_code)]
use hplug::{Action, Ctx, Damage, ItemStack, Message, Nbt, NbtCompound, Plugin, json};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;

mod trade;
use trade::{Books, ChestError, STORAGE};

const PREFIX: &str = "§6[MerchantLink] §r";
const MAX_CHEST_SLOTS: usize = 27;
/// The Paper plugin's permission, on for everyone unless a permissions plugin takes it away.
const PERMISSION: &str = "merchantlink.use";

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct StoredPos {
    pub dim: String,
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ChestPos {
    pub dim: String,
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LinkKind {
    Supply,
    Return,
}

impl LinkKind {
    pub fn display(&self) -> &'static str {
        match self {
            LinkKind::Supply => "Supply",
            LinkKind::Return => "Return",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct StoredItem {
    pub item: String,
    pub count: u32,
    /// Full saved ItemStack when it has components. Never flatten this to a material.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snbt: Option<String>,
    /// Original physical inventory slot (migration preserves gaps and double-chest size).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<usize>,
}

impl StoredItem {
    fn stack(&self) -> Option<ItemStack> {
        let mut stack = match self.snbt.as_deref() {
            Some(text) => hplug::item_from_snbt(text)?,
            None => ItemStack::new(&self.item, self.count),
        };
        stack.count = self.count;
        Some(stack)
    }

    fn of(stack: &ItemStack, slot: Option<usize>) -> Self {
        let plain = stack.damage == 0 && stack.extra.is_none();
        StoredItem {
            item: stack.item.to_string(),
            count: stack.count,
            snbt: (!plain).then(|| hplug::item_to_snbt(stack)),
            slot,
        }
    }
}

fn default_chest_size() -> usize {
    MAX_CHEST_SLOTS
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct StoredChest {
    pub pos: ChestPos,
    pub kind: LinkKind,
    #[serde(default)]
    pub contents: Vec<StoredItem>,
    #[serde(default = "default_chest_size")]
    pub size: usize,
    #[serde(default)]
    pub slot_index: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct StoredListing {
    pub item_key: String,
    pub product: StoredItem,
    pub cost: Option<StoredItem>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct MerchantProfile {
    pub owner_uuid: String,
    pub owner_name: String,
    #[serde(default)]
    pub merchant_uuid: Option<String>,
    pub merchant_pos: Option<StoredPos>,
    #[serde(default)]
    pub supply_chests: Vec<StoredChest>,
    pub return_chest: Option<StoredChest>,
    #[serde(default)]
    pub listings: HashMap<String, StoredListing>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub profiles: HashMap<String, MerchantProfile>,
}

#[derive(Clone, Debug)]
pub enum MenuKind {
    Shop {
        owner_uuid: String,
        listing_keys: Vec<String>,
    },
    Manage {
        owner_uuid: String,
        listing_keys: Vec<String>,
    },
}

#[derive(Clone, Debug)]
pub struct OpenSession {
    pub window_id: i32,
    pub kind: MenuKind,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static PENDING_LINKS: Mutex<Option<HashMap<u128, LinkKind>>> = Mutex::new(None);
static OPEN_MENUS: Mutex<Option<HashMap<u128, OpenSession>>> = Mutex::new(None);

fn pending_links() -> std::sync::MutexGuard<'static, Option<HashMap<u128, LinkKind>>> {
    let mut g = PENDING_LINKS.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        *g = Some(HashMap::new());
    }
    g
}

fn open_menus() -> std::sync::MutexGuard<'static, Option<HashMap<u128, OpenSession>>> {
    let mut g = OPEN_MENUS.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        *g = Some(HashMap::new());
    }
    g
}

fn uuid_key(uuid: u128) -> String {
    format!("{uuid:032x}")
}

fn with_state<R>(ctx: &Ctx, f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        *g = Some(
            ctx.get("state")
                .and_then(|v| json::from_value(v).ok())
                .unwrap_or_default(),
        );
    }
    f(g.as_mut().unwrap())
}

fn save_state(ctx: &mut Ctx) {
    let val = STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|s| json::to_value(s).unwrap_or_default());
    if let Some(v) = val {
        let _ = ctx.set("state", v);
    }
}

fn get_profile<'a>(state: &'a mut State, uuid: u128, name: &str) -> &'a mut MerchantProfile {
    let k = uuid_key(uuid);
    state
        .profiles
        .entry(k.clone())
        .or_insert_with(|| MerchantProfile {
            owner_uuid: k,
            owner_name: name.to_string(),
            merchant_uuid: None,
            merchant_pos: None,
            supply_chests: vec![],
            return_chest: None,
            listings: HashMap::new(),
        })
}

fn find_profile_by_name_or_uuid<'a>(
    state: &'a mut State,
    identifier: &str,
) -> Option<&'a mut MerchantProfile> {
    let lower = identifier.to_lowercase();
    let clean_uuid = lower.replace('-', "");
    state
        .profiles
        .values_mut()
        .find(|p| p.owner_uuid == clean_uuid || p.owner_name.eq_ignore_ascii_case(&lower))
}

/// The listing of exactly this stack's item and components.
fn listing_like(profile: &MerchantProfile, stack: &ItemStack) -> bool {
    profile
        .listings
        .values()
        .any(|l| l.product.stack().is_some_and(|p| trade::similar(&p, stack)))
}

/// Everything in a supply chest is listed (unpriced until its owner prices it), as the Paper plugin.
fn absorb_listings(profile: &mut MerchantProfile) {
    let stored: Vec<StoredItem> = profile
        .supply_chests
        .iter()
        .flat_map(|c| c.contents.clone())
        .collect();
    for item in stored {
        let Some(mut stack) = item.stack() else {
            continue;
        };
        stack.count = 1;
        if listing_like(profile, &stack) {
            continue;
        }
        // the bare item id stays the plain item's: `/ml price <item>` must never reach an enchanted one by accident
        let product = StoredItem::of(&stack, None);
        let mut key = item.item.clone();
        let mut n = 1;
        while product.snbt.is_some() && n == 1 || profile.listings.contains_key(&key) {
            n += 1;
            key = format!("{}#{n}", item.item);
        }
        profile.listings.insert(
            key.clone(),
            StoredListing {
                item_key: key,
                product,
                cost: None,
            },
        );
    }
}

/// The picture of one linked chest from the chest itself; kept as it was while the chest can't be read.
fn picture(ctx: &mut Ctx, chest: &mut StoredChest) {
    let mut books = Books::default();
    let Ok(blocks) = books.open(ctx, &chest.pos) else {
        return;
    };
    let slots: Vec<&Option<ItemStack>> = blocks
        .iter()
        .flat_map(|&i| &books.blocks[i].before)
        .collect();
    chest.size = slots.len();
    chest.contents = slots
        .iter()
        .enumerate()
        .filter_map(|(slot, s)| s.as_ref().map(|s| StoredItem::of(s, Some(slot))))
        .collect();
}

/// Re-reads a shop's chests (the Paper plugin's `refreshLinkedChests`) and lists what is new in them.
fn refresh_profile(ctx: &mut Ctx, owner_uuid: &str) {
    let Some(old) = with_state(ctx, |s| s.profiles.get(owner_uuid).cloned()) else {
        return;
    };
    let mut new = old.clone();
    for chest in new
        .supply_chests
        .iter_mut()
        .chain(new.return_chest.iter_mut())
    {
        picture(ctx, chest);
    }
    absorb_listings(&mut new);
    if new != old {
        with_state(ctx, |s| s.profiles.insert(owner_uuid.to_string(), new));
        save_state(ctx);
    }
}

/// The listing a `/ml buy` names: its key, else the only priced listing of that item.
fn named_listing<'a>(
    profile: &'a MerchantProfile,
    name: &str,
) -> Result<&'a StoredListing, String> {
    if let Some(l) = profile.listings.get(name) {
        return Ok(l);
    }
    let of_item: Vec<&StoredListing> = profile
        .listings
        .values()
        .filter(|l| l.product.item == name)
        .collect();
    let priced: Vec<&StoredListing> = of_item
        .iter()
        .copied()
        .filter(|l| l.cost.is_some())
        .collect();
    match (priced.as_slice(), of_item.first()) {
        ([one], _) => Ok(one),
        ([], Some(unpriced)) => Ok(unpriced),
        ([], None) => Err(format!("No listing found for '{name}'.")),
        _ => Err(format!(
            "Several listings sell {name}: buy it from the merchant's shop window."
        )),
    }
}

/// One trade against the real chests and the buyer's real inventory: all of it happens, or nothing. Runs from a
/// tick (`run_later`), where no player's state is swapped in.
fn perform_purchase(
    ctx: &mut Ctx,
    buyer_uuid: u128,
    owner_uuid: &str,
    item_or_key: &str,
    quantity: u32,
) -> Result<String, String> {
    if quantity == 0 {
        return Err("Quantity must be greater than zero.".into());
    }
    let (listing, supplies, till) = with_state(ctx, |s| {
        let prof = s
            .profiles
            .get(owner_uuid)
            .ok_or("Merchant profile not found.")?;
        let till = prof
            .return_chest
            .as_ref()
            .ok_or("This merchant has no return chest configured.")?;
        let listing = named_listing(prof, item_or_key)?.clone();
        let supplies: Vec<ChestPos> = prof.supply_chests.iter().map(|c| c.pos.clone()).collect();
        Ok::<_, String>((listing, supplies, till.pos.clone()))
    })?;
    let cost = listing
        .cost
        .as_ref()
        .ok_or("This listing has no barter price set.")?;
    let (Some(product), Some(cost)) = (listing.product.stack(), cost.stack()) else {
        return Err("This listing's items cannot be read, so it cannot be traded.".into());
    };
    if product.count == 0 || cost.count == 0 {
        return Err("This listing has an invalid price.".into());
    }
    let (Some(total_product), Some(total_cost)) = (
        product.count.checked_mul(quantity),
        cost.count.checked_mul(quantity),
    ) else {
        return Err("Bulk trade amount is too large.".into());
    };
    let product_item = product.item.to_string();
    let cost_item = cost.item.to_string();

    let mut books = Books::default();
    let mut stock = Vec::new();
    let mut unreadable = false;
    for pos in &supplies {
        match books.open(ctx, pos) {
            Ok(blocks) => stock.extend(
                blocks
                    .into_iter()
                    .filter(|i| !stock.contains(i))
                    .collect::<Vec<_>>(),
            ),
            Err(e) => unreadable |= e == ChestError::Unavailable,
        }
    }
    let available: u64 = stock
        .iter()
        .map(|&i| trade::count(&books.blocks[i].before, &product))
        .sum();
    if available < u64::from(total_product) {
        let why = if unreadable {
            " A supply chest is not loaded."
        } else {
            ""
        };
        return Err(format!(
            "Insufficient stock for bulk purchase ({available}/{total_product} available).{why}"
        ));
    }
    let till = books.open(ctx, &till).map_err(|e| match e {
        ChestError::Unavailable => {
            "The return chest is not loaded, so nothing can be paid into it.".to_string()
        }
        ChestError::Gone => "This merchant's return chest is gone.".to_string(),
    })?;

    let (before, _) = ctx.host.player_inventory(buyer_uuid, false)?;
    let mut after = before.clone();
    if before.len() < STORAGE || trade::count(&before[..STORAGE], &cost) < u64::from(total_cost) {
        return Err("You do not have the required barter items.".into());
    }
    trade::remove(&mut after[..STORAGE], &cost, total_cost);

    let mut wanted = total_product;
    for &i in &stock {
        wanted = trade::remove(&mut books.blocks[i].after, &product, wanted);
    }
    let cost_limit = trade::stack_limit(ctx, &cost);
    let mut unpaid = total_cost;
    for &i in &till {
        unpaid = trade::add(&mut books.blocks[i].after, &cost, unpaid, cost_limit);
    }
    if unpaid > 0 {
        return Err("Return chest cannot hold payment for that bulk purchase.".into());
    }
    let product_limit = trade::stack_limit(ctx, &product);
    if trade::add(
        &mut after[..STORAGE],
        &product,
        total_product,
        product_limit,
    ) > 0
    {
        return Err("You do not have enough inventory space.".into());
    }

    if wanted > 0 || !books.commit(ctx, buyer_uuid, &before, &after) {
        return Err(
            "Trade failed while applying inventory changes (nothing was exchanged).".into(),
        );
    }
    refresh_profile(ctx, owner_uuid);

    Ok(format!(
        "Purchased {total_product}x {product_item} for {total_cost}x {cost_item}."
    ))
}

/// Trades at the next tick: inside a command or a click the engine holds the buyer's state, and their inventory
/// can't be replaced there.
fn queue_purchase(ctx: &mut Ctx, buyer: u128, owner_uuid: String, key: String, quantity: u32) {
    ctx.run_later(1, move |ctx| {
        match perform_purchase(ctx, buyer, &owner_uuid, &key, quantity) {
            Ok(msg) => ctx.tell(buyer, format!("{PREFIX}{msg}")),
            Err(err) => ctx.tell(buyer, format!("{PREFIX}§c{err}")),
        };
        refresh_shop_menu(ctx, buyer, &owner_uuid);
    });
}

/// The items of a shop menu the buyer still has open.
fn refresh_shop_menu(ctx: &mut Ctx, buyer: u128, owner_uuid: &str) {
    let keys = match open_menus().as_ref().and_then(|m| m.get(&buyer)) {
        Some(OpenSession {
            kind:
                MenuKind::Shop {
                    owner_uuid: o,
                    listing_keys,
                },
            ..
        }) if o == owner_uuid => listing_keys.clone(),
        _ => return,
    };
    let items = with_state(ctx, |s| {
        let prof = s.profiles.get(owner_uuid)?;
        let mut items: Vec<Option<ItemStack>> = keys
            .iter()
            .map(|k| prof.listings.get(k).and_then(|l| l.product.stack()))
            .collect();
        items.resize(54, None);
        Some(items)
    });
    if let Some(items) = items {
        ctx.host.set_menu_items(buyer, items);
    }
}

/// The linked chest at `pos`, or whose double chest's other half is there: (owner, kind, supply index).
fn linked_at(ctx: &mut Ctx, dim: &str, pos: [i32; 3]) -> Option<(String, LinkKind, usize)> {
    let here = trade::chest_blocks(ctx, dim, pos).unwrap_or_else(|_| vec![pos]);
    with_state(ctx, |s| {
        // the block itself first, then its other half
        for at in std::iter::once(pos).chain(here) {
            let is = |c: &StoredChest| c.pos.dim == dim && [c.pos.x, c.pos.y, c.pos.z] == at;
            for (owner, prof) in &s.profiles {
                if let Some(i) = prof.supply_chests.iter().position(&is) {
                    return Some((owner.clone(), LinkKind::Supply, i));
                }
                if prof.return_chest.as_ref().is_some_and(&is) {
                    return Some((owner.clone(), LinkKind::Return, 0));
                }
            }
        }
        None
    })
}

fn open_shop_gui(ctx: &mut Ctx, customer_uuid: u128, owner_uuid: &str) -> Option<i32> {
    refresh_profile(ctx, owner_uuid);
    let (title_text, items, keys) = with_state(ctx, |s| {
        let prof = s.profiles.get(owner_uuid)?;
        let title = format!("{}'s Merchant", prof.owner_name);
        let mut display_items: Vec<Option<ItemStack>> = Vec::with_capacity(54);
        let mut keys: Vec<String> = Vec::new();

        let mut sorted_listings: Vec<&StoredListing> = prof.listings.values().collect();
        sorted_listings.sort_by(|a, b| a.product.item.cmp(&b.product.item));

        for listing in sorted_listings {
            if listing.cost.is_some() {
                keys.push(listing.item_key.clone());
                display_items.push(listing.product.stack());
            }
        }
        while display_items.len() < 54 {
            display_items.push(None);
        }
        Some((title, display_items, keys))
    })?;

    let win_opt = ctx
        .host
        .open_menu(customer_uuid, 6, Message::literal(&title_text), items);
    if let Some(w) = win_opt {
        open_menus().as_mut().unwrap().insert(
            customer_uuid,
            OpenSession {
                window_id: w,
                kind: MenuKind::Shop {
                    owner_uuid: owner_uuid.to_string(),
                    listing_keys: keys,
                },
            },
        );
    }
    win_opt
}

fn open_manage_gui(ctx: &mut Ctx, owner_uuid: u128) -> Option<i32> {
    refresh_profile(ctx, &uuid_key(owner_uuid));
    let (items, keys) = with_state(ctx, |s| {
        let k = uuid_key(owner_uuid);
        let prof = s.profiles.get(&k)?;
        let mut display_items: Vec<Option<ItemStack>> = Vec::with_capacity(54);
        for _ in 0..54 {
            display_items.push(None);
        }

        // Slot 10: Supply chest 1
        if !prof.supply_chests.is_empty() {
            display_items[10] = Some(ItemStack::new("minecraft:chest", 1));
        }
        // Slot 12: Supply chest 2
        if prof.supply_chests.len() > 1 {
            display_items[12] = Some(ItemStack::new("minecraft:chest", 2));
        }
        // Slot 14: Return chest
        if prof.return_chest.is_some() {
            display_items[14] = Some(ItemStack::new("minecraft:ender_chest", 1));
        }
        // Slot 16: Remove merchant villager
        if prof.merchant_pos.is_some() {
            display_items[16] = Some(ItemStack::new("minecraft:villager_spawn_egg", 1));
        }

        let mut sorted_listings: Vec<&StoredListing> = prof.listings.values().collect();
        sorted_listings.sort_by(|a, b| a.product.item.cmp(&b.product.item));
        let mut keys = Vec::new();
        for (i, listing) in sorted_listings.into_iter().enumerate().take(27) {
            keys.push(listing.item_key.clone());
            display_items[27 + i] = listing.product.stack();
        }

        Some((display_items, keys))
    })?;

    let win_opt = ctx.host.open_menu(
        owner_uuid,
        6,
        Message::literal("MerchantLink Manage"),
        items,
    );
    if let Some(w) = win_opt {
        open_menus().as_mut().unwrap().insert(
            owner_uuid,
            OpenSession {
                window_id: w,
                kind: MenuKind::Manage {
                    owner_uuid: uuid_key(owner_uuid),
                    listing_keys: keys,
                },
            },
        );
    }
    win_opt
}

fn handle_menu_click_event(
    ctx: &mut Ctx,
    clicker_uuid: u128,
    window: i32,
    slot: i32,
    button: i32,
    mode: i32,
) {
    let session = {
        let menus = open_menus();
        menus.as_ref().unwrap().get(&clicker_uuid).cloned()
    };

    let Some(session) = session else { return };
    if session.window_id != window {
        return;
    }

    match session.kind {
        MenuKind::Shop {
            owner_uuid,
            listing_keys,
        } => {
            if slot < 0 || (slot as usize) >= listing_keys.len() {
                return;
            }
            // Left, right and shift clicks buy, as the Paper plugin; the drop key, number keys, drags and
            // double clicks are not orders.
            let quantity = match (mode, button) {
                (0, 0) => 1,
                (0, 1) => 8,
                (1, _) => 64,
                _ => return,
            };
            queue_purchase(
                ctx,
                clicker_uuid,
                owner_uuid,
                listing_keys[slot as usize].clone(),
                quantity,
            );
        }
        MenuKind::Manage {
            owner_uuid,
            listing_keys,
        } => {
            if slot == 10 {
                // Unlink supply chest 1
                with_state(ctx, |s| {
                    if let Some(p) = s.profiles.get_mut(&owner_uuid)
                        && !p.supply_chests.is_empty()
                    {
                        p.supply_chests.remove(0);
                    }
                });
                save_state(ctx);
                ctx.tell(clicker_uuid, format!("{PREFIX}Supply chest 1 unlinked."));
                open_manage_gui(ctx, clicker_uuid);
            } else if slot == 12 {
                // Unlink supply chest 2
                with_state(ctx, |s| {
                    if let Some(p) = s.profiles.get_mut(&owner_uuid)
                        && p.supply_chests.len() > 1
                    {
                        p.supply_chests.remove(1);
                    }
                });
                save_state(ctx);
                ctx.tell(clicker_uuid, format!("{PREFIX}Supply chest 2 unlinked."));
                open_manage_gui(ctx, clicker_uuid);
            } else if slot == 14 {
                // Unlink return chest
                with_state(ctx, |s| {
                    if let Some(p) = s.profiles.get_mut(&owner_uuid) {
                        p.return_chest = None;
                    }
                });
                save_state(ctx);
                ctx.tell(clicker_uuid, format!("{PREFIX}Return chest unlinked."));
                open_manage_gui(ctx, clicker_uuid);
            } else if slot == 16 {
                // Remove merchant
                remove_merchant(ctx, &owner_uuid);
                ctx.tell(clicker_uuid, format!("{PREFIX}Merchant removed."));
                ctx.host.close_menu(clicker_uuid);
            } else if slot >= 27 {
                let idx = (slot - 27) as usize;
                if idx < listing_keys.len() {
                    let key = &listing_keys[idx];
                    if mode == 4 {
                        // Drop key (Q) -> delete listing
                        with_state(ctx, |s| {
                            if let Some(p) = s.profiles.get_mut(&owner_uuid) {
                                p.listings.remove(key);
                            }
                        });
                        save_state(ctx);
                        ctx.tell(clicker_uuid, format!("{PREFIX}Listing removed."));
                        open_manage_gui(ctx, clicker_uuid);
                    } else {
                        let item = with_state(ctx, |s| {
                            s.profiles
                                .get(&owner_uuid)
                                .and_then(|p| p.listings.get(key))
                                .map(|l| l.product.item.clone())
                        });
                        let item = item.unwrap_or_else(|| key.clone());
                        ctx.tell(clicker_uuid, format!("{PREFIX}Set price for {item} with /ml price {item} <cost_item> <cost_count>"));
                    }
                }
            }
        }
    }
}

/// (dimension, chest position) of every linked chest, for the host-less fire hooks.
static FIRE_GUARD: std::sync::Mutex<Vec<(String, [i32; 3])>> = std::sync::Mutex::new(Vec::new());

/// Entity ids of the shop merchants standing right now: only these villagers are protected. The damage hook has no
/// `Host`, so it reads this list (refreshed every second and right after `/ml spawn`).
static MERCHANTS: std::sync::Mutex<Vec<i32>> = std::sync::Mutex::new(Vec::new());

/// A merchant is a villager that carries the `ml_<owner>` tag `/ml spawn` gives it.
fn is_merchant(ctx: &mut Ctx, dim: &str, id: u32) -> bool {
    hplug::entity_info(ctx, dim, id).is_some_and(|i| i.tags.iter().any(|t| t.starts_with("ml_")))
}

fn owner_tag(owner_uuid: &str) -> String {
    format!("ml_{owner_uuid}")
}

fn parse_uuid(text: &str) -> Option<u128> {
    u128::from_str_radix(&text.replace('-', ""), 16).ok()
}

fn post_loaded(ctx: &mut Ctx, pos: &StoredPos) -> bool {
    ctx.host.chunk_is_loaded(
        &pos.dim,
        [(pos.x.floor() as i32) >> 4, (pos.z.floor() as i32) >> 4],
    )
}

/// A merchant summoned by Paper carries no `ml_` tag; the imported store names it by entity UUID. Tag exactly that
/// villager (never one that only stands near the post) and give it the merchant flags again.
fn adopt_imported(ctx: &mut Ctx) {
    let imported: Vec<(String, u128, StoredPos)> = with_state(ctx, |s| {
        s.profiles
            .values()
            .filter_map(|p| {
                Some((
                    p.owner_uuid.clone(),
                    parse_uuid(p.merchant_uuid.as_deref()?)?,
                    p.merchant_pos.clone()?,
                ))
            })
            .collect()
    });
    for (owner, uuid, pos) in imported {
        if !post_loaded(ctx, &pos) {
            continue;
        }
        let Some((dim, id, kind)) = ctx.host.entity_by_uuid(uuid) else {
            continue;
        };
        if kind != "minecraft:villager" || dim != pos.dim {
            continue;
        }
        let tag = owner_tag(&owner);
        if hplug::entity_info(ctx, &dim, id).is_none_or(|i| i.tags.contains(&tag)) {
            continue;
        }
        let target = hplug::uuid_dashed(uuid);
        // a bare UUID is looked up in the level the command runs in
        ctx.console(format!("execute in {dim} run tag {target} add {tag}"));
        ctx.console(format!("execute in {dim} run data merge entity {target} {{Invulnerable:1b,NoAI:1b,NoGravity:1b,Silent:1b}}"));
    }
}

/// Whether `owner`'s merchant exists in a loaded level: tagged, or the imported villager by UUID.
fn merchant_stands(ctx: &mut Ctx, owner_uuid: &str, dim: &str, imported: Option<u128>) -> bool {
    if imported.is_some_and(|u| ctx.host.entity_by_uuid(u).is_some()) {
        return true;
    }
    let tag = owner_tag(owner_uuid);
    let villagers: Vec<u32> = ctx
        .host
        .level_entities(dim)
        .into_iter()
        .filter(|(_, kind, _)| kind == "minecraft:villager")
        .map(|(id, _, _)| id)
        .collect();
    villagers
        .into_iter()
        .any(|id| hplug::entity_info(ctx, dim, id).is_some_and(|i| i.tags.contains(&tag)))
}

/// The tags of every loaded villager in `dim`.
fn villager_tags(ctx: &mut Ctx, dim: &str) -> std::collections::HashSet<String> {
    let villagers: Vec<u32> = ctx
        .host
        .level_entities(dim)
        .into_iter()
        .filter(|(_, kind, _)| kind == "minecraft:villager")
        .map(|(id, _, _)| id)
        .collect();
    villagers
        .into_iter()
        .filter_map(|id| hplug::entity_info(ctx, dim, id))
        .flat_map(|i| i.tags)
        .collect()
}

fn refresh_merchants(ctx: &mut Ctx) {
    let posts: Vec<StoredPos> = with_state(ctx, |s| {
        s.profiles
            .values()
            .filter_map(|p| p.merchant_pos.clone())
            .collect()
    });
    let mut dims: Vec<&str> = posts.iter().map(|p| p.dim.as_str()).collect();
    dims.sort_unstable();
    dims.dedup();
    let mut ids = Vec::new();
    for dim in dims {
        // only villagers near a merchant's post are worth reading the tags of
        let near: Vec<u32> = ctx
            .host
            .level_entities(dim)
            .into_iter()
            .filter(|(_, kind, at)| {
                kind == "minecraft:villager"
                    && posts.iter().any(|p| {
                        p.dim == dim
                            && (p.x - at[0]).abs() < 3.0
                            && (p.y - at[1]).abs() < 3.0
                            && (p.z - at[2]).abs() < 3.0
                    })
            })
            .map(|(id, _, _)| id)
            .collect();
        for id in near {
            if is_merchant(ctx, dim, id) {
                ids.push(id as i32);
            }
        }
    }
    *MERCHANTS.lock().unwrap_or_else(|e| e.into_inner()) = ids;
}

/// Forgets `owner`'s merchant and kills it in the level it stands in.
fn remove_merchant(ctx: &mut Ctx, owner_uuid: &str) -> bool {
    let post = with_state(ctx, |s| {
        let prof = s.profiles.get_mut(owner_uuid)?;
        prof.merchant_uuid = None;
        prof.merchant_pos.take()
    });
    let Some(post) = post else { return false };
    save_state(ctx);
    ctx.console(format!(
        "execute in {} run kill @e[type=villager,tag={}]",
        post.dim,
        owner_tag(owner_uuid)
    ));
    true
}

fn merchant_nbt(tag: &str, name: &str) -> NbtCompound {
    let mut nbt = NbtCompound::new();
    for flag in ["NoAI", "Invulnerable", "NoGravity", "Silent"] {
        nbt.insert(flag.into(), Nbt::Byte(1));
    }
    nbt.insert("Tags".into(), Nbt::List(vec![Nbt::String(tag.into())]));
    nbt.insert(
        "CustomName".into(),
        Nbt::String(format!("{name} Merchant").as_str().into()),
    );
    nbt
}

/// A count argument: absent is 1, anything but a positive number is refused rather than read as 1.
fn count_arg(arg: Option<&String>) -> Result<u32, String> {
    match arg {
        None => Ok(1),
        Some(a) => a
            .parse()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| format!("'{a}' is not a positive number.")),
    }
}

pub fn plugin() -> Plugin {
    Plugin::new("merchantlink")
        .command("ml [arg1:word] [arg2:word] [arg3:word] [arg4:word] [arg5:word]", 0, |ctx, args| {
            let Some(player) = ctx.try_player().cloned() else {
                return Err("This command can only be used by players.".into());
            };
            if !ctx.has_default_perm(player.uuid, &player.name, PERMISSION) {
                return Err("You do not have permission to use MerchantLink.".into());
            }
            let sub = args.get(0).map(|s| s.to_lowercase()).unwrap_or_default();
            match sub.as_str() {
                "spawn" => {
                    let (owner, post, imported) = with_state(ctx, |s| {
                        let prof = get_profile(s, player.uuid, &player.name);
                        let imported = prof.merchant_uuid.as_deref().and_then(parse_uuid);
                        (prof.owner_uuid.clone(), prof.merchant_pos.clone(), imported)
                    });

                    // A post whose villager is gone (killed, or never carried over from Paper) takes a new one.
                    // Only a loaded post can be judged: elsewhere the merchant may simply be unloaded.
                    if let Some(pos) = post {
                        let at = format!("{:.1}, {:.1}, {:.1}", pos.x, pos.y, pos.z);
                        if merchant_stands(ctx, &owner, &pos.dim, imported) {
                            ctx.reply(format!("{PREFIX}You already have a merchant active at {at}."));
                            return Ok(());
                        }
                        if !post_loaded(ctx, &pos) {
                            ctx.reply(format!("{PREFIX}You already have a merchant active at {at}. If it is gone, stand there and use /ml spawn again, or /ml remove."));
                            return Ok(());
                        }
                    }

                    // Summoned here and now, not by a queued command: a second /ml spawn in the same tick has to
                    // find this one.
                    let tag = owner_tag(&owner);
                    let nbt = merchant_nbt(&tag, &player.name);
                    let Some(id) = ctx.host.summon(&player.dimension, "minecraft:villager", player.position, nbt) else {
                        return Err("A merchant cannot be spawned here.".into());
                    };
                    MERCHANTS.lock().unwrap_or_else(|e| e.into_inner()).push(id as i32);
                    with_state(ctx, |s| {
                        let prof = get_profile(s, player.uuid, &player.name);
                        prof.merchant_uuid = None;
                        prof.merchant_pos = Some(StoredPos {
                            dim: player.dimension.clone(),
                            x: player.position[0],
                            y: player.position[1],
                            z: player.position[2],
                        });
                    });
                    save_state(ctx);
                    ctx.reply(format!("{PREFIX}Merchant spawned."));
                }
                "remove" | "despawn" => {
                    if remove_merchant(ctx, &uuid_key(player.uuid)) {
                        ctx.reply(format!("{PREFIX}Merchant removed."));
                    } else {
                        ctx.reply(format!("{PREFIX}You do not have a merchant."));
                    }
                }
                "link" => {
                    let kind_str = args.get(1).map(|s| s.to_lowercase()).unwrap_or_default();
                    let kind = match kind_str.as_str() {
                        "supply" => LinkKind::Supply,
                        "return" => LinkKind::Return,
                        _ => return Err("Usage: /ml link <supply|return>".into()),
                    };
                    pending_links().as_mut().unwrap().insert(player.uuid, kind);
                    ctx.reply(format!("{PREFIX}Left-click the chest to link as your {} chest.", kind.display()));
                }
                "unlink" => {
                    let target = args.get(1).map(|s| s.to_lowercase()).unwrap_or_default();
                    let changed = with_state(ctx, |s| {
                        let prof = get_profile(s, player.uuid, &player.name);
                        match target.as_str() {
                            "supply1" | "supply" if !prof.supply_chests.is_empty() => {
                                prof.supply_chests.remove(0);
                                true
                            }
                            "supply2" if prof.supply_chests.len() > 1 => {
                                prof.supply_chests.remove(1);
                                true
                            }
                            "return" if prof.return_chest.is_some() => {
                                prof.return_chest = None;
                                true
                            }
                            _ => false,
                        }
                    });
                    if changed {
                        save_state(ctx);
                        ctx.reply(format!("{PREFIX}{target} chest unlinked."));
                    } else {
                        ctx.reply(format!("{PREFIX}No matching linked chest found for {target}."));
                    }
                }
                "price" => {
                    let product = args.get(1).ok_or("Usage: /ml price <product_item> <cost_item> <cost_count> [product_count]")?;
                    let cost = args.get(2).ok_or("Usage: /ml price <product_item> <cost_item> <cost_count> [product_count]")?;
                    let cost_count = count_arg(args.get(3))?;
                    let product_count = count_arg(args.get(4))?;
                    if ctx.host.max_stack_size(cost).is_none() {
                        return Err(format!("Unknown item '{cost}'."));
                    }
                    let known = ctx.host.max_stack_size(product).is_some();
                    // list what the chests hold first, so that the item name means what is really there
                    refresh_profile(ctx, &uuid_key(player.uuid));

                    with_state(ctx, |s| {
                        let prof = get_profile(s, player.uuid, &player.name);
                        // the listing this names, so that a shop (an imported one too) never gets a second one
                        let mut of_item = prof.listings.values().filter(|l| l.product.item == *product);
                        let key = match (prof.listings.contains_key(product), of_item.next(), of_item.next()) {
                            (true, _, _) => product.clone(),
                            (false, Some(one), None) => one.item_key.clone(),
                            (false, None, _) if known => product.clone(),
                            (false, None, _) => return Err(format!("Unknown item '{product}'.")),
                            _ => return Err(format!("Several of your listings are {product}; they cannot be re-priced by item name.")),
                        };
                        let listing = prof.listings.entry(key.clone()).or_insert_with(|| StoredListing {
                            item_key: key,
                            product: StoredItem { item: product.clone(), count: 1, snbt: None, slot: None },
                            cost: None,
                        });
                        listing.product.count = product_count;
                        listing.cost = Some(StoredItem { item: cost.clone(), count: cost_count, snbt: None, slot: None });
                        Ok(())
                    })?;
                    save_state(ctx);
                    ctx.reply(format!("{PREFIX}Price set: {product_count}x {product} costs {cost_count}x {cost}."));
                }
                "stock" => {
                    // Read only, as in the Paper plugin: stock is what is in the supply chests.
                    if args.get(1).is_some_and(|a| !a.eq_ignore_ascii_case("list")) {
                        return Err("Stock is what is in your supply chests: put items into the chest itself.".into());
                    }
                    let owner = uuid_key(player.uuid);
                    refresh_profile(ctx, &owner);
                    let stock_info = with_state(ctx, |s| {
                        let prof = get_profile(s, player.uuid, &player.name);
                        let describe = |c: &StoredChest| {
                            let items: Vec<String> = c.contents.iter().map(|it| format!("{}x {}", it.count, it.item)).collect();
                            items.join(", ")
                        };
                        let mut lines: Vec<String> = prof.supply_chests.iter().enumerate()
                            .map(|(i, c)| format!("Supply {}: [{}]", i + 1, describe(c)))
                            .collect();
                        if let Some(r) = &prof.return_chest {
                            lines.push(format!("Return: [{}]", describe(r)));
                        }
                        lines.join(" | ")
                    });
                    ctx.reply(format!("{PREFIX}Stock: {stock_info}"));
                }
                "buy" => {
                    let merchant_target = args.get(1).ok_or("Usage: /ml buy <merchantOwner> <item> [amount]")?;
                    let item_target = args.get(2).ok_or("Usage: /ml buy <merchantOwner> <item> [amount]")?;
                    let amount = count_arg(args.get(3))?;

                    let owner_uuid = with_state(ctx, |s| {
                        find_profile_by_name_or_uuid(s, merchant_target).map(|p| p.owner_uuid.clone())
                    }).ok_or_else(|| format!("Merchant '{merchant_target}' not found."))?;

                    queue_purchase(ctx, player.uuid, owner_uuid, item_target.clone(), amount);
                }
                "manage" => {
                    if open_manage_gui(ctx, player.uuid).is_some() {
                        ctx.reply(format!("{PREFIX}Management GUI opened."));
                    } else {
                        ctx.reply(format!("{PREFIX}Manage: /ml link, /ml price, /ml stock, /ml remove"));
                    }
                }
                "shop" => {
                    let merchant_target = args.get(1).unwrap_or(&player.name);
                    let owner_uuid = with_state(ctx, |s| {
                        find_profile_by_name_or_uuid(s, merchant_target).map(|p| p.owner_uuid.clone())
                    }).ok_or_else(|| format!("Merchant '{merchant_target}' not found."))?;

                    if open_shop_gui(ctx, player.uuid, &owner_uuid).is_some() {
                        ctx.reply(format!("{PREFIX}Shop GUI opened."));
                    } else {
                        ctx.reply(format!("{PREFIX}Shop for {merchant_target} opened."));
                    }
                }
                "test" => {
                    if ctx.op_level() < 2 {
                        return Err("Unknown subcommand.".into());
                    }
                    let test_action = args.get(1).map(|s| s.to_lowercase()).unwrap_or_default();
                    match test_action.as_str() {
                        "click" => {
                            let slot: i32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
                            let button: i32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(0);
                            let mode: i32 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(0);

                            let window = {
                                let menus = open_menus();
                                menus.as_ref().unwrap().get(&player.uuid).map(|s| s.window_id)
                            }.ok_or("No open menu session to click.")?;

                            handle_menu_click_event(ctx, player.uuid, window, slot, button, mode);
                        }
                        _ => return Err("Usage: /ml test click <slot> [button] [mode]".into()),
                    }
                }
                "status" => {
                    let desc = with_state(ctx, |s| {
                        let prof = get_profile(s, player.uuid, &player.name);
                        match &prof.merchant_pos {
                            Some(pos) => format!("Merchant active at {:.1}, {:.1}, {:.1} ({}) with {} supply chests, {} return chest, {} listings.",
                                pos.x, pos.y, pos.z, pos.dim, prof.supply_chests.len(), if prof.return_chest.is_some() { "1" } else { "0" }, prof.listings.len()),
                            None => "You do not have a merchant. Use /ml spawn to spawn one.".to_string(),
                        }
                    });
                    ctx.reply(format!("{PREFIX}{desc}"));
                }
                _ => {
                    ctx.reply(format!("{PREFIX}Commands: /ml spawn, /ml remove, /ml link supply|return, /ml unlink, /ml price, /ml stock, /ml buy, /ml manage, /ml status"));
                }
            }
            Ok(())
        })
        .on_action(|ctx, a| {
            let Some(player) = ctx.try_player().cloned() else { return false };
            match a {
                Action::LeftClickBlock { pos } => {
                    let pending = pending_links().as_mut().unwrap().remove(&player.uuid);
                    let Some(kind) = pending else { return false };

                    if trade::chest_blocks(ctx, &player.dimension, *pos) == Err(ChestError::Gone) {
                        ctx.tell(player.uuid, format!("{PREFIX}You must left-click a chest to link it."));
                        pending_links().as_mut().unwrap().insert(player.uuid, kind);
                        return true;
                    }

                    let chest_pos = ChestPos {
                        dim: player.dimension.clone(),
                        x: pos[0],
                        y: pos[1],
                        z: pos[2],
                    };

                    // Already linked, itself or the other half of its double chest
                    let taken = linked_at(ctx, &player.dimension, *pos);
                    let res = with_state(ctx, |s| {
                        if let Some((owner, _, _)) = taken {
                            return Err(if owner == uuid_key(player.uuid) {
                                "That chest is already linked to your merchant — left-click a different chest to link instead."
                            } else {
                                "That chest is already linked to another merchant — left-click a different chest to link instead."
                            });
                        }

                        let prof = get_profile(s, player.uuid, &player.name);
                        match kind {
                            LinkKind::Return => {
                                prof.return_chest = Some(StoredChest {
                                    pos: chest_pos,
                                    kind: LinkKind::Return,
                                    contents: vec![],
                                    size: MAX_CHEST_SLOTS,
                                    slot_index: 0,
                                });
                                Ok("Return chest linked.")
                            }
                            LinkKind::Supply => {
                                if prof.supply_chests.len() >= 2 {
                                    // Replace oldest
                                    prof.supply_chests.remove(0);
                                }
                                prof.supply_chests.push(StoredChest {
                                    pos: chest_pos,
                                    kind: LinkKind::Supply,
                                    contents: vec![],
                                    size: MAX_CHEST_SLOTS,
                                    slot_index: 0,
                                });
                                Ok("Supply chest linked.")
                            }
                        }
                    });

                    match res {
                        Ok(msg) => {
                            save_state(ctx);
                            refresh_profile(ctx, &uuid_key(player.uuid));
                            ctx.tell(player.uuid, format!("{PREFIX}{msg}"));
                        }
                        Err(err) => {
                            ctx.tell(player.uuid, format!("{PREFIX}{err}"));
                            pending_links().as_mut().unwrap().insert(player.uuid, kind);
                        }
                    }
                    true
                }
                Action::InteractEntity { entity, kind } => {
                    if kind != "minecraft:villager" {
                        return false;
                    }
                    // the clicked villager's own tag says whose shop it is; one that merely stands near a post is nobody's
                    let tags = hplug::entity_info(ctx, &player.dimension, *entity as u32).map(|i| i.tags).unwrap_or_default();
                    let owner = with_state(ctx, |s| {
                        tags.iter().filter_map(|t| t.strip_prefix("ml_")).find(|o| s.profiles.contains_key(*o)).map(str::to_string)
                    });
                    let Some(owner_uuid) = owner else { return false };
                    // A menu cannot be opened inside the player's own packet (the engine has its connection hub
                    // taken out): open it on the next tick.
                    let clicker = player.uuid;
                    ctx.run_later(1, move |ctx| {
                        if owner_uuid == uuid_key(clicker) {
                            open_manage_gui(ctx, clicker);
                        } else {
                            open_shop_gui(ctx, clicker, &owner_uuid);
                        }
                    });
                    true
                }
                _ => false,
            }
        })
        .on_block_break(|ctx, pos| {
            let Some(player) = ctx.try_player().cloned() else { return false };
            let my_key = uuid_key(player.uuid);

            let check = linked_at(ctx, &player.dimension, pos)
                .map(|(owner, kind, i)| (owner == my_key, kind, i, owner));

            if let Some((is_owner, kind, idx, owner_key)) = check {
                if !is_owner {
                    ctx.tell(player.uuid, format!("{PREFIX}No permission."));
                    return true;
                }
                with_state(ctx, |s| {
                    if let Some(prof) = s.profiles.get_mut(&owner_key) {
                        if kind == LinkKind::Supply {
                            if idx < prof.supply_chests.len() {
                                prof.supply_chests.remove(idx);
                            }
                        } else {
                            prof.return_chest = None;
                        }
                    }
                });
                save_state(ctx);
                ctx.tell(player.uuid, format!("{PREFIX}{} chest unlinked.", kind.display()));
            }
            false
        })
        // fire protection (06/11, was a gap): no fire placed at or next to a linked chest, nothing there burns away
        .on_fire(|f| {
            let linked = FIRE_GUARD.lock().unwrap_or_else(|e| e.into_inner());
            linked.iter().any(|(d, c)| *d == f.dimension && (0..3).all(|i| (c[i] - f.pos[i]).abs() <= 1))
        })
        .on_explosion(|ctx, dim, _center, blocks| {
            blocks.retain(|b| linked_at(ctx, dim, *b).is_none());
        })
        // only its owner opens a linked chest (the Paper plugin's `onLinkedChestOpen`): the stock and the
        // payments in it are theirs
        .on_interact(|ctx, pos, _face| {
            let Some(player) = ctx.try_player().cloned() else { return false };
            let theirs = linked_at(ctx, &player.dimension, pos).is_some_and(|l| l.0 != uuid_key(player.uuid));
            if theirs {
                ctx.tell(player.uuid, format!("{PREFIX}No permission."));
            }
            theirs
        })
        .on_menu_click(|ctx, window, slot, button, mode| {
            if let Some(uuid) = ctx.player_uuid() {
                handle_menu_click_event(ctx, uuid, window, slot, button, mode);
            }
        })
        .on_menu_close(|ctx, window| {
            if let Some(uuid) = ctx.player_uuid() {
                let mut menus = open_menus();
                if let Some(m) = menus.as_mut()
                    && let Some(sess) = m.get(&uuid)
                        && sess.window_id == window {
                            m.remove(&uuid);
                        }
            }
        })
        .every(20, |ctx| {
            // the fire hooks have no Host: keep the linked chest positions in a static for them
            let chests: Vec<(String, [i32; 3])> = with_state(ctx, |s| {
                s.profiles.values().flat_map(|p| {
                    p.supply_chests.iter().map(|c| &c.pos).chain(p.return_chest.as_ref().map(|c| &c.pos)).map(|c| (c.dim.clone(), [c.x, c.y, c.z])).collect::<Vec<_>>()
                }).collect()
            });
            *FIRE_GUARD.lock().unwrap_or_else(|e| e.into_inner()) = chests;
            adopt_imported(ctx);
            refresh_merchants(ctx);
            let snaps: Vec<(String, String, StoredPos)> = with_state(ctx, |s| {
                s.profiles.values()
                    .filter_map(|p| p.merchant_pos.as_ref().map(|pos| (p.owner_uuid.clone(), pos.dim.clone(), pos.clone())))
                    .collect()
            });
            // Only merchants that are there: a `tp` whose selector matches nothing still scans
            // every entity and logs a failure, every second for each lost or not yet loaded one.
            let mut present: std::collections::HashMap<String, std::collections::HashSet<String>> = Default::default();
            for (uuid_str, dim, pos) in snaps {
                let tags = present.entry(dim.clone()).or_insert_with(|| villager_tags(ctx, &dim));
                if !tags.contains(&owner_tag(&uuid_str)) {
                    continue;
                }
                let cmd = format!(
                    "execute in {} run tp @e[tag=ml_{}] {:.2} {:.2} {:.2}",
                    dim, uuid_str, pos.x, pos.y, pos.z
                );
                ctx.console(cmd);
            }
        })
        .on_attack(|ctx, entity_id, kind| {
            if kind != "minecraft:villager" {
                return false;
            }
            if MERCHANTS.lock().unwrap_or_else(|e| e.into_inner()).contains(&entity_id) {
                return true;
            }
            let Some(dim) = ctx.try_player().map(|p| p.dimension.clone()) else { return false };
            is_merchant(ctx, &dim, entity_id as u32)
        })
        // `/kill` (generic_kill) stays possible: it is how `/ml remove` takes a merchant away
        .on_damage(|d| {
            d.kind == "minecraft:villager"
                && !d.damage_type.ends_with("generic_kill")
                && MERCHANTS.lock().unwrap_or_else(|e| e.into_inner()).contains(&d.entity)
        })
}

#[cfg(test)]
mod migration_tests {
    use super::*;

    #[test]
    fn imported_metadata_slots_and_prices_survive_store_roundtrip() {
        let text = r#"{"state":{"profiles":{"owner":{"owner_uuid":"owner","owner_name":"","merchant_uuid":null,"merchant_pos":null,"supply_chests":[{"pos":{"dim":"minecraft:overworld","x":0,"y":64,"z":0},"kind":"Supply","size":54,"slot_index":1,"contents":[{"item":"minecraft:diamond_sword","count":1,"snbt":"{id:\"minecraft:diamond_sword\",count:1,components:{\"minecraft:damage\":3}}","slot":40}]}],"return_chest":null,"listings":{"key":{"item_key":"key","product":{"item":"minecraft:diamond_sword","count":1,"snbt":"{id:\"minecraft:diamond_sword\",count:1,components:{\"minecraft:damage\":3}}"},"cost":{"item":"minecraft:diamond","count":5}}}}}}}"#;
        let value: json::Value = json::from_str(text).unwrap();
        let state: State = json::from_value(value["state"].clone()).unwrap();
        let p = &state.profiles["owner"];
        assert_eq!(p.supply_chests[0].size, 54);
        assert_eq!(p.supply_chests[0].contents[0].slot, Some(40));
        assert_eq!(p.listings["key"].cost.as_ref().unwrap().count, 5);
        assert_eq!(p.listings["key"].product.stack().unwrap().damage, 3);
        let encoded = json::to_value(&state).unwrap();
        assert_eq!(
            encoded["profiles"]["owner"]["supply_chests"][0]["contents"][0]["snbt"],
            value["state"]["profiles"]["owner"]["supply_chests"][0]["contents"][0]["snbt"]
        );
    }

    #[test]
    fn a_component_item_never_takes_the_plain_items_key() {
        let sword = r#"{id:"minecraft:diamond_sword",count:1,components:{"minecraft:damage":3}}"#;
        let stored = |snbt: Option<&str>, slot| StoredItem {
            item: "minecraft:diamond_sword".into(),
            count: 1,
            snbt: snbt.map(str::to_string),
            slot: Some(slot),
        };
        let mut p = MerchantProfile::default();
        p.supply_chests.push(StoredChest {
            pos: ChestPos::default(),
            kind: LinkKind::Supply,
            contents: vec![stored(Some(sword), 0), stored(None, 1)],
            size: 27,
            slot_index: 0,
        });
        absorb_listings(&mut p);
        assert_eq!(p.listings.len(), 2);
        assert!(p.listings["minecraft:diamond_sword"].product.snbt.is_none());
        assert!(
            p.listings["minecraft:diamond_sword#2"]
                .product
                .snbt
                .is_some()
        );
    }
}
