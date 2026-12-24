//! whooper capture: shows what a review's change does by running it. An agent, a chat in a swarm
//! checkout of its own (ask_workspace::Pool::Swarm) on the swarm's AI and model, runs the same
//! scenarios at the merge base and at the head, saves each pair of screenshots or outputs as a frame
//! in captures/<n>/ in the run folder, and lists them in captures/<n>/capture.json
//! (schemas/capture.json). Whooper reads the frames for the page and draws red boxes around what
//! differs between each frame's two sides: the regions of pixels that changed in a screenshot, and
//! the lines that changed in an output. It does not judge whether a difference matters; the frame's
//! note and the review do.

use std::fs;
use std::path::{Path, PathBuf};

use eevee::events::EndReason;
use serde_json::{Value, json};

use crate::config::Whooper;
use crate::fsx::{self, Exit, Result};

/// The folder of a run's captures, each in a numbered folder of its own.
pub const DIR: &str = "captures";
/// What a capture's agent writes last in the capture's folder.
pub const FILE: &str = "capture.json";
/// Where a capture's agent saves its frames: a folder in its working directory, the head checkout of
/// its workspace, the only place its mode lets it write. As its chat's session closes after each
/// turn, collect moves what it saved there into the capture's folder in the run.
pub const OUT: &str = ".whooper-capture";
/// The most a capture's agent may save, so a runaway one cannot fill the disk with the run.
const MAX_SAVED_BYTES: u64 = 200 * 1024 * 1024;
/// Whooper's boxes for a capture's frames, kept beside capture.json until it changes.
const BOXES: &str = "boxes.json";
/// The largest screenshot and output Whooper reads, so one huge file cannot stall the page.
const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_TEXT_BYTES: u64 = 256 * 1024;
const MAX_PIXELS: u64 = 40_000_000;
/// The side of the squares a screenshot's pixels are compared in: a square with a changed pixel is
/// changed, and changed squares at most one square apart share a box.
const CELL: usize = 8;
/// How far a pixel's red, green, blue, or alpha must move, out of 255, to count as changed, so
/// antialiasing and compression noise draw no box.
const PIXEL_THRESHOLD: u8 = 32;
/// The most boxes a frame draws: the largest, so a page that changed all over stays readable.
const MAX_BOXES: usize = 40;
/// The longest outputs compared line by line; longer ones are boxed whole.
const MAX_DIFF_CELLS: usize = 4_000_000;

fn die(message: impl Into<String>) -> Exit {
    Exit::new(1, format!("whooper-capture: {}", message.into()))
}

/// The folder of capture n of run.
pub fn folder(run: &Path, n: u64) -> PathBuf {
    run.join(DIR).join(n.to_string())
}

/// The headless browser a capture agent can take screenshots with, when the Mac has Chrome.
fn chrome() -> Option<&'static str> {
    const CHROME: &str = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
    Path::new(CHROME).exists().then_some(CHROME)
}

/// The question a capture's ask asks: show what the change does, at base and head, saving the frames
/// in OUT in its working directory.
pub fn brief() -> String {
    let browser = match chrome() {
        Some(path) => format!(
            "For a screenshot, run headless Chrome the same way at both: `\"{path}\" --headless=new --disable-gpu --hide-scrollbars --window-size=1280,800 --screenshot=<file.png> <url>`, or the repo's Playwright when a page needs clicks first."
        ),
        None => "For a screenshot, use a headless browser the repo already has, such as its Playwright, the same way at both.".to_string(),
    };
    format!(
        "Change capture: show what this change does by running it, so the reviewer can see it instead of reading about it. Your workspace has the head checked out and the merge base beside it.

1. Decide what the change does that running code can show: a page or component that renders differently, a command's output, an API response, a generated file, an error message, a log line, a number. Pick at most 8 scenarios that show it, most telling first. If running code shows nothing the change does, as for a pure refactor or a docs change, write capture.json with status not_showable and say why in summary, and stop.
2. For each scenario, make the same thing at the merge base and at the head: the same command, inputs, data, URL, window size, and seed, so the only difference is the change. Start the repo's services with ask-setup when a scenario needs them. Replace what differs on every run, such as timestamps, IDs, ports, and temp paths, with fixed text, so only the change shows as a difference.
3. Save each pair in {OUT}/ in your working directory, the head checkout (make the folder): base/<k>.png and head/<k>.png for a screenshot, both the same size; base/<k>.txt and head/<k>.txt for text. A scenario the change adds has no base file, and one it removes has no head file. {browser} Prefer text for anything that is text: a terminal, JSON, a log.
4. Write {OUT}/capture.json last, as schemas/capture.json in Whooper's folder says, with each frame's files relative to {OUT}: {{\"status\": \"captured\", \"summary\": \"…\", \"frames\": [{{\"title\": \"…\", \"kind\": \"image\" or \"text\", \"base\": \"base/1.png\" or null, \"head\": \"head/1.png\" or null, \"how\": \"the command or URL and inputs\", \"note\": \"what to look at\"}}]}}. Whooper draws red boxes around what differs between each frame's two sides, and moves {OUT} into the review's record when you finish.

Your answer: the summary, and for each frame what it shows and how you made it. Change nothing outside your workspace; push, post, and comment nowhere."
    )
}

/// whooper capture <run-id> [--ai AI] [--model M] [--timeout MIN] [--json]: starts a capture agent
/// on the review, a chat whose brief a host runs after this command ends (ask_chat::start_job),
/// saying which chat and capture it is. --ai, --model, and --timeout replace the swarm's, which it
/// runs on otherwise (swarm::Options::job).
pub fn capture(args: &[String]) -> Result<()> {
    let usage =
        || die("usage: whooper capture <run-id> [--ai AI] [--model M] [--timeout MIN] [--json]");
    let (mut run_id, mut options, mut as_json) = (None, crate::swarm::Options::default(), false);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--json" => as_json = true,
            "--agents" | "--angles" => return Err(usage()),
            _ if options.take("", arg, &mut rest)? => {}
            _ if run_id.is_none() && !arg.starts_with("--") => run_id = Some(arg.clone()),
            _ => return Err(usage()),
        }
    }
    let run_id = run_id.ok_or_else(usage)?;
    let whooper = Whooper::load()?;
    let run = crate::status::run_dir(&whooper.state, &run_id, "whooper-capture")?;
    let (n, chat) = start(&whooper, &run, &run_id, &options)?;
    if as_json {
        println!(
            "{}",
            fsx::pretty(&json!({"run_id": run_id, "capture": n, "chat": chat.as_str()}))
        );
    } else {
        println!(
            "Started capturing the change in chat {chat}; its frames show on the review page once it is done."
        );
    }
    Ok(())
}

/// Starts a capture of run's change (whooper capture): makes the capture's folder, under the next free
/// number, and starts its chat with options' settings; returns the capture's number and the chat's id.
pub fn start(
    whooper: &Whooper,
    run: &Path,
    run_id: &str,
    options: &crate::swarm::Options,
) -> Result<(u64, eevee_chat::ChatId)> {
    // Two captures started at once each take their own number.
    fs::create_dir_all(run.join(DIR))?;
    let mut n: u64 = 1;
    while let Err(e) = fs::create_dir(folder(run, n)) {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(e.into());
        }
        n += 1;
    }
    let job = options.job(whooper, crate::ask_chat::Kind::Capture { n });
    match crate::ask_chat::start_job(&whooper.state, run, run_id, job, &brief()) {
        Ok(chat) => Ok((n, chat)),
        Err(e) => {
            let _ = fs::remove_dir_all(folder(run, n));
            Err(Exit::new(
                e.code,
                e.message.replacen("whooper-ask:", "whooper-capture:", 1),
            ))
        }
    }
}

/// Moves what a capture's agent saved in OUT in its working directory, head, into the capture's
/// folder in the run, replacing what an earlier ask of its conversation saved: each regular file,
/// keeping its path under OUT, while all of them come to at most MAX_SAVED_BYTES; links and the rest
/// stay behind. Returns how many files it moved, or why it moved none.
pub fn collect(head: &Path, folder: &Path) -> std::result::Result<usize, String> {
    let from = head.join(OUT);
    if !from.is_dir() {
        return Ok(0);
    }
    let mut files = Vec::new();
    let mut stack = vec![from.clone()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).map_err(|e| e.to_string())?.flatten() {
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            if kind.is_dir() {
                stack.push(entry.path());
            } else if kind.is_file() {
                files.push(entry.path());
            }
        }
    }
    let total: u64 = files
        .iter()
        .filter_map(|f| fs::metadata(f).ok())
        .map(|m| m.len())
        .sum();
    if total > MAX_SAVED_BYTES {
        return Err(format!(
            "it saved {} MB, over Whooper's {} MB",
            total / 1024 / 1024,
            MAX_SAVED_BYTES / 1024 / 1024
        ));
    }
    let _ = fs::remove_dir_all(folder);
    fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    for file in &files {
        let to = folder.join(file.strip_prefix(&from).expect("under from"));
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::copy(file, &to).map_err(|e| e.to_string())?;
    }
    Ok(files.len())
}

/// A decoded screenshot: its size and its pixels as RGBA, 4 bytes each, row by row.
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// A box around a region that differs, in the head's pixels, which are the base's too: both sides
/// are drawn at the same size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

/// Reads a PNG, of any color type and bit depth, as RGBA.
fn decode(path: &Path) -> std::result::Result<Image, String> {
    let size = fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > MAX_IMAGE_BYTES {
        return Err(format!(
            "it is {} MB, over Whooper's {} MB",
            size / 1024 / 1024,
            MAX_IMAGE_BYTES / 1024 / 1024
        ));
    }
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| format!("not a PNG: {e}"))?;
    let (w, h) = (reader.info().width as u64, reader.info().height as u64);
    if w * h > MAX_PIXELS {
        return Err(format!("it is {w}×{h} pixels, too large to compare"));
    }
    let mut buf = vec![0; reader.output_buffer_size().ok_or("its size overflows")?];
    let frame = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("not a PNG: {e}"))?;
    let pixels = &buf[..frame.buffer_size()];
    let rgba = match frame.color_type {
        png::ColorType::Rgba => pixels.to_vec(),
        png::ColorType::Rgb => pixels
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => pixels
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Grayscale => pixels.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err("its palette was not expanded".into()),
    };
    Ok(Image {
        width: frame.width as usize,
        height: frame.height as usize,
        rgba,
    })
}

/// The boxes around what differs between two screenshots: the squares of CELL pixels where a pixel
/// moved more than PIXEL_THRESHOLD, or where only one side has pixels, as when the head grew taller,
/// grouped when at most one square apart, the MAX_BOXES largest, top to bottom.
pub fn image_boxes(base: &Image, head: &Image) -> Vec<Rect> {
    let (width, height) = (base.width.max(head.width), base.height.max(head.height));
    let (cols, rows) = (width.div_ceil(CELL), height.div_ceil(CELL));
    let mut changed = vec![false; cols * rows];
    fn pixel(image: &Image, x: usize, y: usize) -> Option<&[u8]> {
        (x < image.width && y < image.height).then(|| {
            let i = (y * image.width + x) * 4;
            &image.rgba[i..i + 4]
        })
    }
    for y in 0..height {
        for x in 0..width {
            let cell = (y / CELL) * cols + x / CELL;
            if changed[cell] {
                continue;
            }
            changed[cell] = match (pixel(base, x, y), pixel(head, x, y)) {
                (Some(a), Some(b)) => a
                    .iter()
                    .zip(b)
                    .any(|(p, q)| p.abs_diff(*q) > PIXEL_THRESHOLD),
                _ => true,
            };
        }
    }
    let mut seen = vec![false; cols * rows];
    let mut boxes = Vec::new();
    for start in 0..cols * rows {
        if !changed[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        let mut stack = vec![start];
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
        while let Some(cell) = stack.pop() {
            let (cx, cy) = (cell % cols, cell / cols);
            (x0, y0, x1, y1) = (x0.min(cx), y0.min(cy), x1.max(cx), y1.max(cy));
            for ny in cy.saturating_sub(2)..=(cy + 2).min(rows - 1) {
                for nx in cx.saturating_sub(2)..=(cx + 2).min(cols - 1) {
                    let next = ny * cols + nx;
                    if changed[next] && !seen[next] {
                        seen[next] = true;
                        stack.push(next);
                    }
                }
            }
        }
        let (x, y) = (x0 * CELL, y0 * CELL);
        boxes.push(Rect {
            x,
            y,
            width: ((x1 + 1) * CELL).min(width) - x,
            height: ((y1 + 1) * CELL).min(height) - y,
        });
    }
    boxes.sort_by_key(|r| std::cmp::Reverse(r.width * r.height));
    boxes.truncate(MAX_BOXES);
    boxes.sort_by_key(|r| (r.y, r.x));
    boxes
}

/// The lines, counted from 0, that differ between two outputs: those outside their longest common
/// subsequence of lines, on each side. Outputs too long to compare line by line differ everywhere.
pub fn changed_lines(base: &str, head: &str) -> (Vec<usize>, Vec<usize>) {
    let (a, b): (Vec<&str>, Vec<&str>) = (base.lines().collect(), head.lines().collect());
    let (n, m) = (a.len(), b.len());
    if n.saturating_mul(m) > MAX_DIFF_CELLS {
        return ((0..n).collect(), (0..m).collect());
    }
    // lcs[i][j]: the longest common subsequence of a[i..] and b[j..].
    let mut lcs = vec![0u32; (n + 1) * (m + 1)];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i * (m + 1) + j] = if a[i] == b[j] {
                lcs[(i + 1) * (m + 1) + j + 1] + 1
            } else {
                lcs[(i + 1) * (m + 1) + j].max(lcs[i * (m + 1) + j + 1])
            };
        }
    }
    let (mut gone, mut added) = (Vec::new(), Vec::new());
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if a[i] == b[j] {
            (i, j) = (i + 1, j + 1);
        } else if lcs[(i + 1) * (m + 1) + j] >= lcs[i * (m + 1) + j + 1] {
            gone.push(i);
            i += 1;
        } else {
            added.push(j);
            j += 1;
        }
    }
    gone.extend(i..n);
    added.extend(j..m);
    (gone, added)
}

/// The file a frame names on side, inside the capture's folder, or why it can't be read.
fn frame_file(
    folder: &Path,
    frame: &Value,
    side: &str,
) -> std::result::Result<Option<PathBuf>, String> {
    let Some(name) = frame[side].as_str() else {
        return Ok(None);
    };
    let path = folder.join(name);
    let inside = path
        .canonicalize()
        .ok()
        .zip(folder.canonicalize().ok())
        .is_some_and(|(p, f)| p.starts_with(f));
    if !inside || !path.is_file() {
        return Err(format!(
            "its {side} file {name} is not in the capture's folder"
        ));
    }
    Ok(Some(path))
}

/// Reads a text frame's file on side, or why it can't be shown.
fn read_text(path: &Path) -> std::result::Result<String, String> {
    let size = fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > MAX_TEXT_BYTES {
        return Err(format!(
            "it is {} KB, over Whooper's {} KB",
            size / 1024,
            MAX_TEXT_BYTES / 1024
        ));
    }
    fsx::read_text(path).ok_or_else(|| "it is not UTF-8 text".to_string())
}

/// What Whooper says of one frame for the page: its size and boxes for a screenshot, its changed
/// lines for text, or the problem that keeps it from showing.
fn compare(folder: &Path, frame: &Value) -> Value {
    let (base, head) = match (
        frame_file(folder, frame, "base"),
        frame_file(folder, frame, "head"),
    ) {
        (Ok(None), Ok(None)) => return json!({"problem": "it names no file at base or head"}),
        (Ok(base), Ok(head)) => (base, head),
        (Err(why), _) | (_, Err(why)) => return json!({"problem": why}),
    };
    if frame["kind"] == "image" {
        let read = |path: &Option<PathBuf>, side: &str| match path {
            Some(p) => decode(p)
                .map(Some)
                .map_err(|e| format!("its {side} screenshot: {e}")),
            None => Ok(None),
        };
        let (base, head) = match (read(&base, "base"), read(&head, "head")) {
            (Ok(b), Ok(h)) => (b, h),
            (Err(why), _) | (_, Err(why)) => return json!({"problem": why}),
        };
        let size = |i: &Option<Image>| {
            i.as_ref()
                .map(|i| json!({"width": i.width, "height": i.height}))
        };
        let boxes = match (&base, &head) {
            (Some(b), Some(h)) => image_boxes(b, h)
                .iter()
                .map(|r| json!({"x": r.x, "y": r.y, "width": r.width, "height": r.height}))
                .collect(),
            _ => vec![],
        };
        json!({"base_size": size(&base), "head_size": size(&head), "boxes": boxes})
    } else {
        let read = |path: &Option<PathBuf>, side: &str| match path {
            Some(p) => read_text(p)
                .map(Some)
                .map_err(|e| format!("its {side} text: {e}")),
            None => Ok(None),
        };
        let (base, head) = match (read(&base, "base"), read(&head, "head")) {
            (Ok(b), Ok(h)) => (b, h),
            (Err(why), _) | (_, Err(why)) => return json!({"problem": why}),
        };
        let (gone, added) = match (&base, &head) {
            (Some(b), Some(h)) => changed_lines(b, h),
            (None, Some(h)) => (vec![], (0..h.lines().count()).collect()),
            (Some(b), None) => ((0..b.lines().count()).collect(), vec![]),
            (None, None) => (vec![], vec![]),
        };
        json!({"base_changed": gone, "head_changed": added})
    }
}

/// When capture.json last changed, which boxes.json keeps to know it is current.
fn stamp(path: &Path) -> Value {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| {
            json!(format!(
                "{}.{:09}-{}",
                d.as_secs(),
                d.subsec_nanos(),
                fs::metadata(path).map(|m| m.len()).unwrap_or(0)
            ))
        })
        .unwrap_or(Value::Null)
}

/// The frames of a capture with what Whooper says of each (compare), from boxes.json while it is
/// current, else compared now and saved there.
fn compared(folder: &Path, frames: &[Value]) -> Vec<Value> {
    let file = folder.join(FILE);
    let now = stamp(&file);
    if let Some(saved) = fsx::read_json(&folder.join(BOXES))
        && saved["stamp"] == now
        && let Some(list) = saved["frames"].as_array()
        && list.len() == frames.len()
    {
        return list.clone();
    }
    let list: Vec<Value> = frames.iter().map(|f| compare(folder, f)).collect();
    let _ = eevee_os::fs::write_atomic(
        &folder.join(BOXES),
        json!({"stamp": now, "frames": list}).to_string().as_bytes(),
        0o600,
    );
    list
}

/// The run's captures for whooper show, oldest first: each one's number, the chat that makes it, and
/// its status: capturing while the chat is busy (ask_chat::jobs); captured or not_showable once its
/// capture.json fits schemas/capture.json, with its summary and frames, each frame with Whooper's
/// boxes or changed lines (compare); failed, with why, when the chat's turn ended without a
/// capture.json that fits; and its agent's last answer.
pub fn read_all(run: &Path) -> Value {
    let jobs: Vec<crate::ask_chat::JobChat> = run
        .parent()
        .and_then(Path::parent)
        .map(|state| crate::ask_chat::jobs(state, run))
        .unwrap_or_default();
    let mut numbers: Vec<u64> = fsx::entries(&run.join(DIR))
        .iter()
        .filter(|p| p.is_dir())
        .filter_map(|p| fsx::name_of(p).parse().ok())
        .collect();
    numbers.sort_unstable();
    let schema = fsx::read_json(&crate::config::root().join("schemas/capture.json"));
    let captures: Vec<Value> = numbers
        .into_iter()
        .filter_map(|n| {
            let job = jobs
                .iter()
                .find(|j| j.settings.kind == crate::ask_chat::Kind::Capture { n })?;
            let folder = folder(run, n);
            let mut entry = json!({"id": n, "chat": job.id.as_str(), "status": "capturing", "summary": null, "frames": [], "problem": null, "answer": job.answer});
            let written = folder.join(FILE);
            if written.is_file() {
                let checked = fsx::read_json(&written)
                    .ok_or_else(|| "capture.json is not JSON".to_string())
                    .and_then(|v| match &schema {
                        Some(s) => crate::schema::check(&v, s, "capture.json").map(|()| v),
                        None => Ok(v),
                    })
                    .and_then(|v| {
                        let frames = v["frames"].as_array().cloned().unwrap_or_default();
                        if v["status"] == "captured" && frames.is_empty() {
                            Err("capture.json says captured but lists no frame".to_string())
                        } else {
                            Ok((v, frames))
                        }
                    });
                match checked {
                    Ok((v, frames)) => {
                        let compared = compared(&folder, &frames);
                        entry["status"] = v["status"].clone();
                        entry["summary"] = v["summary"].clone();
                        entry["frames"] = frames
                            .iter()
                            .zip(compared)
                            .map(|(f, c)| {
                                let mut frame = f.clone();
                                if let (Some(frame), Some(c)) = (frame.as_object_mut(), c.as_object()) {
                                    frame.extend(c.clone());
                                    frame.entry("problem").or_insert(Value::Null);
                                }
                                frame
                            })
                            .collect();
                    }
                    Err(why) => {
                        entry["status"] = json!("failed");
                        entry["problem"] = json!(why);
                    }
                }
            } else if !job.busy {
                entry["status"] = json!("failed");
                entry["problem"] = json!(match &job.ended {
                    Some((EndReason::Completed, _)) => {
                        "the agent ended without writing capture.json".to_string()
                    }
                    Some((EndReason::Interrupted, _)) => "the capture was stopped".to_string(),
                    Some((_, Some(error))) => error.clone(),
                    _ => "the capture's agent failed".to_string(),
                });
            }
            Some(entry)
        })
        .collect();
    Value::Array(captures)
}

/// whooper show <run-id> --capture <n> <frame> <side>: one side, base or head, of a capture's
/// frame, counted from 0: a screenshot as a data URL, with its file's absolute path for Preview, or
/// an output's text.
pub fn show_frame(state: &Path, run_id: &str, n: u64, frame: usize, side: &str) -> Result<Value> {
    let run = crate::status::run_dir(state, run_id, "whooper-show")?;
    let folder = folder(&run, n);
    let missing = || {
        crate::fsx::Exit::new(
            1,
            format!("whooper-show: capture {n} has no {side} side of frame {frame}"),
        )
    };
    if side != "base" && side != "head" {
        return Err(missing());
    }
    let listed = fsx::read_json(&folder.join(FILE)).ok_or_else(missing)?;
    let entry = listed["frames"].get(frame).ok_or_else(missing)?;
    let path = frame_file(&folder, entry, side)
        .map_err(|why| Exit::new(1, format!("whooper-show: {why}")))?
        .ok_or_else(missing)?;
    if entry["kind"] == "image" {
        let size = fs::metadata(&path)?.len();
        if size > MAX_IMAGE_BYTES {
            crate::fail!(
                "whooper-show: that screenshot is over Whooper's {} MB",
                MAX_IMAGE_BYTES / 1024 / 1024
            );
        }
        let bytes = fs::read(&path)?;
        if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            crate::fail!("whooper-show: that screenshot is not a PNG");
        }
        Ok(json!({
            "data_url": format!("data:image/png;base64,{}", crate::description::base64(&bytes)),
            "path": std::path::absolute(&path)?,
        }))
    } else {
        let text = read_text(&path).map_err(|why| Exit::new(1, format!("whooper-show: {why}")))?;
        Ok(json!({"text": text, "path": std::path::absolute(&path)?}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: usize, height: usize, paint: impl Fn(usize, usize) -> [u8; 4]) -> Image {
        let rgba = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| paint(x, y))
            .collect();
        Image {
            width,
            height,
            rgba,
        }
    }

    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const RED: [u8; 4] = [255, 0, 0, 255];

    #[test]
    fn the_same_screenshot_twice_has_no_box() {
        let page = image(100, 60, |x, _| if x < 50 { WHITE } else { RED });
        assert_eq!(image_boxes(&page, &page), vec![]);
    }

    #[test]
    fn each_changed_region_gets_a_box_on_whole_squares() {
        let base = image(200, 100, |_, _| WHITE);
        // Two regions far apart: a button at (10..30, 10..20) and a line at (150..190, 80..82).
        let head = image(200, 100, |x, y| {
            if (10..30).contains(&x) && (10..20).contains(&y)
                || (150..190).contains(&x) && (80..82).contains(&y)
            {
                RED
            } else {
                WHITE
            }
        });
        assert_eq!(
            image_boxes(&base, &head),
            vec![
                Rect {
                    x: 8,
                    y: 8,
                    width: 24,
                    height: 16
                },
                Rect {
                    x: 144,
                    y: 80,
                    width: 48,
                    height: 8
                },
            ]
        );
    }

    #[test]
    fn noise_under_the_threshold_draws_no_box() {
        let base = image(40, 40, |_, _| WHITE);
        let head = image(40, 40, |x, _| {
            if x % 3 == 0 {
                [240, 240, 240, 255]
            } else {
                WHITE
            }
        });
        assert_eq!(image_boxes(&base, &head), vec![]);
    }

    #[test]
    fn where_only_the_head_has_pixels_is_changed() {
        let base = image(40, 40, |_, _| WHITE);
        let head = image(40, 56, |_, _| WHITE);
        assert_eq!(
            image_boxes(&base, &head),
            vec![Rect {
                x: 0,
                y: 40,
                width: 40,
                height: 16
            }]
        );
    }

    #[test]
    fn changed_lines_are_those_outside_the_common_lines() {
        let base = "status: ok\ncount: 3\nitems:\n- a\n- b\n";
        let head = "status: ok\ncount: 4\nitems:\n- a\n- b\n- c\n";
        assert_eq!(changed_lines(base, head), (vec![1], vec![1, 5]));
        assert_eq!(changed_lines("same\n", "same\n"), (vec![], vec![]));
        assert_eq!(changed_lines("", "new\n"), (vec![], vec![0]));
    }
}
