//! A column that leaves the level takes its entities and unsaved blocks to disk,
//! whatever was driving the streaming when it left. A real fresh world, real
//! commands.
use super::*;
use crate::game::{Audio, Options, Progress, Settings, load_resources};
use horizon_client::{entity_nbt, save::uuid_text};
use horizon_world::nbt::Tag;
use std::collections::{HashMap, HashSet};

/// The column the entities stand in, far from the spawn area.
const HOME: (i32, i32) = (200, 200);
const SUMMONS: [(&str, &str); 6] = [
    (
        "item",
        r#"Item:{id:"minecraft:diamond",count:1},Age:-32768,PickupDelay:32767"#,
    ),
    ("armor_stand", "Invulnerable:1b"),
    (
        "falling_block",
        r#"BlockState:{Name:"minecraft:sand"},Time:1"#,
    ),
    ("experience_orb", "Value:1"),
    ("arrow", "damage:2.0d"),
    ("pig", "NoAI:1b,PersistenceRequired:1b"),
];

/// Ids of the summoned entities in `tags`, once per record.
fn summoned(tags: &[Tag]) -> Vec<String> {
    tags.iter()
        .filter(|tag| matches!(tag.get("Tags"), Some(Tag::List(t)) if !t.is_empty()))
        .filter_map(|tag| entity_nbt::uuid(tag).map(uuid_text))
        .collect()
}

/// (records, distinct UUIDs) the level holds in the home column, loaded or not.
fn in_level(game: &mut Game<'_>) -> (usize, usize) {
    game.spawn_loaded_entities();
    let tags: Vec<Tag> = game
        .entity_chunks(&HashSet::from([HOME]), false)
        .into_iter()
        .flat_map(|(_, tags)| tags)
        .collect();
    counts(&summoned(&tags))
}

/// (records, distinct UUIDs) the home column's entity file holds.
fn on_disk(game: &Game<'_>) -> (usize, usize) {
    game.save.flush().unwrap();
    counts(&summoned(&game.save.load_entities(HOME.0, HOME.1)))
}

fn counts(ids: &[String]) -> (usize, usize) {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for id in ids {
        *seen.entry(id).or_default() += 1;
    }
    (ids.len(), seen.len())
}

/// Server frames until the home column has left the level.
fn unload_home(game: &mut Game<'_>) {
    let deadline = Instant::now() + std::time::Duration::from_secs(120);
    while game.world.chunks.contains_key(&HOME) {
        assert!(Instant::now() < deadline, "the home column stayed loaded");
        game.update_world();
        game.streaming.wait(std::time::Duration::from_millis(1));
    }
}

#[test]
#[ignore = "needs prepared resources in HORIZON_TEST_RESOURCES"]
fn a_column_keeps_its_entities_once_across_unload_and_reload() {
    let root = std::path::PathBuf::from(std::env::var_os("HORIZON_TEST_RESOURCES").unwrap());
    let settings = Settings::default();
    let loaded = load_resources(
        root.clone(),
        None,
        &root,
        &settings,
        Instant::now(),
        false,
        true,
        &Progress::new(),
        &mut |_, _| unreachable!(),
    )
    .unwrap();
    let dir = std::env::temp_dir().join(format!("horizon-column-unload-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut options = Options::parse(std::iter::empty()).unwrap().unwrap();
    options.resources = root.clone();
    options.headless = true;
    options.game_dir = Some(dir.clone());
    options.execution_role = crate::game::execution_role::ExecutionRole::IntegratedServer;
    let mut game = Game::new(
        &loaded.resources,
        loaded.pack,
        loaded.gui.unwrap(),
        options,
        settings,
        Audio::silent(&root),
        None,
    )
    .unwrap();
    game.options.dedicated = Some(Vec::new());
    let folder = dir.join("world").to_string_lossy().into_owned();
    game.load_world(
        world_loading::WorldRequest::new(&folder, Some("world"), Some(1), false, None).unwrap(),
    )
    .unwrap();
    game.build_registries();
    game.set_allow_commands(true);

    let home = format!("{} {}", HOME.0 * 16, HOME.1 * 16);
    assert!(game.run_command(&format!("forceload add {home}")));
    for (i, (kind, data)) in SUMMONS.iter().enumerate() {
        let command = format!(
            r#"summon {kind} {} 200 {} {{{data},NoGravity:1b,Tags:["dupe"]}}"#,
            HOME.0 * 16 + 2 + i as i32,
            HOME.1 * 16 + 8
        );
        assert!(game.run_command(&command), "{command}");
    }
    let once = (SUMMONS.len(), SUMMONS.len());
    assert_eq!(in_level(&mut game), once, "summoned");

    let gold = game
        .pack
        .assets
        .registry
        .default_state("minecraft:gold_block")
        .unwrap()
        .0;
    let mut seen = Vec::new();
    // Round 0 unloads between frames. In the others `/forceload add` elsewhere
    // waits for its fresh columns while the home column is due to leave.
    for round in 0..3 {
        let block = [HOME.0 * 16 + 2 + round, 90, HOME.1 * 16 + 2];
        assert!(game.run_command(&format!(
            "setblock {} {} {} gold_block",
            block[0], block[1], block[2]
        )));
        assert!(game.run_command(&format!("forceload remove {home}")));
        let far = 20_000 + 1_024 * round;
        let area = format!("{far} 20000 {} 20079", far + 79);
        if round > 0 {
            assert!(game.run_command(&format!("forceload add {area}")));
        }
        unload_home(&mut game);
        let gone = in_level(&mut game);
        let stored = on_disk(&game);
        assert!(game.run_command(&format!("forceload add {home}")));
        let back = in_level(&mut game);
        let kept =
            game.world
                .chunks
                .get(&HOME)
                .unwrap()
                .block(block[0] & 15, block[1], block[2] & 15)
                == horizon_world::registry::BlockStateId(gold);
        if round > 0 {
            assert!(game.run_command(&format!("forceload remove {area}")));
        }
        seen.push((round, gone, stored, back, kept));
    }
    // (round, left in the level while unloaded, stored, after reload, edit kept)
    let expected: Vec<_> = (0..3)
        .map(|round| (round, (0, 0), once, once, true))
        .collect();
    assert_eq!(seen, expected);
    drop(game);
    let _ = std::fs::remove_dir_all(&dir);
}
