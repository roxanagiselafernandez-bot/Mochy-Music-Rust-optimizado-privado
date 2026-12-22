// audio lab presets (eq, space and 8d) as a file of their own, to share or carry to another computer
use serde_json::{json, Map, Value};

const KEY: &str = "audioLab";
const KIND: &str = "mochy-audio-presets";

pub fn export(prefs: &Value) -> String {
    let lab = prefs.get(KEY).cloned().unwrap_or_else(|| Value::Object(Map::new()));
    serde_json::to_string_pretty(&json!({ "kind": KIND, "version": 1, KEY: lab })).unwrap_or_default()
}

// puts the file's audio lab over the current one and leaves every other setting alone
pub fn import(prefs: &mut Value, raw: &str) -> Result<(), String> {
    let file: Value = serde_json::from_str(raw).map_err(|_| "That isn't a presets file.".to_string())?;
    if file.get("kind").and_then(Value::as_str) != Some(KIND) {
        return Err("That isn't a Mochy audio presets file.".into());
    }
    let Some(lab @ Value::Object(_)) = file.get(KEY) else {
        return Err("The presets file is empty.".into());
    };
    if !prefs.is_object() {
        *prefs = Value::Object(Map::new());
    }
    if let Some(obj) = prefs.as_object_mut() {
        obj.insert(KEY.into(), lab.clone());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_go_out_and_come_back_without_touching_other_settings() {
        let from = json!({ "audioLab": { "fx": { "presetId": "8dhall", "reverb": 0.4 } }, "theme": "dark" });
        let file = export(&from);
        let mut into = json!({ "theme": "light", "audioLab": { "fx": { "presetId": "off" } } });
        import(&mut into, &file).unwrap();
        assert_eq!(into["audioLab"]["fx"]["presetId"], "8dhall");
        assert_eq!(into["theme"], "light");
    }

    #[test]
    fn a_full_backup_or_garbage_is_refused_and_changes_nothing() {
        let mut prefs = json!({ "audioLab": { "fx": { "presetId": "room" } } });
        assert!(import(&mut prefs, "{\"themes\": []}").is_err());
        assert!(import(&mut prefs, "not json").is_err());
        assert!(import(&mut prefs, "{\"kind\":\"mochy-audio-presets\",\"audioLab\":3}").is_err());
        assert_eq!(prefs["audioLab"]["fx"]["presetId"], "room");
    }
}
