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
        super::guard(&self.id, "region_rule", horizon_client::mod_api::Flow::Continue, || {
            if self.region_rules.iter().any(|f| f(&rule)) { horizon_client::mod_api::Flow::Cancel }
            else { horizon_client::mod_api::Flow::Continue }
        })
    }
}
