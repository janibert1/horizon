//! Cancellable native hooks for land protection, without a mutable world handle.
//! Each rule is asked synchronously before the mutation. Return true to refuse it.
pub struct RegionRule<'a> {
    pub dimension: &'a str,
    pub pos: [i32; 3],
    pub flag: &'a str,
    pub player: Option<u128>,
    /// A block, fluid or spawn category where the hook provides it.
    pub detail: &'a str,
}
impl super::Plugin {
    pub(crate) fn region_rule(&self, rule: RegionRule<'_>) -> horizon_client::mod_api::Flow {
        // most plugins register no region rule; the hook fires ~600x per tick per plugin, so skip guard/catch_unwind for them
        if self.region_rules.is_empty() {
            return horizon_client::mod_api::Flow::Continue;
        }
        super::guard(
            &self.id,
            "region_rule",
            horizon_client::mod_api::Flow::Continue,
            || {
                if self.region_rules.iter().any(|f| f(&rule)) {
                    horizon_client::mod_api::Flow::Cancel
                } else {
                    horizon_client::mod_api::Flow::Continue
                }
            },
        )
    }
}

pub(crate) fn fade_flag(name: &str) -> Option<&'static str> {
    Some(match name {
        "minecraft:snow" | "minecraft:snow_block" => "snow-melt",
        "minecraft:ice" => "ice-melt",
        "minecraft:frosted_ice" => "frosted-ice-melt",
        n if n.contains("coral") => "coral-fade",
        n if n.contains("copper") => "copper-fade",
        _ => return None,
    })
}
pub(crate) fn form_flag(name: &str) -> Option<&'static str> {
    Some(match name {
        "minecraft:snow" | "minecraft:snow_block" => "snow-fall",
        "minecraft:ice" => "ice-form",
        "minecraft:frosted_ice" => "frosted-ice-form",
        _ => return None,
    })
}

pub(crate) type ExplosionSourceFn = Box<
    dyn Fn(&mut super::Ctx, &str, [f64; 3], Option<(u32, &str)>, &mut Vec<[i32; 3]>) + Send + Sync,
>;

/// Classify the state being grown, rather than treating every growth as crops.
pub(crate) fn growth_flag(from: &str, to: &str) -> &'static str {
    let name = to.split('[').next().unwrap_or(to);
    match name {
        "minecraft:grass_block" => "grass-growth",
        "minecraft:mycelium" => "mycelium-spread",
        "minecraft:vine" | "minecraft:weeping_vines" | "minecraft:twisting_vines" => "vine-growth",
        "minecraft:brown_mushroom" | "minecraft:red_mushroom" => "mushroom-growth",
        "minecraft:pointed_dripstone"
        | "minecraft:amethyst_cluster"
        | "minecraft:small_amethyst_bud"
        | "minecraft:medium_amethyst_bud"
        | "minecraft:large_amethyst_bud" => "rock-growth",
        n if n.starts_with("minecraft:sculk") => "sculk-growth",
        "minecraft:dirt" if from.starts_with("minecraft:farmland") => "soil-dry",
        _ => "crop-growth",
    }
}
impl super::Plugin {
    pub(crate) fn cached_region_rule(
        &self,
        entity: i32,
        flag: &str,
    ) -> horizon_client::mod_api::Flow {
        let player = self
            .shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cache
            .iter()
            .find(|p| p.entity_id == entity)
            .cloned();
        let Some(p) = player else {
            return horizon_client::mod_api::Flow::Continue;
        };
        self.region_rule(RegionRule {
            dimension: &p.dimension,
            pos: p.position.map(|v| v.floor() as i32),
            flag,
            player: Some(p.uuid),
            detail: "",
        })
    }
}
