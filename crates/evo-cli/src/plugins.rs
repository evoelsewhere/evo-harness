//! `evo plugins`: the plugins of the app and the marketplaces they come from.
//! `evo-plugins` keeps them; what they may do is approved here or there.

use evo_plugins::{Installed, Store};
use serde_json::{json, Value};

use crate::cli::{Options, PluginsCommand};
use crate::{engine, manage, text, Failure};

fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

/// Run something that reads files or calls Git.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce(Store) -> Result<T, String> + Send + 'static,
) -> Result<T, Failure> {
    let store = Store::in_agent_dir(&engine::agent_dir()?);
    let done = tokio::task::spawn_blocking(move || work(store)).await;
    Ok(done.map_err(|error| error.to_string())??)
}

fn find(store: &Store, id: &str) -> Result<Installed, String> {
    let mut found: Vec<Installed> = store
        .installed()
        .into_iter()
        .filter(|one| one.id == id || one.name == id)
        .collect();
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err(format!(
            "{id:?} is not installed. `evo plugins list` shows them"
        )),
        _ => Err(format!(
            "several plugins are named {id:?}: use name@marketplace"
        )),
    }
}

/// What a plugin still has to be allowed, in words.
/// As in the app: also why, and which parts it does not bind (plugin-settings
/// FR-8, FR-9, FR-15).
fn asks_for(store: &Store, installed: &Installed) -> Vec<String> {
    let unapproved = installed.unapproved();
    if unapproved.is_empty() {
        return Vec::new();
    }
    let plugin = store.load(installed);
    let unbound = plugin.unenforced_parts();
    let describe = |permission: &String| {
        let mut words = evo_plugins::ui::describe_permission(permission);
        let info = plugin.permission_info.iter().find(|i| &i.id == permission);
        if let Some(reason) = info.and_then(|info| info.reason.as_ref()) {
            words.push_str(&format!(" ({reason})"));
        }
        let limits = permission.starts_with("network:") || permission.starts_with("files:");
        if limits && !unbound.is_empty() {
            words.push_str(&format!(" — does not limit its {}", unbound.join(", ")));
        }
        format!("{permission}: {words}")
    };
    unapproved.iter().map(describe).collect()
}

fn shown(plugin: &Installed) -> Value {
    json!({
        "id": plugin.id, "name": plugin.name, "marketplace": plugin.marketplace,
        "version": plugin.version, "path": plugin.path, "enabled": plugin.enabled,
        "approved": plugin.approved_permissions, "unapproved": plugin.unapproved(),
        "updateWaits": plugin.pending.as_ref().map(|update| &update.version),
    })
}

async fn report(options: &Options, plugin: Installed, what: &str) -> Result<u8, Failure> {
    if options.json {
        text::print_json(&json!({ "ok": true, "plugin": shown(&plugin) }));
        return Ok(0);
    }
    text::print(&text::clean(&format!("{what} {}\n", plugin.id)));
    let id = text::clean(&plugin.id);
    let asks = blocking(move |store| Ok(asks_for(&store, &plugin))).await?;
    if !asks.is_empty() {
        eprintln!("Before it is used it asks for:");
        for line in asks {
            eprintln!("  {}", text::clean(&line));
        }
        eprintln!("Allow it all with: evo plugins approve {id}");
    }
    eprintln!("An open Evo app sees this after a restart.");
    Ok(0)
}

pub async fn plugins(options: &Options, command: PluginsCommand) -> Result<u8, Failure> {
    let (what, plugin) = match command {
        PluginsCommand::List => return show_installed(options).await,
        PluginsCommand::Available { search } => return show_available(options, search).await,
        PluginsCommand::Install { plugin } => {
            let work = move |store: Store| {
                let folder = std::path::Path::new(&plugin);
                if folder.is_dir() {
                    let folder = std::path::absolute(folder).map_err(|error| error.to_string())?;
                    return store.install_folder(&folder);
                }
                let (name, marketplace) = plugin.rsplit_once('@').ok_or(
                    "name it as `evo plugins available` does: name@marketplace, or give a folder",
                )?;
                store.install(marketplace, name)
            };
            ("Installed", blocking(work).await?)
        }
        PluginsCommand::Update { plugin } => {
            let work = move |store: Store| store.update(&find(&store, &plugin)?.id);
            ("Updated", blocking(work).await?)
        }
        PluginsCommand::Approve { plugin, force } => {
            let look = move |store: Store| {
                let found = find(&store, &plugin)?;
                let asks = asks_for(&store, &found);
                Ok((found, asks))
            };
            let (found, asks) = blocking(look).await?;
            if !asks.is_empty() {
                let what = format!("{} asks for:\n  {}\n", found.id, asks.join("\n  "));
                approve_by_person(options, force, &text::clean(&what)).await?;
            }
            let allowed = found.unapproved();
            let work = move |store: Store| store.approve(&found.id, &allowed);
            ("Approved", blocking(work).await?)
        }
        PluginsCommand::Enable { plugin } => {
            let work = move |store: Store| {
                let found = find(&store, &plugin)?;
                // Never around the permissions (plugin-ui FR-3).
                if !found.unapproved().is_empty() {
                    return Err(format!(
                        "approve what it asks for first: evo plugins approve {}",
                        found.id
                    ));
                }
                store.set_enabled(&found.id, true)?;
                find(&store, &found.id)
            };
            ("Turned on", blocking(work).await?)
        }
        PluginsCommand::Disable { plugin } => {
            let work = move |store: Store| {
                let found = find(&store, &plugin)?;
                store.set_enabled(&found.id, false)?;
                find(&store, &found.id)
            };
            ("Turned off", blocking(work).await?)
        }
        PluginsCommand::Uninstall { plugin, force } => {
            let found = blocking(move |store| find(&store, &plugin)).await?;
            // Those are in the system's keychain, and services are told.
            if !found.secrets_set.is_empty() || !found.accounts.is_empty() {
                return Err(Failure::Failed(format!(
                    "{} has keys or sign-ins, which only the app can remove: uninstall it there",
                    found.id
                )));
            }
            manage::agreed(options, force, &format!("Uninstall {}?", found.id)).await?;
            let id = found.id.clone();
            let database = engine::agent_dir()?.join("evo.db");
            let work = move |store: Store| {
                store.uninstall(&id)?;
                // What it talked about with the model goes too (plugin-ai FR-19).
                if database.is_file() {
                    let gone = evo_store::open_at(&database)
                        .and_then(|db| evo_store::plugin_ai::delete_plugin(&db, &id));
                    gone.map_err(|error| format!("its AI threads are left: {error}"))?;
                }
                Ok(())
            };
            blocking(work).await?;
            if options.json {
                text::print_json(&json!({ "ok": true, "id": found.id }));
            } else {
                text::print(&text::clean(&format!("Uninstalled {}\n", found.id)));
            }
            return Ok(0);
        }
        PluginsCommand::Marketplaces { add, remove } => {
            return marketplaces(options, add, remove).await;
        }
    };
    report(options, plugin, what).await
}

/// Permissions are given by a person, or by a script that says `--force`.
async fn approve_by_person(options: &Options, force: bool, what: &str) -> Result<(), Failure> {
    use std::io::IsTerminal;
    if force {
        return Ok(());
    }
    if options.json || !(options.interactive || std::io::stdin().is_terminal()) {
        return Err(Failure::Usage(format!("{what}Allow it with --force")));
    }
    eprint!("{what}Allow all of it? (yes/no) ");
    let answer = crate::dialog::Lines::read().next().await;
    match answer.unwrap_or_default().trim() {
        "y" | "yes" => Ok(()),
        _ => Err(Failure::Failed("nothing was approved".into())),
    }
}

async fn show_installed(options: &Options) -> Result<u8, Failure> {
    let installed = blocking(|store| Ok(store.installed())).await?;
    if options.json {
        let rows: Vec<Value> = installed.iter().map(shown).collect();
        text::print_json(&json!({ "plugins": rows }));
        return Ok(0);
    }
    if installed.is_empty() {
        eprintln!("No plugins. `evo plugins available` lists what can be installed.");
    }
    for plugin in &installed {
        let status = match (plugin.unapproved().is_empty(), plugin.enabled) {
            (false, _) => "asks",
            (true, true) => "on",
            (true, false) => "off",
        };
        let line = format!("{status:<5} {:<40} {}\n", plugin.id, plugin.version);
        text::print(&text::clean(&line));
    }
    Ok(0)
}

async fn show_available(options: &Options, search: Option<String>) -> Result<u8, Failure> {
    let part = search.unwrap_or_default().to_lowercase();
    let mut catalog = blocking(|store| Ok(store.catalog())).await?;
    catalog.retain(|entry| {
        let text = format!("{} {}", string(entry, "name"), string(entry, "description"));
        entry["error"].is_string() || text.to_lowercase().contains(&part)
    });
    if options.json {
        text::print_json(&json!({ "plugins": catalog }));
        return Ok(0);
    }
    if catalog.is_empty() {
        eprintln!("None. Add a marketplace with: evo plugins marketplaces --add <Git URL>");
    }
    for entry in &catalog {
        if let Some(error) = entry["error"].as_str() {
            let line = format!("{}: {error}", string(entry, "marketplace"));
            crate::ui::warn(&line);
            continue;
        }
        let mark = if entry["installed"].is_null() {
            ""
        } else {
            "(installed) "
        };
        let about = text::short(string(entry, "description"), 90);
        let line = format!("{:<40} {mark}{about}\n", string(entry, "id"));
        text::print(&text::clean(&line));
    }
    Ok(0)
}

async fn marketplaces(
    options: &Options,
    add: Option<String>,
    remove: Option<String>,
) -> Result<u8, Failure> {
    if let Some(source) = add {
        blocking(move |store| store.add_marketplace(&source).map(|_| ())).await?;
    }
    if let Some(name) = remove {
        blocking(move |store| store.remove_marketplace(&name)).await?;
    }
    let all = blocking(|store| Ok(store.marketplaces())).await?;
    if options.json {
        let rows: Vec<Value> = all
            .iter()
            .map(|one| json!({ "name": one.name, "source": one.source.display() }))
            .collect();
        text::print_json(&json!({ "marketplaces": rows }));
        return Ok(0);
    }
    for one in &all {
        let line = format!("{:<28} {}\n", one.name, one.source.display());
        text::print(&text::clean(&line));
    }
    Ok(0)
}
