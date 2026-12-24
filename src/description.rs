//! The PR's description as GitHub draws it, for the review page: the HTML GitHub renders from the
//! body (GraphQL's bodyHTML), with each image it shows downloaded into the run folder. The page's
//! frame loads no image from the web, and GitHub signs the addresses of attached images for only
//! about five minutes, so Whooper downloads them right after it reads bodyHTML, with curl, and the
//! page reads each with whooper show <run-id> --image <n>.
//!
//! Saved as description/description.json, which holds the body the HTML is of, the HTML with each
//! image's address replaced by whooper-image:<n>, and for each image n its type or why it wasn't
//! downloaded; image n is description/<n+1>.<extension>.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{Value, json};

use crate::fsx::{self, Result, read_object};

/// The folder in a run folder that holds the description's HTML and images.
pub const DIR: &str = "description";
const FILE: &str = "description.json";

/// The most images a description gets downloaded; the page links the rest on GitHub.
const MAX_IMAGES: usize = 20;
/// The largest image downloaded, in bytes.
const MAX_BYTES: u64 = 5 * 1024 * 1024;
/// How long one image's download may take, and all of them together, in seconds; curl downloads up
/// to 6 at once.
const IMAGE_SECONDS: u64 = 30;
const ALL_SECONDS: u64 = 60;

/// The image types the page shows, by the Content-Type GitHub answers with, and each one's file
/// extension. An image tag shows SVG without running its scripts.
const TYPES: [(&str, &str); 6] = [
    ("image/png", "png"),
    ("image/jpeg", "jpg"),
    ("image/gif", "gif"),
    ("image/webp", "webp"),
    ("image/avif", "avif"),
    ("image/svg+xml", "svg"),
];

/// An img tag of GitHub's HTML, with attribute values that may hold `>` inside quotes.
static IMG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)<img(?:\s+[^\s"'>/=]+(?:\s*=\s*(?:"[^"]*"|'[^']*'|[^\s"'>]+))?)*\s*/?>"#)
        .unwrap()
});
/// An img tag's src, which GitHub always writes in double quotes.
static SRC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)\ssrc\s*=\s*"([^"]*)""#).unwrap());

/// Whether save downloads the images again when the saved description is of the same body.
pub enum Images {
    /// Download them again, as whooper review and the page's Refresh do.
    Download,
    /// Keep the saved ones, as whooper sync does on each read.
    KeepForSameBody,
}

/// The extension of an image of type, if the page shows that type.
fn extension(kind: &str) -> Option<&'static str> {
    TYPES.iter().find(|(t, _)| *t == kind).map(|(_, e)| *e)
}

/// Whether url is one of GitHub's image addresses, which Whooper downloads: GitHub serves attached
/// images from private-user-images.githubusercontent.com, and every other image in a description
/// through its camo.githubusercontent.com proxy, so no download reaches a host the PR's author picked.
fn github_image(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    host == "github.com"
        || host == "github.githubassets.com"
        || host
            .strip_suffix(".githubusercontent.com")
            .is_some_and(|sub| {
                !sub.is_empty() && sub.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            })
}

/// An attribute value of GitHub's HTML as text: it writes &, <, >, and " as entities.
fn unescape(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&amp;", "&")
}

/// The src of each img tag in html, as written there, each once, in order.
fn image_sources(html: &str) -> Vec<String> {
    let mut sources: Vec<String> = Vec::new();
    for tag in IMG.find_iter(html) {
        if let Some(src) = SRC.captures(tag.as_str()).map(|c| c[1].to_string())
            && !sources.contains(&src)
        {
            sources.push(src);
        }
    }
    sources
}

/// One image's download as curl's --write-out line reports it, by its place in the download list.
struct Download {
    exit: i32,
    status: String,
    kind: String,
    error: String,
}

/// curl's --write-out for each download, one tab-separated line each.
const WRITE_OUT: &str = "%{urlnum}\t%{exitcode}\t%{http_code}\t%{content_type}\t%{errormsg}\n";

/// Downloads each of urls into folder as files named by its place, 0 and on, with one curl, and
/// returns each one's download, or None for one curl reported nothing of; or why curl didn't run.
fn download(
    folder: &Path,
    urls: &[String],
) -> Result<std::result::Result<Vec<Option<Download>>, String>> {
    let mut curl = Command::new("curl");
    // -q reads no ~/.curlrc; -g reads [ and { in an address as themselves.
    curl.args([
        "-q",
        "-g",
        "-sS",
        "-L",
        "--max-redirs",
        "3",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--max-filesize",
        &MAX_BYTES.to_string(),
        "--max-time",
        &IMAGE_SECONDS.to_string(),
        "--parallel",
        "--parallel-max",
        "6",
        "-w",
        WRITE_OUT,
    ]);
    for (i, url) in urls.iter().enumerate() {
        curl.arg("-o").arg(folder.join(i.to_string())).arg(url);
    }
    let captured =
        match crate::proc::run_captured(&mut curl, Some(Duration::from_secs(ALL_SECONDS))) {
            Ok(captured) => captured,
            Err(e) => return Ok(Err(format!("couldn't run curl: {e}"))),
        };
    crate::proc::check()?;
    if captured.code.is_none() {
        return Ok(Err(format!(
            "the downloads took longer than {ALL_SECONDS} seconds"
        )));
    }
    let mut downloads: Vec<Option<Download>> = urls.iter().map(|_| None).collect();
    for line in captured.out.lines() {
        let fields: Vec<&str> = line.splitn(5, '\t').collect();
        let [num, exit, status, kind, error] = fields[..] else {
            continue;
        };
        if let Some(slot) = num.parse::<usize>().ok().and_then(|n| downloads.get_mut(n)) {
            *slot = Some(Download {
                exit: exit.parse().unwrap_or(-1),
                status: status.into(),
                kind: kind
                    .split(';')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase(),
                error: error.trim().into(),
            });
        }
    }
    Ok(Ok(downloads))
}

/// Image n's entry in description.json, from its download into file: its type, or why it isn't
/// there, with file removed.
fn image_entry(file: &Path, download: Option<&Download>) -> Value {
    let size = fs::metadata(file).map(|m| m.len()).unwrap_or(0);
    let why = match download {
        None => "the download failed".to_string(),
        Some(d) if d.exit == 63 => format!("it is larger than {} MB", MAX_BYTES / 1024 / 1024),
        Some(d) if d.exit == 28 => format!("it took longer than {IMAGE_SECONDS} seconds"),
        Some(d) if d.exit != 0 => format!("the download failed: {}", d.error),
        Some(d) if d.status != "200" => format!("GitHub answered HTTP {}", d.status),
        Some(d) if extension(&d.kind).is_none() => {
            format!(
                "it is not an image ({})",
                if d.kind.is_empty() {
                    "no type"
                } else {
                    &d.kind
                }
            )
        }
        Some(_) if size == 0 || size > MAX_BYTES => {
            format!("it is empty or larger than {} MB", MAX_BYTES / 1024 / 1024)
        }
        Some(d) => return json!({"type": d.kind}),
    };
    let _ = fs::remove_file(file);
    json!({"error": why})
}

/// Saves the description GitHub drew from body as html in the run folder's description folder, with
/// its images downloaded, replacing the one saved before; with KeepForSameBody, keeps the saved one
/// when it is of the same body. A download that fails leaves that image out, saying why.
pub fn save(run: &Path, body: &Value, html: &str, images: Images) -> Result<()> {
    let saved = read_object(&run.join(DIR).join(FILE));
    if matches!(images, Images::KeepForSameBody)
        && saved.is_some_and(|s| s.get("body") == Some(body))
    {
        return Ok(());
    }
    let new = tempfile::Builder::new()
        .prefix(".description.")
        .tempdir_in(run)?;
    let sources = image_sources(html);
    // The images Whooper downloads: GitHub's, the first MAX_IMAGES of them.
    let mut wanted: Vec<(usize, String)> = Vec::new();
    let mut entries: Vec<Value> = sources
        .iter()
        .enumerate()
        .map(|(i, src)| {
            let url = unescape(src);
            if !github_image(&url) {
                json!({"error": "it is not on GitHub"})
            } else if wanted.len() >= MAX_IMAGES {
                json!({"error": format!("Whooper saves at most {MAX_IMAGES} images of a description")})
            } else {
                wanted.push((i, url));
                Value::Null
            }
        })
        .collect();
    if !wanted.is_empty() {
        let urls: Vec<String> = wanted.iter().map(|(_, url)| url.clone()).collect();
        match download(new.path(), &urls)? {
            Ok(downloads) => {
                for (place, (i, _)) in wanted.iter().enumerate() {
                    let file = new.path().join(place.to_string());
                    let entry = image_entry(&file, downloads[place].as_ref());
                    if let Some(ext) = entry["type"].as_str().and_then(extension) {
                        fs::rename(&file, new.path().join(format!("{}.{ext}", i + 1)))?;
                    }
                    entries[*i] = entry;
                }
            }
            Err(why) => {
                for (place, (i, _)) in wanted.iter().enumerate() {
                    let _ = fs::remove_file(new.path().join(place.to_string()));
                    entries[*i] = json!({"error": why});
                }
            }
        }
    }
    // Each image's address, also where a link around it repeats it, becomes whooper-image:<n>, so the
    // saved HTML holds no signed address and the page knows which saved image to show.
    let mut html = html.to_string();
    for (i, src) in sources.iter().enumerate() {
        html = html.replace(&format!("=\"{src}\""), &format!("=\"whooper-image:{i}\""));
    }
    let description = json!({"body": body, "html": html, "images": entries});
    eevee_os::fs::write_atomic(
        &new.path().join(FILE),
        (fsx::pretty(&description) + "\n").as_bytes(),
        0o600,
    )?;
    // Another save may run at once, as whooper sync beside the page's Refresh; the last to finish wins.
    let folder = run.join(DIR);
    let _ = fs::remove_dir_all(&folder);
    if let Err(e) = fs::rename(new.path(), &folder)
        && !folder.is_dir()
    {
        return Err(e.into());
    }
    Ok(())
}

/// Whether run holds a saved description, of whatever body.
pub fn is_saved(run: &Path) -> bool {
    run.join(DIR).join(FILE).is_file()
}

/// The description saved in run for show: its HTML and images when it is of body, the description the
/// page shows, else None.
pub fn saved(run: &Path, body: &Value) -> Option<(Value, Value)> {
    let mut saved = read_object(&run.join(DIR).join(FILE))?;
    if saved.get("body") != Some(body) || !saved.get("html").is_some_and(Value::is_string) {
        return None;
    }
    let images = saved
        .remove("images")
        .filter(Value::is_array)
        .unwrap_or(json!([]));
    Some((saved.remove("html")?, images))
}

/// Bytes as base64, for a data URL.
pub fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                ABC[(n >> (18 - 6 * i)) as usize & 63] as char
            } else {
                '='
            });
        }
    }
    out
}

/// whooper show <run-id> --image <n>: image n of the run's saved description as a data URL, which
/// the page's frame may show, and the saved file's absolute path, which the page asks Prompting Time
/// to open in Preview (the manifest's page.open_files lets it open files under runs/).
pub fn show_image(state: &Path, run_id: &str, n: usize) -> Result<Value> {
    let run = crate::status::run_dir(state, run_id, "whooper-show")?;
    let saved = read_object(&run.join(DIR).join(FILE)).unwrap_or_default();
    let entry = saved
        .get("images")
        .and_then(|i| i.get(n))
        .cloned()
        .unwrap_or(Value::Null);
    let Some((kind, ext)) = entry["type"]
        .as_str()
        .and_then(|k| Some((k, extension(k)?)))
    else {
        crate::fail!("whooper-show: the review's description has no saved image {n}");
    };
    let file = std::path::absolute(run.join(DIR).join(format!("{}.{ext}", n + 1)))?;
    let bytes = fs::read(&file)?;
    Ok(json!({
        "data_url": format!("data:{kind};base64,{}", base64(&bytes)),
        "path": file,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_pads_to_whole_groups_of_four() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar\xff"), "Zm9vYmFy/w==");
    }

    #[test]
    fn only_githubs_image_hosts_are_downloaded() {
        assert!(github_image(
            "https://private-user-images.githubusercontent.com/1/2-a.png?jwt=x"
        ));
        assert!(github_image("https://camo.githubusercontent.com/abc/def"));
        assert!(github_image(
            "https://github.githubassets.com/images/icons/emoji/unicode/1f44d.png"
        ));
        assert!(github_image("https://github.com/user-attachments/assets/1"));
        assert!(!github_image("http://camo.githubusercontent.com/abc"));
        assert!(!github_image("https://githubusercontent.com/x"));
        assert!(!github_image(
            "https://evil.example/x.githubusercontent.com/"
        ));
        assert!(!github_image("https://user@camo.githubusercontent.com/x"));
        assert!(!github_image("https://camo.githubusercontent.com:8443/x"));
        assert!(!github_image("https://localhost/x"));
        assert!(!github_image("img/a.png"));
    }

    #[test]
    fn image_sources_reads_each_img_tags_src_once_with_quoted_greater_thans() {
        let html = r#"<p><img alt="a > b" src="https://camo.githubusercontent.com/1?a=1&amp;b=2" data-canonical-src="https://x/y.png"></p>
<a href="https://camo.githubusercontent.com/1?a=1&amp;b=2"><IMG SRC="https://camo.githubusercontent.com/1?a=1&amp;b=2"/></a>
<code>&lt;img src="https://no/"&gt;</code><img src="b.png">"#;
        assert_eq!(
            image_sources(html),
            ["https://camo.githubusercontent.com/1?a=1&amp;b=2", "b.png"]
        );
        assert_eq!(
            unescape(&image_sources(html)[0]),
            "https://camo.githubusercontent.com/1?a=1&b=2"
        );
    }
}
