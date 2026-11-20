//! Local, reloadable message overrides; no network translation dependency.
use std::{collections::BTreeMap, path::Path};
use yaml_rust2::{Yaml, YamlLoader};
#[derive(Clone, Default)]
pub struct Messages {
    overrides: BTreeMap<String, String>,
}
impl Messages {
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > 1_048_576 {
            return Err("language.yml exceeds 1 MiB".into());
        }
        let docs = YamlLoader::load_from_str(text).map_err(|e| e.to_string())?;
        let mut out = Self::default();
        if docs.is_empty() || matches!(docs[0], Yaml::Null) {
            return Ok(out);
        }
        let map = docs[0].as_hash().ok_or("language.yml must be a mapping")?;
        for (k, v) in map {
            let k = k.as_str().ok_or("message key must be a string")?;
            let v = v.as_str().ok_or("message value must be a string")?;
            if !v.is_empty() {
                out.overrides.insert(k.into(), v.into());
            }
        }
        Ok(out)
    }
    pub fn load(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self::default());
        }
        if std::fs::metadata(path).map_err(|e| e.to_string())?.len() > 1_048_576 {
            return Err("language.yml exceeds 1 MiB".into());
        }
        Self::parse(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)
    }
    pub fn render(&self, key: &str, args: &[(&str, String)]) -> String {
        static DEFAULTS: std::sync::LazyLock<serde_json::Value> = std::sync::LazyLock::new(|| {
            serde_json::from_str(include_str!("../messages.json")).expect("bundled messages")
        });
        let defaults = &*DEFAULTS;
        let alias = match key {
            "no_permission" => "NO_PERMISSION",
            "inspect_on" | "inspect_off" => "INSPECTOR_TOGGLED",
            "queued" => "LOOKUP_SEARCHING",
            "reloaded" => "RELOAD_SUCCESS",
            "no_results" => "NO_RESULTS",
            "preview_cancelled" => "PREVIEW_CANCELLED",
            "lookup_header" => "LOOKUP_HEADER",
            "lookup_count" => "LOOKUP_ROWS_FOUND",
            _ => "",
        };
        let (template, prefix) = if let Some(v) = self.overrides.get(key) {
            (v.as_str(), false)
        } else if let Some(v) = self.overrides.get(alias) {
            (v.as_str(), true)
        } else {
            (defaults[key].as_str().unwrap_or(key), false)
        };
        let mut result = String::new();
        if prefix {
            result.push_str("CoreProtect - ");
        }
        let mut rest = template;
        while let Some(i) = rest.find('{') {
            result.push_str(&rest[..i]);
            let tail = &rest[i + 1..];
            let Some(end) = tail.find('}') else {
                result.push_str(&rest[i..]);
                return result;
            };
            let token = &tail[..end];
            if let Some((_, value)) = args.iter().find(|(k, _)| *k == token) {
                result.push_str(value);
            } else if let Ok(n) = token.parse::<usize>() {
                if let Some((_, value)) = args.get(n) {
                    result.push_str(value);
                } else {
                    result.push_str(&rest[i..i + end + 2]);
                }
            } else if token.contains('|') {
                let choices = token.split('|').collect::<Vec<_>>();
                let count = args
                    .iter()
                    .find(|(k, _)| *k == "count")
                    .and_then(|(_, v)| v.parse::<usize>().ok());
                let selected = if key == "inspect_off" {
                    1
                } else if key == "inspect_on" || count == Some(1) {
                    0
                } else if count.is_some() {
                    1
                } else {
                    0
                };
                result.push_str(choices.get(selected).unwrap_or(&choices[0]));
            } else {
                result.push_str(&rest[i..i + end + 2]);
            }
            rest = &tail[end + 1..];
        }
        result.push_str(rest);
        result
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_phrase_selectors_named_arguments_and_reload_fallback() {
        let m=Messages::parse("INSPECTOR_TOGGLED: 'Inspectie {aan|uit}.'\nNO_PERMISSION: 'Geen toegang.'\npreview: '{count} {wijziging|wijzigingen}: {0}'\n").unwrap();
        assert_eq!(m.render("inspect_on", &[]), "CoreProtect - Inspectie aan.");
        assert_eq!(m.render("inspect_off", &[]), "CoreProtect - Inspectie uit.");
        assert_eq!(
            m.render("preview", &[("count", "2".into())]),
            "2 wijzigingen: 2"
        );
        assert_eq!(
            m.render("no_permission", &[]),
            "CoreProtect - Geen toegang."
        );
        assert!(
            Messages::default()
                .render("no_permission", &[])
                .contains("permission")
        );
        assert!(Messages::parse("NO_PERMISSION: []").is_err());
    }
    #[test]
    fn counts_and_rows_use_local_overrides_without_expanding_argument_text() {
        let m = Messages::parse("LOOKUP_ROWS_FOUND: '{0} {regel|regels} gevonden.'\nlookup_row: '{actor}: {action} {detail}{rolled_back}'\naction_drop: 'laat vallen'\nrolled_back: ' [teruggedraaid]'\n").unwrap();
        assert_eq!(
            m.render("lookup_count", &[("count", "1".into())]),
            "CoreProtect - 1 regel gevonden."
        );
        assert_eq!(
            m.render("lookup_count", &[("count", "2".into())]),
            "CoreProtect - 2 regels gevonden."
        );
        assert_eq!(
            m.render(
                "lookup_row",
                &[
                    ("actor", "Tester".into()),
                    ("action", m.render("action_drop", &[])),
                    ("detail", "{actor}".into()),
                    ("rolled_back", m.render("rolled_back", &[])),
                ]
            ),
            "Tester: laat vallen {actor} [teruggedraaid]"
        );
        assert_eq!(
            Messages::default().render("lookup_count", &[("count", "2".into())]),
            "CoreProtect - 2 results."
        );
    }
}
