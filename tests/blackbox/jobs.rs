//! Black-box tests of the jobs Whooper runs as chats (src/ask_chat.rs's start_job): a swarm's agents
//! (src/swarm.rs) and a capture of the change (src/capture.rs), each a chat whose first message is
//! its brief, run by the host the command starts, on eevee's stand-in for the CLI's session. The fix
//! agent's chat is tested in fixes.rs.

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use crate::common::*;
use serde_json::{Value, json};

const RUN_ID: &str = "20310727T010246Z-12";

/// A finished review of sample-org/plain-repo#12 that a job can check out.
struct Jobs {
    w: Whooper,
    run: PathBuf,
}

impl Jobs {
    fn new() -> Jobs {
        let w = Whooper::new();
        let (_, base) = w.pull_request(&[("a.txt", "one\n")], &[("a.txt", "one\ntwo\n")]);
        let head = w.git(&w.root().join("origin"), &["rev-parse", "pr-12"]);
        let run = w.state.join("runs").join(RUN_ID);
        fs::create_dir_all(&run).unwrap();
        fs::write(
            run.join("run.json"),
            json!({"repo": "sample-org/plain-repo", "pr": 12, "head_sha": head,
                   "merge_base": base, "run_id": RUN_ID, "agent": "claude"})
            .to_string(),
        )
        .unwrap();
        fs::write(
            run.join("findings.json"),
            json!({"status": "reviewed", "skip_reason": "",
                   "approval": {"verdict": "approve_once_ci_passes", "reason": "Fine."},
                   "findings": []})
            .to_string(),
        )
        .unwrap();
        for name in ["log.md", "github.json", "diff.patch", "transcript.jsonl"] {
            fs::write(run.join(name), format!("the review's {name}")).unwrap();
        }
        // Each session records the folder it works in and the model it runs on.
        w.session_stand_in(
            "claude",
            r#"fakes="${0%/*}"
pwd >> "$fakes/cwds"
model=; previous=
for arg; do [ "$previous" = --model ] && model="$arg"; case "$arg" in --model=*) model="${arg#--model=}";; esac; previous="$arg"; done
echo "$model" >> "$fakes/models""#,
        );
        Jobs { w, run }
    }

    /// The repo's checkout folders.
    fn checkouts(&self) -> PathBuf {
        self.w
            .root()
            .join("cache/whooper/checkouts/sample-org-plain-repo")
    }

    /// Runs whooper with args, which must succeed, and returns what it printed as JSON.
    fn started(&self, args: &[&str]) -> Value {
        let out = self.w.run(args);
        let (code, stdout, stderr) = text(&out);
        assert_eq!(code, Some(0), "{args:?}: {stderr}");
        serde_json::from_str(&stdout).unwrap()
    }

    /// The review's chats as whooper show --asks lists them.
    fn chats(&self) -> Vec<Value> {
        let shown: Value = serde_json::from_str(&self.w.ok(&["show", RUN_ID, "--asks"])).unwrap();
        shown["chats"].as_array().cloned().unwrap_or_default()
    }

    /// Chat id once its last turn ended.
    fn ended(&self, id: &str) -> Value {
        let mut chat = Value::Null;
        wait_for(&format!("chat {id}'s turn to end"), || {
            chat = self
                .chats()
                .into_iter()
                .find(|c| c["id"] == id)
                .unwrap_or_default();
            chat["chat"]["status"] == "idle"
                && chat["chat"]["items"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|i| i["kind"] == "ended"))
        });
        chat
    }

    /// The text of the chat's first message.
    fn brief(chat: &Value) -> String {
        chat["chat"]["items"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    fn recorded(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.w.fakes.join(name))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }

    /// The review's captures as whooper show lists them, once none is capturing.
    fn captures(&self) -> Vec<Value> {
        let mut captures = Vec::new();
        wait_for("the captures to end", || {
            let shown: Value = serde_json::from_str(&self.w.ok(&["show", RUN_ID])).unwrap();
            captures = shown["captures"].as_array().cloned().unwrap_or_default();
            captures.iter().all(|c| c["status"] != "capturing")
        });
        captures
    }
}

fn text(o: &Output) -> (Option<i32>, String, String) {
    (
        o.status.code(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn a_swarm_starts_one_chat_per_angle_each_in_a_swarm_folder_of_its_own() {
    let j = Jobs::new();
    // eevee's stand-in reads words such as "slow" and "fail" in a message as what to do, which
    // the failures angle's brief holds, so the three angles here have none.
    let started = j.started(&[
        "swarm",
        RUN_ID,
        "--agents",
        "3",
        "--angles",
        "inputs,callers,concurrency",
        "--json",
    ]);
    let agents = started["asks"].as_array().unwrap();
    let angles: Vec<&str> = agents
        .iter()
        .map(|s| s["angle"].as_str().unwrap())
        .collect();
    assert_eq!(angles, ["inputs", "callers", "concurrency"]);
    for (agent, title) in agents.iter().zip([
        "Edge-case inputs",
        "Callers and stored data",
        "Concurrency and ordering",
    ]) {
        assert_eq!(agent["title"], title);
        let chat = j.ended(agent["chat"].as_str().unwrap());
        assert_eq!(chat["kind"], "swarm");
        assert_eq!(chat["angle"], agent["angle"]);
        let brief = Jobs::brief(&chat);
        assert!(
            brief.starts_with(&format!(
                "Swarm mode: try to break this pull request. Your angle: {title}."
            )),
            "{brief}"
        );
        assert!(brief.contains("Push, post, and comment nowhere."));
        assert_eq!(chat["chat"]["items"][1]["kind"], "assistant");
    }
    // Each worked in a swarm folder of its own, and none took the user's ask folders.
    let mut folders = j.recorded("cwds");
    folders.sort();
    let top = j.checkouts();
    let expected: Vec<String> = (0..3)
        .map(|k| {
            fs::canonicalize(top.join(format!("swarm-{k}/head")))
                .unwrap()
                .display()
                .to_string()
        })
        .collect();
    assert_eq!(folders, expected);
    assert!(!top.join("ask-0/ask.json").exists());

    // A follow-up in a swarm agent's chat goes on in its swarm folder, resuming its session.
    let first = agents[0]["chat"].as_str().unwrap();
    let folder = (0..3)
        .map(|k| top.join(format!("swarm-{k}")))
        .find(|f| {
            read_json(&f.join("ask.json"))["conversation"] == format!("{RUN_ID}/chat-{first}")
        })
        .expect("the first agent's chat holds a swarm folder");
    fs::remove_file(j.w.fakes.join("cwds")).unwrap();
    j.w.ok(&[
        "ask",
        RUN_ID,
        "--chat",
        first,
        "Which test shows it?",
        "--wait",
    ]);
    assert_eq!(
        j.recorded("cwds"),
        [fs::canonicalize(folder.join("head"))
            .unwrap()
            .display()
            .to_string()]
    );
}

#[test]
fn swarm_refuses_what_it_cannot_start() {
    let j = Jobs::new();
    for (args, says) in [
        (
            vec!["swarm", RUN_ID, "--agents", "0"],
            "--agents takes a number from 1 to 6, not 0",
        ),
        (
            vec!["swarm", RUN_ID, "--agents", "7"],
            "--agents takes a number from 1 to 6, not 7",
        ),
        (vec!["swarm"], "usage: whooper swarm <run-id>"),
        (
            vec!["swarm", RUN_ID, "--angles", "inputs,nope"],
            "no swarm angle nope",
        ),
        (
            vec!["swarm", "20310727T010246Z-99"],
            "no run 20310727T010246Z-99",
        ),
    ] {
        let (code, _, stderr) = text(&j.w.run(&args));
        assert_eq!(code, Some(1), "{args:?}");
        assert!(stderr.contains(says), "{args:?}: {stderr}");
    }
    assert!(j.chats().is_empty());
}

#[test]
fn swarm_options_pick_its_angles_ai_model_and_time_limit_which_follow_ups_keep() {
    let j = Jobs::new();
    let started = j.started(&[
        "swarm",
        RUN_ID,
        "--angles",
        "trust,tests",
        "--agents",
        "2",
        "--ai",
        "claude",
        "--model",
        "swarm-model",
        "--timeout",
        "5",
        "--json",
    ]);
    let chats: Vec<String> = started["asks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["chat"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(started["asks"][0]["angle"], "trust");
    assert_eq!(started["asks"][1]["angle"], "tests");
    for id in &chats {
        let chat = j.ended(id);
        assert_eq!(chat["agent"], "claude");
        assert_eq!(chat["model"], "swarm-model");
        assert_eq!(chat["timeout_minutes"], 5.0);
    }
    assert_eq!(j.recorded("models"), ["swarm-model", "swarm-model"]);
    // A follow-up from the page, with none of the swarm's options, stays on its model.
    j.w.ok(&["ask", RUN_ID, "--chat", &chats[0], "Which line?", "--wait"]);
    assert_eq!(j.recorded("models").last().unwrap(), "swarm-model");
}

#[test]
fn the_configs_swarm_table_sets_how_many_agents_their_angles_and_model() {
    let j = Jobs::new();
    j.w.set_config(
        "[agents.claude]\n",
        "[swarm]\nagents = 1\nangles = [\"callers\", \"inputs\"]\n\n[agents.claude]\nswarm_model = \"config-swarm-model\"\n",
    );
    let started = j.started(&["swarm", RUN_ID, "--json"]);
    assert_eq!(started["asks"].as_array().unwrap().len(), 1);
    assert_eq!(started["asks"][0]["angle"], "callers");
    let chat = j.ended(started["asks"][0]["chat"].as_str().unwrap());
    assert_eq!(chat["model"], "config-swarm-model");
    assert_eq!(j.recorded("models"), ["config-swarm-model"]);
    // More agents than angles is refused.
    let (code, _, stderr) = text(&j.w.run(&["swarm", RUN_ID, "--agents", "3"]));
    assert_eq!(code, Some(1));
    assert!(
        stderr.contains("3 agents need 3 angles, and only 2 are chosen: callers, inputs"),
        "{stderr}"
    );
}

#[test]
fn a_job_waits_while_the_review_runs() {
    let j = Jobs::new();
    // A live whooper review holds the PR's lock, which names the run.
    let lock = j.w.state.join("locks/sample-org-plain-repo-12");
    let mut holder = j.w.holder("whooper-review");
    j.w.hold(&lock, holder.id());
    fs::write(lock.join("run_id"), format!("{RUN_ID}\n")).unwrap();
    let out = j.w.run(&["capture", RUN_ID]);
    holder.kill().unwrap();
    holder.wait().unwrap();
    let (code, _, stderr) = text(&out);
    assert_eq!(code, Some(1));
    assert!(stderr.contains("the review is still running"), "{stderr}");
    assert!(j.chats().is_empty());
    assert!(!j.run.join("captures/1").exists());
}

/// A PNG of width by height pixels, white but for a red square at (8..16, 8..16) when marked.
fn png(width: u32, height: u32, marked: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let pixels: Vec<u8> = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            if marked && (8..16).contains(&x) && (8..16).contains(&y) {
                [255, 0, 0]
            } else {
                [255, 255, 255]
            }
        })
        .collect();
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&pixels).unwrap();
    writer.finish().unwrap();
    bytes
}

/// A capture's agent that saves a screenshot frame and a text frame in .whooper-capture in its
/// working directory as its session starts, writing capture.json as capture says: "json" as the
/// schema asks, "none" not at all, or any other text as written.
fn capture_agent(j: &Jobs, capture: &str) {
    fs::write(j.w.fakes.join("base.png"), png(40, 30, false)).unwrap();
    fs::write(j.w.fakes.join("head.png"), png(40, 30, true)).unwrap();
    let written = match capture {
        "json" => json!({"status": "captured", "summary": "The badge turns red and the count goes up.", "frames": [
            {"title": "Badge", "kind": "image", "base": "base/1.png", "head": "head/1.png", "how": "chrome --window-size=40,30 /badge", "note": "the corner"},
            {"title": "Count", "kind": "text", "base": "base/2.txt", "head": "head/2.txt", "how": "widgets count"},
        ]}).to_string(),
        other => other.to_string(),
    };
    fs::write(j.w.fakes.join("capture.json"), written).unwrap();
    j.w.session_stand_in(
        "claude",
        &format!(
            r#"fakes="${{0%/*}}"
pwd >> "$fakes/cwds"
dir="$PWD/.whooper-capture"
mkdir -p "$dir/base" "$dir/head"
cp "$fakes/base.png" "$dir/base/1.png"
cp "$fakes/head.png" "$dir/head/1.png"
printf 'name: badge\ncount: 3\n' > "$dir/base/2.txt"
printf 'name: badge\ncount: 4\n' > "$dir/head/2.txt"
[ "{capture}" = none ] || cp "$fakes/capture.json" "$dir/capture.json""#
        ),
    );
}

#[test]
fn a_capture_saves_frames_that_show_with_red_boxes_on_what_differs() {
    let j = Jobs::new();
    capture_agent(&j, "json");
    let started = j.started(&["capture", RUN_ID, "--json"]);
    assert_eq!(started["capture"], 1);
    let id = started["chat"].as_str().unwrap();
    let chat = j.ended(id);
    assert_eq!(chat["kind"], "capture");
    assert_eq!(chat["capture"], 1);
    let brief = Jobs::brief(&chat);
    assert!(
        brief.starts_with("Change capture: show what this change does by running it"),
        "{brief}"
    );
    assert!(
        brief.contains("Save each pair in .whooper-capture/ in your working directory"),
        "{brief}"
    );
    // It worked in a swarm folder, not the user's ask folders.
    assert_eq!(
        j.recorded("cwds"),
        [fs::canonicalize(j.checkouts().join("swarm-0/head"))
            .unwrap()
            .display()
            .to_string()]
    );

    let capture = &j.captures()[0];
    assert_eq!(capture["id"], 1);
    assert_eq!(capture["chat"], id);
    assert_eq!(capture["status"], "captured", "{capture}");
    assert_eq!(
        capture["summary"],
        "The badge turns red and the count goes up."
    );
    let image = &capture["frames"][0];
    assert_eq!(image["base_size"], json!({"width": 40, "height": 30}));
    assert_eq!(
        image["boxes"],
        json!([{"x": 8, "y": 8, "width": 8, "height": 8}])
    );
    assert_eq!(image["problem"], Value::Null);
    let text_frame = &capture["frames"][1];
    assert_eq!(text_frame["base_changed"], json!([1]));
    assert_eq!(text_frame["head_changed"], json!([1]));
    // The frames moved from the agent's workspace into the run, and Whooper keeps the boxes until
    // capture.json changes.
    assert!(j.run.join("captures/1/head/1.png").is_file());
    assert!(j.run.join("captures/1/boxes.json").is_file());
    let head: Value =
        serde_json::from_str(&j.w.ok(&["show", RUN_ID, "--capture", "1", "0", "head"])).unwrap();
    assert!(
        head["data_url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,iVBORw0KGgo"),
        "{head}"
    );
    let base: Value =
        serde_json::from_str(&j.w.ok(&["show", RUN_ID, "--capture", "1", "1", "base"])).unwrap();
    assert_eq!(base["text"], "name: badge\ncount: 3\n");
}

#[test]
fn a_capture_without_a_capture_json_that_fits_failed_and_says_why() {
    for (written, why) in [
        ("none", "the agent ended without writing capture.json"),
        (
            "{\"status\": \"captured\", \"summary\": \"x\", \"frames\": []}",
            "capture.json says captured but lists no frame",
        ),
        ("{\"status\": \"done\"}", "capture.json"),
    ] {
        let j = Jobs::new();
        capture_agent(&j, written);
        j.started(&["capture", RUN_ID, "--json"]);
        let capture = &j.captures()[0];
        assert_eq!(capture["status"], "failed", "{written}");
        assert!(
            capture["problem"].as_str().unwrap().contains(why),
            "{written}: {capture}"
        );
    }
    // A frame naming a file outside the capture's folder shows its problem, and show refuses the file.
    let j = Jobs::new();
    fs::write(j.w.root().join("secret.txt"), "secret\n").unwrap();
    capture_agent(&j, &json!({"status": "captured", "summary": "x", "frames": [
        {"title": "Out", "kind": "text", "base": "../../../../secret.txt", "head": "head/2.txt", "how": "cat"},
    ]}).to_string());
    j.started(&["capture", RUN_ID, "--json"]);
    let capture = &j.captures()[0];
    assert_eq!(capture["status"], "captured");
    assert!(
        capture["frames"][0]["problem"]
            .as_str()
            .unwrap()
            .contains("is not in the capture's folder")
    );
    let (code, _, stderr) = text(&j.w.run(&["show", RUN_ID, "--capture", "1", "0", "base"]));
    assert_eq!(code, Some(1));
    assert!(
        stderr.contains("is not in the capture's folder"),
        "{stderr}"
    );
}

#[test]
fn capture_refuses_what_it_cannot_start() {
    let j = Jobs::new();
    for (args, why) in [
        (
            vec!["capture", RUN_ID, "--agents", "2"],
            "usage: whooper capture <run-id>",
        ),
        (vec!["capture"], "usage: whooper capture <run-id>"),
        (
            vec!["show", RUN_ID, "--capture", "1", "0", "middle"],
            "capture 1 has no middle side of frame 0",
        ),
    ] {
        let (code, _, stderr) = text(&j.w.run(&args));
        assert_eq!(code, Some(1), "{args:?}: {stderr}");
        assert!(stderr.contains(why), "{args:?}: {stderr}");
    }
}

#[test]
fn a_follow_up_in_a_captures_chat_collects_its_frames_again() {
    let j = Jobs::new();
    // The first turn fails before it saves anything; the follow-up captures.
    capture_agent(&j, "json");
    let capturing = fs::read_to_string(j.w.fakes.join("claude")).unwrap();
    fs::write(
        j.w.fakes.join("claude"),
        capturing.replacen(
            "fakes=\"${0%/*}\"\n",
            "fakes=\"${0%/*}\"\nif [ ! -e \"$fakes/failed-once\" ]; then touch \"$fakes/failed-once\"; echo 'the agent crashed' >&2; exit 1; fi\n",
            1,
        ),
    )
    .unwrap();
    let started = j.started(&["capture", RUN_ID, "--json"]);
    let id = started["chat"].as_str().unwrap();
    assert_eq!(j.captures()[0]["status"], "failed");
    j.w.ok(&["ask", RUN_ID, "--chat", id, "Try again.", "--wait"]);
    let capture = &j.captures()[0];
    assert_eq!(capture["status"], "captured", "{capture}");
    assert!(j.run.join("captures/1/head/1.png").is_file());
}
