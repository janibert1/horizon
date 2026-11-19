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

pub(crate) fn fade_flag(name:&str)->Option<&'static str>{
    Some(match name {"minecraft:snow"|"minecraft:snow_block"=>"snow-melt","minecraft:ice"=>"ice-melt","minecraft:frosted_ice"=>"frosted-ice-melt",n if n.contains("coral")=>"coral-fade",n if n.contains("copper")=>"copper-fade",_=>return None})
}
pub(crate) fn form_flag(name:&str)->Option<&'static str>{
    Some(match name {"minecraft:snow"|"minecraft:snow_block"=>"snow-fall","minecraft:ice"=>"ice-form","minecraft:frosted_ice"=>"frosted-ice-form",_=>return None})
}

pub(crate) type ExplosionSourceFn=Box<dyn Fn(&mut super::Ctx,&str,[f64;3],Option<(u32,&str)>,&mut Vec<[i32;3]>) + Send + Sync>;
