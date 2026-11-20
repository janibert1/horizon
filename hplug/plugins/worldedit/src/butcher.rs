//! Creature categories and switches used by the live WorldEdit butcher command.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Flags {
    pub pets: bool,
    pub npcs: bool,
    pub animals: bool,
    pub golems: bool,
    pub ambient: bool,
    pub tagged: bool,
    pub armor_stands: bool,
    pub water: bool,
}
#[derive(Default)]
pub struct Creature<'a> {
    pub kind: &'a str,
    pub living: bool,
    pub tamed: bool,
    pub named: bool,
    pub breedable: bool,
}
impl Flags {
    pub fn parse(args: &[String]) -> Result<(Self, Option<i32>), String> {
        let mut out = Self::default();
        let mut radius = None;
        for arg in args {
            if let Ok(n) = arg.parse::<i32>() {
                if radius.replace(n).is_some() {
                    return Err("Only one radius is accepted".into());
                }
                if n < -1 {
                    return Err("Radius must be -1 or nonnegative".into());
                }
                continue;
            }
            let switches = arg
                .strip_prefix('-')
                .ok_or("Expected radius or butcher switches")?;
            if switches.is_empty() {
                return Err("Expected butcher switches".into());
            }
            for flag in switches.chars() {
                match flag {
                    'p' => out.pets = true,
                    'n' => out.npcs = true,
                    'a' => out.animals = true,
                    'g' => out.golems = true,
                    'b' => out.ambient = true,
                    't' => out.tagged = true,
                    'r' => out.armor_stands = true,
                    'w' => out.water = true,
                    // The live 7.4.6 mask is 191: water is included, armor stands are not.
                    'f' => {
                        let stands = out.armor_stands;
                        out = Self {
                            pets: true,
                            npcs: true,
                            animals: true,
                            golems: true,
                            ambient: true,
                            tagged: true,
                            water: true,
                            armor_stands: stands,
                        };
                    }
                    _ => return Err(format!("Unknown butcher switch: -{flag}")),
                }
            }
        }
        Ok((out, radius))
    }
    pub fn allows(self, c: Creature<'_>) -> bool {
        let kind = c.kind.strip_prefix("minecraft:").unwrap_or(c.kind);
        let animal = c.breedable
            || matches!(
                kind,
                "allay"
                    | "armadillo"
                    | "axolotl"
                    | "bee"
                    | "camel"
                    | "cat"
                    | "chicken"
                    | "cow"
                    | "donkey"
                    | "fox"
                    | "frog"
                    | "goat"
                    | "happy_ghast"
                    | "hoglin"
                    | "horse"
                    | "llama"
                    | "mooshroom"
                    | "mule"
                    | "nautilus"
                    | "ocelot"
                    | "panda"
                    | "parrot"
                    | "pig"
                    | "polar_bear"
                    | "rabbit"
                    | "sheep"
                    | "skeleton_horse"
                    | "sniffer"
                    | "strider"
                    | "tadpole"
                    | "trader_llama"
                    | "turtle"
                    | "wolf"
                    | "zombie_horse"
            );
        let water = matches!(
            kind,
            "axolotl"
                | "cod"
                | "dolphin"
                | "glow_squid"
                | "nautilus"
                | "pufferfish"
                | "salmon"
                | "squid"
                | "tadpole"
                | "tropical_fish"
                | "zombie_nautilus"
        );
        c.living
            && kind != "player"
            && (!animal || self.animals)
            && (!c.tamed || self.pets)
            && (!c.named || self.tagged)
            && (!matches!(kind, "villager" | "wandering_trader") || self.npcs)
            && (!matches!(kind, "iron_golem" | "snow_golem" | "copper_golem") || self.golems)
            && (kind != "bat" || self.ambient)
            && (kind != "armor_stand" || self.armor_stands)
            && (!water || self.water)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protected_categories_require_every_relevant_switch() {
        let creature = |kind, tamed, named, breedable| Creature {
            kind,
            living: true,
            tamed,
            named,
            breedable,
        };
        let defaults = Flags::default();
        assert!(defaults.allows(creature("minecraft:zombie", false, false, false)));
        for kind in ["cow", "villager", "iron_golem", "bat", "armor_stand", "cod"] {
            assert!(
                !defaults.allows(creature(kind, false, false, false)),
                "{kind}"
            );
        }
        let (animals, _) = Flags::parse(&["-a".into()]).unwrap();
        assert!(animals.allows(creature("cow", false, false, true)));
        assert!(!animals.allows(creature("wolf", true, false, true)));
        assert!(!animals.allows(creature("cow", false, true, true)));
        let (friendly, radius) = Flags::parse(&["-f".into(), "-1".into()]).unwrap();
        assert_eq!(radius, Some(-1));
        assert!(friendly.allows(creature("wolf", true, true, true)));
        assert!(friendly.allows(creature("cod", false, false, false)));
        assert!(!friendly.allows(creature("armor_stand", false, false, false)));
        assert!(!friendly.allows(creature("player", false, false, false)));
        assert!(Flags::parse(&["-q".into()]).is_err());
        assert!(Flags::parse(&["-2".into()]).is_err());
    }
}
