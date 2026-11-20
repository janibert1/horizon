//! Conservative conversion of CoreProtect 23.1 Bukkit metadata. No Java classes are loaded.
//! Unknown fields fail the whole conversion rather than silently discarding item/entity data.
use crate::javaser::{self as j, V};
use std::collections::BTreeMap;
type Result<T> = std::result::Result<T, String>;
fn quote(s: &str) -> String {
    serde_json::to_string(s).expect("string serialization")
}

/// ItemMetaHandler.serialize produces lists of lists of maps, not an ItemStack stream.
pub fn item(bytes: &[u8], material: &str) -> Result<String> {
    let root = j::read(bytes)?;
    item_value(&root, material)
}
fn item_value(root: &V, material: &str) -> Result<String> {
    let mut components = BTreeMap::new();
    let mut potion = BTreeMap::new();
    let mut book = BTreeMap::new();
    for group in j::list(root)? {
        for map in j::list(group)? {
            let fields = j::map(map)?;
            if fields.iter().any(|(k, _)| *k == "RED") {
                let color = rgb(map)?;
                if material.contains("leather_") || material.ends_with("wolf_armor") {
                    if components
                        .insert("minecraft:dyed_color", color.to_string())
                        .is_some()
                    {
                        return Err("duplicate dye color".into());
                    }
                } else if material.contains("potion") || material.ends_with("tipped_arrow") {
                    potion.insert("custom_color", color.to_string());
                } else {
                    return Err("unmapped Bukkit color data".into());
                }
                continue;
            }
            for (key, value) in fields {
                let (component, text) = match key {
                    "==" if j::string(value)? == "ItemMeta" => continue,
                    "meta-type"
                        if matches!(
                            j::string(value)?,
                            "UNSPECIFIC"
                                | "ENCHANTED"
                                | "DAMAGEABLE"
                                | "LEATHER_ARMOR"
                                | "POTION"
                                | "MAP"
                                | "BOOK"
                                | "BOOK_SIGNED"
                        ) =>
                    {
                        continue;
                    }
                    "potion-type" | "base-potion-type" => {
                        potion.insert(
                            "potion",
                            quote(&crate::data::material(
                                &j::string(value)?.to_ascii_lowercase(),
                            )),
                        );
                        continue;
                    }
                    "map-id" => ("minecraft:map_id", j::integer(value)?.to_string()),
                    "map-color" => ("minecraft:map_color", rgb(value)?.to_string()),
                    "title" => {
                        book.insert("title", format!("{{raw:{}}}", quote(j::string(value)?)));
                        continue;
                    }
                    "author" => {
                        book.insert("author", quote(j::string(value)?));
                        continue;
                    }
                    "generation" => {
                        let n = j::integer(value)?;
                        if !(0..=3).contains(&n) {
                            return Err("invalid book generation".into());
                        }
                        book.insert("generation", n.to_string());
                        continue;
                    }
                    "resolved" => {
                        book.insert(
                            "resolved",
                            if j::boolean(value)? { "1b" } else { "0b" }.into(),
                        );
                        continue;
                    }
                    "pages" => {
                        let pages = j::list(value)?;
                        if pages.len() > 100 {
                            return Err("book exceeds page limit".into());
                        }
                        book.insert(
                            "pages",
                            format!(
                                "[{}]",
                                pages
                                    .iter()
                                    .map(|v| Ok(format!("{{raw:{}}}", text(v)?)))
                                    .collect::<Result<Vec<_>>>()?
                                    .join(",")
                            ),
                        );
                        continue;
                    }
                    "modifiers" => ("minecraft:attribute_modifiers", attribute_modifiers(value)?),
                    "ItemFlags" | "item-flags" => {
                        ("minecraft:tooltip_display", tooltip_flags(value)?)
                    }
                    "Damage" | "damage" => ("minecraft:damage", j::integer(value)?.to_string()),
                    "repair-cost" => ("minecraft:repair_cost", j::integer(value)?.to_string()),
                    "display-name" => ("minecraft:custom_name", text(value)?),
                    "item-name" => ("minecraft:item_name", text(value)?),
                    "lore" => (
                        "minecraft:lore",
                        format!(
                            "[{}]",
                            j::list(value)?
                                .iter()
                                .map(text)
                                .collect::<Result<Vec<_>>>()?
                                .join(",")
                        ),
                    ),
                    "enchants" | "stored-enchants" => {
                        let entries = j::map(value)?
                            .into_iter()
                            .map(|(k, v)| {
                                let id = enchantment(k)?;
                                let n = j::integer(v)?;
                                if !(1..=255).contains(&n) {
                                    return Err("invalid enchantment level".into());
                                }
                                Ok(format!("{}:{n}", quote(&id)))
                            })
                            .collect::<Result<Vec<_>>>()?;
                        (
                            if key == "enchants" {
                                "minecraft:enchantments"
                            } else {
                                "minecraft:stored_enchantments"
                            },
                            format!("{{{}}}", entries.join(",")),
                        )
                    }
                    "Unbreakable" | "unbreakable" => {
                        if !j::boolean(value)? {
                            continue;
                        }
                        ("minecraft:unbreakable", "{}".into())
                    }
                    // Do not drop internal NBT, attributes, flags, nested inventories or specialized metadata.
                    _ => return Err(format!("unsupported Bukkit item metadata: {key}")),
                };
                if components.insert(component, text).is_some() {
                    return Err("duplicate item component".into());
                }
            }
        }
    }
    if !potion.is_empty() {
        components.insert("minecraft:potion_contents", compound(&potion));
    }
    if !book.is_empty() {
        let written = material.ends_with("written_book");
        if written && (!book.contains_key("title") || !book.contains_key("author")) {
            return Err("incomplete written book metadata".into());
        }
        if !written && book.keys().any(|k| *k != "pages") {
            return Err("written book fields on unwritten item".into());
        }
        components.insert(
            if written {
                "minecraft:written_book_content"
            } else {
                "minecraft:writable_book_content"
            },
            compound(&book),
        );
    }
    Ok(format!(
        "{{id:{},count:1,components:{{{}}}}}",
        quote(material),
        components
            .into_iter()
            .map(|(k, v)| format!("{}:{v}", quote(k)))
            .collect::<Vec<_>>()
            .join(",")
    ))
}
fn compound(map: &BTreeMap<&str, String>) -> String {
    format!(
        "{{{}}}",
        map.iter()
            .map(|(k, v)| format!("{}:{v}", quote(k)))
            .collect::<Vec<_>>()
            .join(",")
    )
}
fn rgb(value: &V) -> Result<i64> {
    if let Ok(n) = j::integer(value)
        && (0..=0xffffff).contains(&n)
    {
        return Ok(n);
    }
    let mut rgb = [None; 3];
    for (key, value) in j::map(value)? {
        match key {
            "==" if j::string(value)? == "Color" => {}
            "RED" | "GREEN" | "BLUE" => {
                let n = j::integer(value)?;
                if !(0..=255).contains(&n) {
                    return Err("invalid color channel".into());
                }
                let i = match key {
                    "RED" => 0,
                    "GREEN" => 1,
                    _ => 2,
                };
                if rgb[i].replace(n).is_some() {
                    return Err("duplicate color channel".into());
                }
            }
            _ => return Err(format!("unknown color field {key}")),
        }
    }
    match rgb {
        [Some(r), Some(g), Some(b)] => Ok((r << 16) | (g << 8) | b),
        _ => Err("incomplete color".into()),
    }
}
fn tooltip_flags(value: &V) -> Result<String> {
    let flags = j::list(value)?
        .iter()
        .map(|v| match j::string(v)? {
            "HIDE_ATTRIBUTES" => Ok("minecraft:attribute_modifiers"),
            "HIDE_ENCHANTS" => Ok("minecraft:enchantments"),
            "HIDE_UNBREAKABLE" => Ok("minecraft:unbreakable"),
            "HIDE_DESTROYS" => Ok("minecraft:can_break"),
            "HIDE_PLACED_ON" => Ok("minecraft:can_place_on"),
            "HIDE_DYE" => Ok("minecraft:dyed_color"),
            "HIDE_POTION_EFFECTS" => Ok("minecraft:potion_contents"),
            _ => Err("unsupported tooltip flag".into()),
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(format!(
        "{{hidden_components:[{}]}}",
        flags.iter().map(|f| quote(f)).collect::<Vec<_>>().join(",")
    ))
}
fn modifier(data: &V) -> Result<(String, f64, &'static str, String)> {
    let mut fields = BTreeMap::new();
    for (k, v) in j::map(data)? {
        if !matches!(
            k,
            "key" | "uuid" | "name" | "operation" | "amount" | "slot" | "slot-group"
        ) {
            return Err(format!("unknown attribute field {k}"));
        }
        if fields.insert(k, v).is_some() {
            return Err("duplicate attribute field".into());
        }
    }
    let id = if let Some(v) = fields.get("key") {
        j::string(v)?.to_owned()
    } else {
        let u =
            j::string(fields.get("uuid").ok_or("attribute has no stable id")?)?.replace('-', "");
        if u.len() != 32 || !u.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("invalid attribute UUID".into());
        }
        format!("coreprotect:{u}")
    };
    let amount = match fields.get("amount").ok_or("missing attribute amount")? {
        V::Float(v) if v.is_finite() => *v,
        V::Int(v) => f64::from(*v),
        _ => return Err("invalid attribute amount".into()),
    };
    let operation = *fields
        .get("operation")
        .ok_or("missing attribute operation")?;
    let op = match operation {
        V::Int(0) => "add_value",
        V::Int(1) => "add_multiplied_base",
        V::Int(2) => "add_multiplied_total",
        _ => match j::string(operation)? {
            "ADD_NUMBER" | "ADD_VALUE" => "add_value",
            "ADD_SCALAR" | "ADD_MULTIPLIED_BASE" => "add_multiplied_base",
            "MULTIPLY_SCALAR_1" | "ADD_MULTIPLIED_TOTAL" => "add_multiplied_total",
            _ => return Err("unknown attribute operation".into()),
        },
    };
    let slot = fields
        .get("slot-group")
        .or_else(|| fields.get("slot"))
        .map(|v| j::string(v))
        .transpose()?
        .unwrap_or("any")
        .to_ascii_lowercase();
    let slot = match slot.as_str() {
        "hand" => "mainhand",
        "off_hand" => "offhand",
        s if matches!(
            s,
            "any" | "mainhand" | "offhand" | "head" | "chest" | "legs" | "feet" | "armor" | "body"
        ) =>
        {
            s
        }
        _ => return Err("unknown attribute slot".into()),
    };
    Ok((id, amount, op, slot.to_owned()))
}
fn attribute_modifiers(value: &V) -> Result<String> {
    let mut out = Vec::new();
    for group in j::list(value)? {
        for (attribute, data) in j::map(group)? {
            let (id, amount, op, slot) = modifier(data)?;
            let name = attribute.trim_start_matches("minecraft:");
            let name = name
                .strip_prefix("generic.")
                .or_else(|| name.strip_prefix("horse."))
                .or_else(|| name.strip_prefix("zombie."))
                .unwrap_or(name);
            out.push(format!(
                "{{type:{},id:{},amount:{amount}d,operation:{},slot:{}}}",
                quote(&crate::data::material(name)),
                quote(&crate::data::material(&id)),
                quote(op),
                quote(&slot)
            ));
        }
    }
    Ok(format!("[{}]", out.join(",")))
}
fn text(v: &V) -> Result<String> {
    let s = j::string(v)?;
    // Paper serializes rich text as JSON; SNBT accepts the JSON object/list/string form.
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(s)
        && matches!(
            json,
            serde_json::Value::String(_)
                | serde_json::Value::Object(_)
                | serde_json::Value::Array(_)
        )
    {
        return Ok(json.to_string());
    }
    Ok(quote(s))
}
fn enchantment(s: &str) -> Result<String> {
    let lower = s.to_ascii_lowercase();
    let id = match lower.as_str() {
        "damage_all" => "sharpness",
        "arrow_damage" => "power",
        "durability" => "unbreaking",
        "dig_speed" => "efficiency",
        "loot_bonus_blocks" => "fortune",
        "loot_bonus_mobs" => "looting",
        "protection_environmental" => "protection",
        "arrow_infinite" => "infinity",
        "arrow_fire" => "flame",
        "arrow_knockback" => "punch",
        "oxygen" => "respiration",
        "water_worker" => "aqua_affinity",
        "protection_fall" => "feather_falling",
        "protection_fire" => "fire_protection",
        "protection_explosions" => "blast_protection",
        "protection_projectile" => "projectile_protection",
        "damage_undead" => "smite",
        "damage_arthropods" => "bane_of_arthropods",
        "sweeping_edge" => "sweeping_edge",
        "luck" => "luck_of_the_sea",
        _ => &lower,
    };
    if !id.bytes().all(|c| {
        c.is_ascii_lowercase()
            || c.is_ascii_digit()
            || matches!(c, b'_' | b':' | b'/' | b'.' | b'-')
    }) {
        return Err("invalid enchantment id".into());
    }
    Ok(crate::data::material(id))
}

/// BlockUtils.processMeta: command text or the shulker's list of legacy item maps.
/// This legacy representation does not retain empty slot positions; pack contents in source order.
pub fn block(bytes: &[u8], material: &str) -> Result<String> {
    let root = j::read(bytes)?;
    let meta = j::list(&root)?;
    if material.ends_with(":command_block")
        || material.ends_with(":chain_command_block")
        || material.ends_with(":repeating_command_block")
    {
        if meta.len() != 1 {
            return Err("unsupported command block metadata".into());
        }
        return Ok(format!(
            "{{id:\"minecraft:command_block\",Command:{}}}",
            quote(j::string(&meta[0])?)
        ));
    }
    if material.ends_with("shulker_box") {
        if meta.len() > 27 {
            return Err("historical shulker exceeds capacity".into());
        }
        let mut items = Vec::new();
        for (slot, value) in meta.iter().enumerate() {
            let pairs = j::pairs(value)?;
            if pairs.len() != 2 {
                return Err("unsupported legacy item map".into());
            }
            let base = pairs
                .iter()
                .find(|(k, _)| j::integer(k) == Ok(0))
                .map(|(_, v)| *v)
                .ok_or("missing legacy item")?;
            let metadata = pairs
                .iter()
                .find(|(k, _)| j::integer(k) == Ok(1))
                .map(|(_, v)| *v)
                .ok_or("missing legacy item metadata")?;
            let (mut id, mut count) = (None, 1i64);
            for (key, v) in j::map(base)? {
                match key {
                    "==" if matches!(
                        j::string(v)?,
                        "org.bukkit.inventory.ItemStack" | "ItemStack"
                    ) => {}
                    "v" | "DataVersion" | "schema_version" => {
                        j::integer(v)?;
                    }
                    "id" | "type" => {
                        if id.is_some() {
                            return Err("duplicate item identity".into());
                        }
                        id = Some(crate::data::material(j::string(v)?));
                    }
                    "count" | "amount" => count = j::integer(v)?,
                    "damage" if j::integer(v)? == 0 => {}
                    _ => return Err(format!("unsupported legacy item base field: {key}")),
                }
            }
            let id = id.ok_or("legacy item has no material")?;
            if !(1..=99).contains(&count) {
                return Err("invalid legacy stack count".into());
            }
            let stack = item_value(metadata, &id)?;
            let fields = crate::snbt::fields(&stack);
            items.push(format!(
                "{{Slot:{slot}b,id:{},count:{count},components:{}}}",
                quote(&id),
                fields.get("components").unwrap_or(&"{}")
            ));
        }
        return Ok(format!(
            "{{id:\"minecraft:shulker_box\",Items:[{}]}}",
            items.join(",")
        ));
    }
    Err(format!("unsupported historical block metadata: {material}"))
}

fn known_name(value: &V, allowed: &[&str]) -> Result<String> {
    let name = j::string(value)?
        .trim_start_matches("minecraft:")
        .to_ascii_lowercase();
    if !allowed.contains(&name.as_str()) {
        return Err("unknown entity variant".into());
    }
    Ok(crate::data::material(&name))
}
fn dye_color(value: &V) -> Result<usize> {
    [
        "WHITE",
        "ORANGE",
        "MAGENTA",
        "LIGHT_BLUE",
        "YELLOW",
        "LIME",
        "PINK",
        "GRAY",
        "LIGHT_GRAY",
        "CYAN",
        "PURPLE",
        "BLUE",
        "BROWN",
        "GREEN",
        "RED",
        "BLACK",
    ]
    .iter()
    .position(|v| *v == j::string(value).unwrap_or(""))
    .ok_or("unknown dye color".into())
}

/// EntityDeathListener's seven-element list. Historical UUIDs are not stored by Java;
/// caller supplies a stable, record-derived replacement UUID for idempotent rollback/restore.
pub fn entity(bytes: &[u8], kind: &str) -> Result<String> {
    entity_with_owner(bytes, kind, |_| Ok(None))
}

/// Resolve historical owner names only through an explicitly reviewed name/UUID map.
/// The stream itself contains no UUID; no offline UUID or current-name guess is safe.
pub fn entity_with_owner(
    bytes: &[u8],
    kind: &str,
    resolve: impl Fn(&str) -> Result<Option<[i32; 4]>>,
) -> Result<String> {
    let root = j::read(bytes)?;
    let v = j::list(&root)?;
    if v.len() != 7 {
        return Err("unsupported historical entity layout".into());
    }
    let mut nbt = BTreeMap::<&str, String>::new();
    let age = j::list(&v[0])?;
    if !age.is_empty() {
        if age.len() != 5 || !matches!(age[4], V::Null) {
            return Err("unknown age data".into());
        }
        // Locked age and breed-disabled Bukkit states have no exact vanilla NBT equivalent.
        let value = j::integer(&age[0])?;
        if j::boolean(&age[1])?
            || j::boolean(&age[3])? != (value == 0)
            || j::boolean(&age[2])? != (value >= 0)
        {
            return Err("Bukkit age-lock/breed override cannot be preserved".into());
        }
        nbt.insert("Age", value.to_string());
    }
    let tame = j::list(&v[1])?;
    if !tame.is_empty() {
        if !matches!(
            kind.trim_start_matches("minecraft:"),
            "cat"
                | "wolf"
                | "parrot"
                | "horse"
                | "donkey"
                | "mule"
                | "llama"
                | "trader_llama"
                | "skeleton_horse"
                | "zombie_horse"
        ) {
            return Err("owner data on a non-tameable entity".into());
        }
        let tamed = j::boolean(&tame[0])?;
        if tamed {
            if tame.len() != 2 {
                return Err("tamed owner name is missing".into());
            }
            let owner = j::string(&tame[1])?;
            let uuid =
                resolve(owner)?.ok_or("tamed owner name requires reviewed UUID migration")?;
            nbt.insert(
                "Owner",
                format!("[I;{},{},{},{}]", uuid[0], uuid[1], uuid[2], uuid[3]),
            );
        } else if tame.len() != 1 {
            return Err("unknown untamed entity owner data".into());
        }
    }
    let info = j::list(&v[2])?;
    let booltag = |v: &V| -> Result<String> { Ok(if j::boolean(v)? { "1b" } else { "0b" }.into()) };
    match kind.trim_start_matches("minecraft:") {
        "cat" if info.len() == 3 => {
            nbt.insert(
                "variant",
                quote(&known_name(
                    &info[0],
                    &[
                        "tabby",
                        "black",
                        "red",
                        "siamese",
                        "british_shorthair",
                        "calico",
                        "persian",
                        "ragdoll",
                        "white",
                        "jellie",
                        "all_black",
                    ],
                )?),
            );
            nbt.insert("CollarColor", format!("{}b", dye_color(&info[1])?));
            nbt.insert("Sitting", booltag(&info[2])?);
        }
        "wolf" if matches!(info.len(), 2 | 3) => {
            nbt.insert("Sitting", booltag(&info[0])?);
            nbt.insert("CollarColor", format!("{}b", dye_color(&info[1])?));
            if info.len() == 3 {
                nbt.insert(
                    "variant",
                    quote(&known_name(
                        &info[2],
                        &[
                            "pale", "spotted", "snowy", "black", "ashen", "rusty", "woods",
                            "chestnut", "striped",
                        ],
                    )?),
                );
            }
        }
        "fox" if info.len() == 2 => {
            nbt.insert(
                "Type",
                quote(known_name(&info[0], &["red", "snow"])?.trim_start_matches("minecraft:")),
            );
            nbt.insert("Sitting", booltag(&info[1])?);
        }
        "panda" if info.len() == 2 => {
            for (field, value) in [("MainGene", &info[0]), ("HiddenGene", &info[1])] {
                nbt.insert(
                    field,
                    quote(
                        known_name(
                            value,
                            &[
                                "normal",
                                "lazy",
                                "worried",
                                "playful",
                                "brown",
                                "weak",
                                "aggressive",
                            ],
                        )?
                        .trim_start_matches("minecraft:"),
                    ),
                );
            }
        }
        "mooshroom" if info.len() == 1 => {
            nbt.insert(
                "Type",
                quote(known_name(&info[0], &["red", "brown"])?.trim_start_matches("minecraft:")),
            );
        }
        "parrot" if info.len() == 1 => {
            let name = j::string(&info[0])?;
            let variant = ["RED", "BLUE", "GREEN", "CYAN", "GRAY"]
                .iter()
                .position(|v| *v == name)
                .ok_or("unknown parrot variant")?;
            nbt.insert("Variant", variant.to_string());
        }
        "creeper" if info.len() == 1 => {
            nbt.insert("powered", booltag(&info[0])?);
        }
        "iron_golem" if info.len() == 1 => {
            nbt.insert("PlayerCreated", booltag(&info[0])?);
        }
        "pig" if info.len() == 1 => {
            if j::boolean(&info[0])? {
                return Err("legacy saddles need equipment conversion".into());
            }
        }
        "sheep" if info.len() == 2 => {
            nbt.insert("Sheared", booltag(&info[0])?);
            let colors = [
                "WHITE",
                "ORANGE",
                "MAGENTA",
                "LIGHT_BLUE",
                "YELLOW",
                "LIME",
                "PINK",
                "GRAY",
                "LIGHT_GRAY",
                "CYAN",
                "PURPLE",
                "BLUE",
                "BROWN",
                "GREEN",
                "RED",
                "BLACK",
            ];
            let index = colors
                .iter()
                .position(|s| *s == j::string(&info[1]).unwrap_or(""))
                .ok_or("unknown wool color")?;
            nbt.insert("Color", format!("{index}b"));
        }
        "slime" | "magma_cube" if info.len() == 1 => {
            let size = j::integer(&info[0])?;
            if !(1..=128).contains(&size) {
                return Err("invalid slime size".into());
            }
            nbt.insert("Size", (size - 1).to_string());
        }
        "phantom" if info.len() == 1 => {
            nbt.insert("Size", j::integer(&info[0])?.to_string());
        }
        "zombie" | "husk" | "drowned"
            if info.len() == 3 && matches!(info[1], V::Null) && matches!(info[2], V::Null) =>
        {
            nbt.insert("IsBaby", booltag(&info[0])?);
        }
        "piglin" | "zoglin" if info.len() == 1 => {
            nbt.insert("IsBaby", booltag(&info[0])?);
        }
        "bee" if info.len() == 3 => {
            nbt.insert("AngerTime", j::integer(&info[0])?.to_string());
            nbt.insert("HasNectar", booltag(&info[1])?);
            nbt.insert("HasStung", booltag(&info[2])?);
        }
        "skeleton" | "stray" | "wither_skeleton"
            if info.len() == 1 && matches!(info[0], V::Null) => {}
        _ if info.is_empty() => {}
        _ => return Err(format!("unsupported historical entity metadata: {kind}")),
    }
    nbt.insert("CustomNameVisible", booltag(&v[3])?);
    if !matches!(v[4], V::Null) && !j::string(&v[4])?.is_empty() {
        nbt.insert("CustomName", text(&v[4])?);
    }
    let mut attributes = Vec::new();
    for attr in j::list(&v[5])? {
        let a = j::list(attr)?;
        if a.len() != 3 {
            return Err("unknown historical attribute layout".into());
        }
        let mut modifiers = Vec::new();
        for value in j::list(&a[2])? {
            let (id, amount, operation, slot) = modifier(value)?;
            if slot != "any" {
                return Err("scoped historical entity modifier cannot be preserved".into());
            }
            modifiers.push(format!(
                "{{id:{},amount:{amount}d,operation:{}}}",
                quote(&crate::data::material(&id)),
                quote(operation)
            ));
        }
        let name = j::string(&a[0])?;
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        let name = name
            .strip_prefix("generic.")
            .or_else(|| name.strip_prefix("horse."))
            .or_else(|| name.strip_prefix("zombie."))
            .unwrap_or(name);
        let base = match a[1] {
            V::Float(n) if n.is_finite() => n,
            V::Int(n) => n as f64,
            _ => return Err("invalid attribute base".into()),
        };
        let extra = if modifiers.is_empty() {
            String::new()
        } else {
            format!(",modifiers:[{}]", modifiers.join(","))
        };
        attributes.push(format!(
            "{{id:{},base:{base}d{extra}}}",
            quote(&crate::data::material(name))
        ));
    }
    if !attributes.is_empty() {
        nbt.insert("attributes", format!("[{}]", attributes.join(",")));
    }
    let details = j::list(&v[6])?;
    if details.len() != 2 {
        return Err("unsupported entity details".into());
    }
    nbt.insert(
        "PersistenceRequired",
        if j::boolean(&details[0])? { "0b" } else { "1b" }.into(),
    );
    nbt.insert("CanPickUpLoot", booltag(&details[1])?);
    Ok(format!(
        "{{{}}}",
        nbt.into_iter()
            .map(|(k, v)| format!("{k}:{v}"))
            .collect::<Vec<_>>()
            .join(",")
    ))
}
pub fn entity_uuid(world: &str, rowid: i64, time: i64, kind: &str) -> String {
    let key = format!("coreprotect23:{world}:{rowid}:{time}:{kind}");
    let hash = |seed: u64| {
        key.bytes()
            .fold(seed, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3))
    };
    format!(
        "{:016x}{:016x}",
        hash(0xcbf29ce484222325),
        hash(0x84222325cbf29ce4)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn converts_bukkit_item_and_rejects_unknown_metadata() {
        let s = item(
            include_bytes!("../tests/fixtures/item-meta.bin"),
            "minecraft:diamond_sword",
        )
        .unwrap();
        assert_eq!(
            s,
            r#"{id:"minecraft:diamond_sword",count:1,components:{"minecraft:custom_name":{"color":"gold","text":"Blade 🌟"},"minecraft:damage":7,"minecraft:enchantments":{"minecraft:sharpness":3},"minecraft:unbreakable":{}}}"#
        );
        assert!(
            item(
                include_bytes!("../tests/fixtures/unknown-item.bin"),
                "minecraft:diamond_sword"
            )
            .unwrap_err()
            .contains("internal")
        );
        assert!(j::read(include_bytes!("../tests/fixtures/cycle.bin")).is_err());
        assert!(j::read(&[0xac, 0xed, 0, 5, 0x75, 0x70]).is_err());
        assert!(j::read(&[0xac, 0xed, 0, 5, 0x71, 0x80, 0, 0, 0]).is_err());
    }
    #[test]
    fn converts_sheep_with_attributes_and_stable_replacement_identity() {
        let s = entity(
            include_bytes!("../tests/fixtures/sheep.bin"),
            "minecraft:sheep",
        )
        .unwrap();
        assert_eq!(
            s,
            r#"{Age:0,CanPickUpLoot:0b,Color:11b,CustomName:"Fixture sheep",CustomNameVisible:1b,PersistenceRequired:1b,Sheared:1b,attributes:[{id:"minecraft:max_health",base:8d}]}"#
        );
        assert_ne!(
            entity_uuid("world", 1, 42, "minecraft:sheep"),
            entity_uuid("world", 2, 42, "minecraft:sheep")
        );
    }
}

#[cfg(test)]
mod block_tests {
    use super::*;
    #[test]
    fn converts_command_text_and_nested_shulker_inventory() {
        assert_eq!(
            block(
                include_bytes!("../tests/fixtures/command-block.bin"),
                "minecraft:command_block"
            )
            .unwrap(),
            r#"{id:"minecraft:command_block",Command:"say fixture"}"#
        );
        assert_eq!(
            block(
                include_bytes!("../tests/fixtures/shulker.bin"),
                "minecraft:blue_shulker_box"
            )
            .unwrap(),
            r#"{id:"minecraft:shulker_box",Items:[{Slot:0b,id:"minecraft:paper",count:5,components:{}}]}"#
        );
        assert!(
            block(
                include_bytes!("../tests/fixtures/shulker.bin"),
                "minecraft:white_banner"
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod extended_item_tests {
    use super::*;
    #[test]
    fn serialized_leather_flags_modifiers_and_rich_book_pages_preserve_components() {
        let leather = item(
            include_bytes!("../tests/fixtures/special-item.bin"),
            "minecraft:leather_chestplate",
        )
        .unwrap();
        let f = crate::snbt::fields(&leather);
        let components = crate::snbt::fields(f["components"]);
        assert_eq!(components["minecraft:dyed_color"], "1193046");
        assert_eq!(
            components["minecraft:tooltip_display"],
            "{hidden_components:[\"minecraft:attribute_modifiers\"]}"
        );
        assert_eq!(
            components["minecraft:attribute_modifiers"],
            "[{type:\"minecraft:attack_damage\",id:\"fixture:reach\",amount:1.25d,operation:\"add_value\",slot:\"mainhand\"}]"
        );
        let book = item(
            include_bytes!("../tests/fixtures/book.bin"),
            "minecraft:written_book",
        )
        .unwrap();
        let outer = crate::snbt::fields(&book);
        let components = crate::snbt::fields(outer["components"]);
        let content = crate::snbt::fields(components["minecraft:written_book_content"]);
        assert_eq!(content["title"], "{raw:\"Fixture\"}");
        assert_eq!(content["author"], "\"Tester\"");
        assert!(book.contains("\\\"bold\\\"") || book.contains("\"bold\":true"));
        assert!(
            item(
                include_bytes!("../tests/fixtures/unknown-item.bin"),
                "minecraft:diamond_sword"
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod variant_entity_tests {
    use super::*;
    #[test]
    fn historical_variants_and_permanent_modifiers_preserve_saved_values() {
        let wolf = entity(
            include_bytes!("../tests/fixtures/wolf-meta.bin"),
            "minecraft:wolf",
        )
        .unwrap();
        let fields = crate::snbt::fields(&wolf);
        assert_eq!(fields["variant"], "\"minecraft:rusty\"");
        assert_eq!(fields["CollarColor"], "11b");
        assert_eq!(fields["Sitting"], "1b");
        assert_eq!(
            fields["attributes"],
            r#"[{id:"minecraft:max_health",base:20d,modifiers:[{id:"fixture:health",amount:2d,operation:"add_value"}]}]"#
        );
        let fox = entity(
            include_bytes!("../tests/fixtures/fox-meta.bin"),
            "minecraft:fox",
        )
        .unwrap();
        let fields = crate::snbt::fields(&fox);
        assert_eq!(fields["Type"], "\"snow\"");
        assert_eq!(fields["Sitting"], "1b");
        assert!(
            entity(
                include_bytes!("../tests/fixtures/unknown-wolf.bin"),
                "minecraft:wolf"
            )
            .is_err()
        );
    }
}
