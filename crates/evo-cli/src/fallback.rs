//! Backup models: which take over when the model's usage is used up (FR-40).
//!
//! Only models the person named are used, since another provider may charge
//! for each request.

use std::collections::VecDeque;

use serde_json::{json, Value};

use crate::cli::Options;
use crate::engine::{self, Engine};
use crate::{prefs, text, ui, Failure};

const KEY: &str = "fallback";

/// What to do when no backup is left.
pub const HOW_TO_GO_ON: &str = "This model's usage is used up. Go on with another: /model in a \
     chat, or --model with --continue. To switch by itself next time: evo models --save-fallback \
     <models>";

/// The first message to a model that takes over. What was asked and done is
/// in the conversation already.
pub const TAKE_OVER: &str = "The model before you ran out of usage, so you take over. Go on with \
     my last request from where it stopped. Do not repeat what is already done.";

/// A model that is only busy is asked again so many times first.
pub const PATIENCE: u64 = 3;

/// The models not used yet, in the person's order.
#[derive(Default)]
pub struct Backups(VecDeque<String>);

/// A plan or balance is used up: asking again does not help.
pub fn is_used_up(error: &str) -> bool {
    let error = error.to_lowercase();
    // How long a conversation may be is another limit.
    !error.contains("context")
        && [
            "usage limit",
            "usage_limit",
            "usagelimit",
            "limit reached",
            "quota",
            "insufficient balance",
            "insufficient credit",
            "insufficient_credit",
            "available balance",
            "credit balance",
            "out of credits",
            "out of budget",
            "payment required",
            "error 402",
        ]
        .iter()
        .any(|sign| error.contains(sign))
}

/// Too many requests, for now or for long: only time tells.
pub fn is_limited(error: &str) -> bool {
    let error = error.to_lowercase();
    is_used_up(&error)
        || ["error 429", "too many requests", "rate limit", "rate_limit"]
            .iter()
            .any(|sign| error.contains(sign))
}

fn names(list: &str) -> Vec<String> {
    list.split(',')
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect()
}

/// `name` as `provider/model`, when it can be used now.
fn known(models: &Value, name: &str) -> Option<String> {
    let all: Vec<(String, &str)> = models["models"]
        .as_array()?
        .iter()
        .filter_map(|model| {
            let id = model["id"].as_str()?;
            Some((format!("{}/{id}", model["provider"].as_str()?), id))
        })
        .collect();
    let whole = all.iter().find(|(whole, _)| whole == name);
    let found = whole.or_else(|| all.iter().find(|(_, id)| *id == name));
    found.map(|(whole, _)| whole.clone())
}

async fn check(engine: &mut Engine, names: &[String]) -> Result<Vec<String>, String> {
    let models = engine
        .request(json!({ "type": "get_available_models" }))
        .await?;
    names
        .iter()
        .map(|name| {
            known(&models, name)
                .ok_or_else(|| format!("no backup model {name:?}. `evo models` lists them"))
        })
        .collect()
}

impl Backups {
    /// Those of `--fallback`, else the saved ones.
    pub async fn chosen(engine: &mut Engine, options: &Options) -> Result<Backups, Failure> {
        if let Some(list) = &options.fallback {
            let found = check(engine, &names(list)).await.map_err(Failure::Usage)?;
            return Ok(Backups(found.into()));
        }
        let saved = saved().unwrap_or_else(|error| {
            ui::warn(&error);
            Vec::new()
        });
        let mut found = VecDeque::new();
        for name in saved {
            // A provider may have been disconnected since.
            match check(engine, &[name]).await {
                Ok(name) => found.extend(name),
                Err(error) => ui::warn(&error),
            }
        }
        Ok(Backups(found))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Let the next backup take over; the models before and after.
pub async fn switch(engine: &mut Engine) -> Result<Option<(String, String)>, String> {
    let state = engine.request(json!({ "type": "get_state" })).await?;
    let name = |key: &str| state[key].as_str().unwrap_or_default().to_string();
    let before = format!("{}/{}", name("provider"), name("model"));
    while let Some(next) = engine.backups.0.pop_front() {
        if next == before {
            continue;
        }
        match engine.request_for_model("set_model", &next).await {
            Ok(_) => return Ok(Some((before, next))),
            Err(error) => ui::warn(&format!("{next} cannot take over: {error}")),
        }
    }
    Ok(None)
}

pub fn saved() -> Result<Vec<String>, String> {
    let saved = prefs::get(&engine::agent_dir()?, KEY)?;
    let names = saved.as_array().into_iter().flatten();
    Ok(names
        .filter_map(|name| name.as_str().map(str::to_string))
        .collect())
}

/// `evo models --save-fallback`: an empty list turns it off.
pub async fn save(options: &Options, list: &str) -> Result<u8, Failure> {
    let mut engine = Engine::start(options, &engine::Session::None, &[]).await?;
    let found = check(&mut engine, &names(list)).await;
    engine.stop().await;
    let found = found.map_err(Failure::Usage)?;
    prefs::set(&engine::agent_dir()?, KEY, json!(found))?;
    if options.json {
        text::print_json(&json!({ "fallback": found }));
    } else if found.is_empty() {
        text::print("No backup models\n");
    } else {
        let list = text::clean(&found.join(", then "));
        text::print(&format!("When a model's usage is used up: {list}\n"));
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_used_up_plan_is_told_from_other_errors() {
        for error in [
            "http error 429: Limit reached.",
            "GoUsageLimitError: Weekly usage limit reached. Resets in 2 hours",
            "You exceeded your current quota",
            "http error 402: Insufficient Balance",
            "Your credit balance is too low",
        ] {
            assert!(is_used_up(error), "{error}");
        }
        for error in [
            "http error 429: slow down",
            "http error 500: oops",
            "maximum context limit reached",
            "bad key",
        ] {
            assert!(!is_used_up(error), "{error}");
        }
        assert!(is_limited("http error 429: slow down"));
        assert!(!is_limited("http error 500: oops"));
    }

    #[test]
    fn a_backup_is_found_by_its_whole_name_or_id() {
        let models =
            json!({"models": [{"provider": "a", "id": "x/y"}, {"provider": "b", "id": "z"}]});
        assert_eq!(known(&models, "a/x/y").as_deref(), Some("a/x/y"));
        assert_eq!(known(&models, "z").as_deref(), Some("b/z"));
        assert_eq!(known(&models, "nope"), None);
    }
}
