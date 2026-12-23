//! `whooper store migrate`: moves what Whooper kept of dependency stores before eevee owned them to
//! eevee's folders (eevee's README, "Stores on a machine"), never deleting or rebuilding a store:
//!
//! - each environment file [repos."<owner>/<name>"] environment names goes to eevee's
//!   environments/<owner>/<name>.json, with Whooper's names for the work environments' keys
//!   (review_network, review_resources) as eevee's (work_network, work_resources), and, when its
//!   setup tests WHOOPER_STORE, `"variable": "WHOOPER_STORE"` in its store, so a build sets that as
//!   Whooper's did. Its recipe key stays as it was, which the move checks, so every store of it
//!   still fits. The file at the old path stays, as the backup; a file already at the new path is
//!   left as it is;
//! - the stores of <state>/stores/index.json go to eevee's index unchanged, with no `archives` or
//!   `settings_file`, which marks them as built in Whooper's layout; then the old index is copied
//!   to index.json.bak-<time> and renamed index.json.moved-to-eevee, so nothing reads it again.
//!   Each repo's last build record goes too, so a build that failed lately waits as it did;
//! - eevee's config gets [stores] build, the provider [whooper] review names, and budget_gb, from
//!   Whooper's old [review] store_budget_gb, where it names none, after a copy of it to
//!   config.toml.bak-<time>.
//!
//! It moves the stores only once every file moved, since eevee evicts the stores of a repo with no
//! file in its folder. It refuses while a build Whooper started runs, as that build would record its store in the old
//! index after the move. Running it again moves only what isn't there yet.

use std::fs;
use std::path::{Path, PathBuf};

use eevee_env::shared::Stores;
use eevee_env::stores::{Index, recipe_key};
use serde_json::{Value, json};

use crate::config::{self, Whooper};
use crate::fsx::{self, Result};
use crate::lock;

/// whooper store migrate.
pub fn migrate() -> Result<()> {
    let whooper = Whooper::load()?;
    let stores = crate::stores::shared()?;
    if !stores.owner() {
        crate::fail!(
            "whooper: {} belongs to another user, who alone moves stores into it",
            stores.folder().display()
        )
    }
    let old = whooper.state.join("stores");
    for dir in fsx::entries(&old) {
        let lock = dir.join("build.lock");
        if lock.is_file() && matches!(lock::try_exclusive(&lock), Ok(None)) {
            crate::fail!(
                "whooper: a store build Whooper started runs in {}; migrate once it ends",
                dir.display()
            )
        }
    }
    let stamp = jiff::Timestamp::now().strftime("%Y%m%d-%H%M%S").to_string();
    let (lines, left) = environment_files(&whooper, &stores)?;
    for line in lines {
        println!("{line}");
    }
    // eevee evicts the stores of a repo with no file in its folder, so the stores wait for them.
    if left {
        crate::fail!(
            "whooper: an environment file didn't move, so the stores stay where they are; mend it and run whooper store migrate again"
        )
    }
    println!("{}", index(&old, &stores, &stamp)?);
    for line in build_records(&whooper, &old, &stores) {
        println!("{line}");
    }
    for line in eevee_config(&whooper, &stores, &stamp)? {
        println!("{line}");
    }
    Ok(())
}

/// Moves each environment file the config names; a line for each, and whether one didn't move.
fn environment_files(whooper: &Whooper, stores: &Stores) -> Result<(Vec<String>, bool)> {
    let dir = config::config_path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let (mut lines, mut left) = (vec![], false);
    for (repo, table) in config::table(&whooper.values, "repos") {
        let Some(name) = table.get("environment").and_then(Value::as_str) else {
            continue;
        };
        let from = dir.join(name);
        let to = stores
            .environment_path(repo)
            .map_err(|e| fsx::Exit::new(1, format!("whooper: {e}")))?;
        lines.push(match move_file(&from, &to) {
            Ok(line) => format!("{repo}: {line}"),
            Err(why) => {
                left = true;
                format!("{repo}: left {} where it is: {why}", from.display())
            }
        });
    }
    Ok((lines, left))
}

/// Writes the file at from, in Whooper's old names, to to in eevee's, unless one is there.
fn move_file(from: &Path, to: &Path) -> std::result::Result<String, String> {
    if to.exists() {
        return Ok(format!("{} is there already, as it is", to.display()));
    }
    let text = fs::read_to_string(from).map_err(|e| format!("can't read it: {e}"))?;
    let (moved, old_key) = convert(&text)?;
    let new = crate::environment_file::parse(&moved)?;
    if recipe_key(&new.0) != old_key {
        return Err("its store's recipe would change, so its stores would no longer fit".into());
    }
    let parent = to.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    fs::write(to, moved).map_err(|e| format!("can't write {}: {e}", to.display()))?;
    Ok(format!("moved {} to {}", from.display(), to.display()))
}

/// text, an environment file in Whooper's old names, in eevee's, and its recipe key as it was.
fn convert(text: &str) -> std::result::Result<(String, Option<String>), String> {
    let old = crate::environment_file::parse_legacy(text)?;
    let mut value: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let object = value.as_object_mut().ok_or("it is not a JSON object")?;
    let mut renamed = serde_json::Map::new();
    for (key, v) in std::mem::take(object) {
        let key = match key.as_str() {
            "review_network" => "work_network".to_string(),
            "review_resources" => "work_resources".to_string(),
            _ => key,
        };
        renamed.insert(key, v);
    }
    *object = renamed;
    let tests_variable = regex::Regex::new(&format!(r"\b{}\b", crate::stores::LEGACY_VARIABLE))
        .expect("a valid regex");
    let setups = [
        &object.get("setup"),
        &object.get("store").and_then(|s| s.get("setup")),
    ]
    .iter()
    .filter_map(|s| s.map(Value::to_string))
    .collect::<String>();
    if tests_variable.is_match(&setups)
        && let Some(store) = object.get_mut("store").and_then(Value::as_object_mut)
        && !store.contains_key("variable")
    {
        store.insert("variable".into(), json!(crate::stores::LEGACY_VARIABLE));
    }
    Ok((fsx::pretty(&value) + "\n", recipe_key(&old.0)))
}

/// Moves the old index's stores to eevee's, under both indexes' flocks; says what it did.
fn index(old: &Path, stores: &Stores, stamp: &str) -> Result<String> {
    let path = old.join("index.json");
    if !path.is_file() {
        return Ok(format!("{} isn't there: no stores to move", path.display()));
    }
    let _held = fsx::folder_lock(old)?;
    let moving = Index::new(&path).read();
    let added = stores
        .index()
        .change(|all| {
            let mut added = 0;
            for store in &moving {
                if !all.iter().any(|s| s.snapshot == store.snapshot) {
                    all.push(store.clone());
                    added += 1;
                }
            }
            added
        })
        .map_err(|e| fsx::Exit::new(1, format!("whooper: couldn't write eevee's index: {e}")))?;
    fs::copy(&path, old.join(format!("index.json.bak-{stamp}")))?;
    fs::rename(&path, old.join("index.json.moved-to-eevee"))?;
    Ok(format!(
        "moved {added} of {} stores to {} (the old index is in {})",
        moving.len(),
        stores.index().path().display(),
        old.join(format!("index.json.bak-{stamp}")).display()
    ))
}

/// Copies each configured repo's last build record, in Whooper's folder <owner>-<name>, to eevee's
/// folder of its builds, <owner>/<name>, unless one is there.
fn build_records(whooper: &Whooper, old: &Path, stores: &Stores) -> Vec<String> {
    let mut lines = vec![];
    for (repo, _) in config::table(&whooper.values, "repos") {
        let record = old.join(repo.replace('/', "-")).join("build.json");
        if !record.is_file() {
            continue;
        }
        let to: PathBuf = stores.folder().join("repos").join(repo).join("build.json");
        if to.exists() {
            continue;
        }
        let copied = fs::create_dir_all(to.parent().unwrap_or(Path::new(".")))
            .and_then(|()| fs::copy(&record, &to));
        lines.push(match copied {
            Ok(_) => format!("copied {} to {}", record.display(), to.display()),
            Err(e) => format!("couldn't copy {}: {e}", record.display()),
        });
    }
    lines
}

/// Sets, in eevee's config, [stores] build to the provider [whooper] review names, and budget_gb to
/// Whooper's old [review] store_budget_gb, where it names none, after a copy of it; says what it
/// did.
fn eevee_config(whooper: &Whooper, stores: &Stores, stamp: &str) -> Result<Vec<String>> {
    let path = stores.config().path().to_path_buf();
    let text = fs::read_to_string(&path).unwrap_or_default();
    let mut document: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e| fsx::Exit::new(1, format!("whooper: {} is not TOML: {e}", path.display())))?;
    let section = eevee_env::shared::SECTION;
    let table = document
        .entry(section)
        .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()))
        .as_table_mut()
        .ok_or_else(|| {
            fsx::Exit::new(
                1,
                format!("whooper: [{section}] in {} is not a table", path.display()),
            )
        })?;
    let mut lines = vec![];
    if let Some(build) = table.get("build").and_then(|v| v.as_str()) {
        lines.push(format!("eevee builds stores on {build} already"));
    } else if let Some(review) = config::provider_for("review")? {
        table.insert("build", toml_edit::value(review.name.clone()));
        lines.push(format!("set [{section}] build = \"{}\"", review.name));
    } else {
        lines.push(
            "reviews run on this Mac, so eevee's config names no provider to build stores on"
                .into(),
        );
    }
    let old_budget = config::table(&whooper.values, "review")
        .get("store_budget_gb")
        .and_then(Value::as_f64);
    if let Some(gb) = old_budget.filter(|_| !table.contains_key("budget_gb")) {
        table.insert("budget_gb", toml_edit::value(gb));
        lines.push(format!(
            "set [{section}] budget_gb = {gb}, from [review] store_budget_gb, which you may delete from {}",
            config::config_path().display()
        ));
    }
    let changed = document.to_string();
    if changed != text {
        if path.exists() {
            fs::copy(
                &path,
                path.with_file_name(format!("config.toml.bak-{stamp}")),
            )?;
        }
        // Written beside it and read back as eevee reads it before it takes the config's place.
        let new = path.with_file_name(".config.toml.migrate");
        fs::write(&new, &changed)?;
        if let Err(e) = eevee_sandbox::config::Config::load_from(&new) {
            let _ = fs::remove_file(&new);
            crate::fail!("whooper: eevee's config wouldn't read after the move: {e}")
        }
        fs::rename(&new, &path)?;
        lines.push(format!("wrote {}", path.display()));
    }
    Ok(lines)
}
