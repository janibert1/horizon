//! Read only root summary fields; nested inventories/components must never supply an outer id/count.
use std::collections::BTreeMap;
pub fn fields(s: &str) -> BTreeMap<String, &str> {
    let mut out = BTreeMap::new();
    let s = s.trim();
    let s = s
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(s);
    let mut start = 0;
    let mut depth = 0i32;
    let mut quote = None;
    let mut escape = false;
    for (i, c) in s.char_indices().chain(std::iter::once((s.len(), ','))) {
        if escape {
            escape = false;
            continue;
        }
        if let Some(q) = quote {
            if c == '\\' {
                escape = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        if matches!(c, '\"' | '\'') {
            quote = Some(c);
            continue;
        }
        match c {
            '{' | '[' => depth += 1,
            '}' | ']' => depth -= 1,
            ',' if depth == 0 => {
                let field = &s[start..i];
                // Namespaced component keys are quoted and contain a colon themselves.
                let mut quoted = None;
                let mut escaped = false;
                let separator = field.char_indices().find_map(|(i, c)| {
                    if escaped {
                        escaped = false;
                        return None;
                    }
                    if let Some(q) = quoted {
                        if c == '\\' {
                            escaped = true;
                        } else if c == q {
                            quoted = None;
                        }
                    } else if matches!(c, '\"' | '\'') {
                        quoted = Some(c);
                    } else if c == ':' {
                        return Some(i);
                    }
                    None
                });
                if let Some(i) = separator {
                    let (key, value) = (&field[..i], &field[i + 1..]);
                    out.insert(key.trim().trim_matches(['\"', '\'']).into(), value.trim());
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    out
}
pub fn item(s: &str) -> String {
    fields(s)
        .get("id")
        .map(|v| crate::data::material(v.trim_matches(['\"', '\''])))
        .unwrap_or_else(|| "minecraft:air".into())
}
pub fn count(s: &str) -> i64 {
    let f = fields(s);
    f.get("count")
        .or_else(|| f.get("Count"))
        .and_then(|s| s.trim_end_matches(['b', 's', 'L']).parse::<i64>().ok())
        .unwrap_or(1)
}
pub fn identity(s: &str) -> String {
    let mut f = fields(s);
    f.remove("count");
    f.remove("Count");
    if f.get("components") == Some(&"{}") {
        f.remove("components");
    }
    f.into_iter()
        .map(|(k, v)| format!("{k}:{v}"))
        .collect::<Vec<_>>()
        .join(",")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_counts_do_not_replace_outer_item() {
        let s = "{components:{\"minecraft:container\":[{item:{id:\"minecraft:diamond\",count:64}}]},count:2,id:\"minecraft:shulker_box\"}";
        assert_eq!(item(s), "minecraft:shulker_box");
        assert_eq!(count(s), 2);
        assert_eq!(identity(s), identity(&s.replace("count:2", "count:1")));
    }
}

/// Plan a legacy plain-item quantity change before writing any slot; insufficient capacity is an error.
pub fn delta(
    slots: &[Option<String>],
    material: &str,
    amount: u32,
    add: bool,
    max_stack: u32,
) -> Result<Vec<Option<String>>, String> {
    let template = format!(
        "{{id:{},count:1}}",
        serde_json::to_string(material).map_err(|e| e.to_string())?
    );
    delta_stack(slots, &template, amount, add, max_stack)
}
/// Match complete item identity, preserving every converted component.
pub fn delta_stack(
    slots: &[Option<String>],
    template: &str,
    amount: u32,
    add: bool,
    max_stack: u32,
) -> Result<Vec<Option<String>>, String> {
    if max_stack == 0 || amount > 1_000_000 {
        return Err("invalid historical item quantity".into());
    }
    let mut after = slots.to_vec();
    let mut left = amount;
    for slot in &mut after {
        if left == 0 {
            break;
        }
        let Some(stack) = slot else {
            continue;
        };
        if identity(stack) != identity(template) {
            continue;
        }
        let before = count(stack).clamp(0, u32::MAX as i64) as u32;
        let moved = left.min(if add {
            max_stack.saturating_sub(before)
        } else {
            before
        });
        if moved == 0 {
            continue;
        }
        left -= moved;
        let n = if add { before + moved } else { before - moved };
        if n == 0 {
            *slot = None;
        } else {
            *slot = Some(with_count(template, n));
        }
    }
    if add {
        for slot in &mut after {
            if left == 0 {
                break;
            }
            if slot.is_none() {
                let n = left.min(max_stack);
                left -= n;
                *slot = Some(with_count(template, n));
            }
        }
    }
    if left > 0 {
        return Err(if add {
            "container has insufficient free space"
        } else {
            "container no longer contains enough matching items"
        }
        .into());
    }
    Ok(after)
}
#[cfg(test)]
mod delta_tests {
    use super::*;
    #[test]
    fn quantity_plan_is_atomic_and_preserves_custom_items() {
        let slots = vec![
            Some("{id:\"minecraft:stone\",count:63}".into()),
            None,
            Some(
                "{id:\"minecraft:stone\",count:1,components:{\"minecraft:custom_name\":\"Rare\"}}"
                    .into(),
            ),
        ];
        let after = delta(&slots, "minecraft:stone", 65, true, 64).unwrap();
        assert_eq!(count(after[0].as_ref().unwrap()), 64);
        assert_eq!(count(after[1].as_ref().unwrap()), 64);
        assert_eq!(after[2], slots[2]);
        assert!(delta(&slots, "minecraft:stone", 64, false, 64).is_err());
        assert_eq!(count(slots[0].as_ref().unwrap()), 63);
    }
}

fn with_count(template: &str, count: u32) -> String {
    let mut values = fields(template);
    values.remove("Count");
    values.remove("count");
    format!(
        "{{{},count:{count}}}",
        values
            .into_iter()
            .map(|(k, v)| format!("{}:{v}", serde_json::to_string(&k).expect("key")))
            .collect::<Vec<_>>()
            .join(",")
    )
}

#[cfg(test)]
mod metadata_delta_tests {
    use super::*;
    #[test]
    fn converted_items_match_full_components_and_keep_other_variants() {
        let template = r#"{id:"minecraft:bow",count:1,components:{"minecraft:enchantments":{"minecraft:power":3}}}"#;
        let other = r#"{id:"minecraft:bow",count:1,components:{"minecraft:enchantments":{"minecraft:power":4}}}"#;
        let before = vec![Some(other.into()), None];
        let added = delta_stack(&before, template, 1, true, 1).unwrap();
        assert_eq!(added[0], before[0]);
        assert!(identity(added[1].as_ref().unwrap()).contains("power"));
        let removed = delta_stack(&added, template, 1, false, 1).unwrap();
        assert_eq!(removed, before);
        assert!(delta_stack(&before, template, 1, false, 1).is_err());
    }
}
