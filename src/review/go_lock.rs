//! One heavy Go command at a time in a review's sandbox on a provider, where the agent and the steps
//! that run the PR's code (test-gaps, examples, mutation) share the sandbox's memory: compiling one
//! large generated package can take 14 to 20 GB, so two at once, such as test-gaps' `go test` beside
//! the agent's own `go test -race` of a package that imports it, ran a 32 GiB sandbox out of memory,
//! and the provider stopped it.
//!
//! As the sandbox opens, root replaces the `go` on its PATH with WRAPPER (install), which every
//! caller reaches, whatever PATH it was given: the agent, eevee's user for a Devin session, each
//! step's user, and a command run through the image's `flox activate -- CMD` stand-in, which leaves
//! PATH as it is. The `go` it replaced, often a link to the image's version picker, stays reachable
//! as `go` in LIBEXEC, a link to its real path, so the picker still sees its name. A heavy command,
//! `go build`, `test`, `vet`, `install`, or `list -export`, which compile, holds an exclusive
//! `flock` on LIBEXEC's `lock` while it runs, waiting for it with one line to stderr; a Go command
//! such a command starts, such as a test that builds a helper, runs without, as its parent holds the
//! lock. Every Go command gets GOMEMLIMIT, a quarter of the sandbox's memory, unless its caller set
//! one: at 8 GiB a compile of that package peaked near 11 GB rather than 18, in about twice the time.
//! `go run` isn't serialized, since it holds whatever it runs, such as a server left running.
//! Every Go command also sets its `oom_score_adj` to 1000, the most, which needs no privilege and
//! what it starts inherits (compilers, linkers, test binaries), so if the sandbox runs out of memory
//! anyway the kernel's OOM killer takes a Go build or test before the agent, the databases, or the
//! provider's own agent; nothing else's is lowered. Where there is no /proc it does nothing. On
//! CoreWeave the host stops the whole VM before the sandbox reaches its limit, so root also starts
//! GUARD as the sandbox opens, which keeps the sandbox below it.
//!
//! The test-gaps step, which starts beside the agent and whose test_gaps.json the agent reads, goes
//! first: it holds the lock (HOLD) from before its first Go command until its `go test` ends, its
//! own go commands running with the wrapper's marker so they don't wait, and the review starts the
//! agent once the step says it holds it (src/review/env_step.rs, hold_go).

use eevee_env::runner::Command as EnvCommand;

/// Where install keeps the replaced `go` and the lock, below the root the fake provider's commands
/// get (FAKE_PROVIDER_ROOT), which a real sandbox doesn't set.
const LIBEXEC: &str = "/usr/local/libexec/whooper-go";

/// The wrapper's body, after install's lines setting `real`, `lock`, `flock`, `limit`, and `stopped`,
/// the file GUARD writes what it stopped in.
const WRAPPER: &str = r#"{ echo 1000 > /proc/self/oom_score_adj; } 2>/dev/null || :
[ -n "${GOMEMLIMIT-}" ] || { GOMEMLIMIT=$limit; export GOMEMLIMIT; }
heavy= skip=
for a do
  if [ -n "$skip" ]; then skip=; continue; fi
  case $a in
    -C) skip=1 ;;
    -*) ;;
    build|test|vet|install) heavy=1; break ;;
    list) case " $* " in *" -export "*|*" -export=true "*) heavy=1 ;; esac; break ;;
    *) break ;;
  esac
done
[ -n "$heavy" ] || exec "$real" "$@"
if [ -z "${WHOOPER_GO_HELD-}" ]; then
  exec 9<"$lock"
  if ! "$flock" -n 9; then
    echo "whooper: waiting for another go build in this sandbox, which runs one at a time so they fit in its memory" >&2
    "$flock" 9 || exec "$real" "$@"
  fi
  WHOOPER_GO_HELD=1
  export WHOOPER_GO_HELD
fi
# What the memory guard (GUARD) stops while this command runs, after any wait for the lock, it says
# as the command ends, held or not: test-gaps' go commands run while the step holds the lock.
seen=$(wc -l 2>/dev/null < "$stopped") || seen=0
# Go runs as a child, without the lock's descriptor, so nothing it leaves running holds the lock;
# this shell holds it until Go ends, passing on a signal that would end it first. A background
# command's input is /dev/null, so Go gets this one's through descriptor 8.
pid=
{ "$real" "$@" 0<&8 8<&- 9<&- & pid=$!; } 8<&0
if [ -z "$pid" ]; then "$real" "$@" 9<&-; exit; fi
trap 'kill -TERM "$pid" 2>/dev/null' HUP INT TERM
while :; do
  wait "$pid"
  code=$?
  kill -0 "$pid" 2>/dev/null || break
done
[ "$code" = 0 ] || tail -n +$((seen + 1)) "$stopped" 2>/dev/null | sed 's/^/whooper: /' >&2
exit "$code""#;

/// The sandbox's memory guard, which root starts as the sandbox opens (guard) and which runs until
/// the sandbox ends, every 2 seconds. On CoreWeave a sandbox is a Kata VM whose kernel has about
/// 1.4 GiB more memory than the sandbox's own limit, and the host stops the whole VM, with no OOM
/// kill inside it, once the VM uses more than its host allows: a heavy Go build fills the sandbox
/// to its limit with page cache, of the build cache and test binaries it writes, beside a 10 to 13
/// GB compile, and the guest's own memory, which grows with the files it holds, likely tips it over
/// (measured 2026-12-22 on 32 GiB sandboxes: two of three that built Go or made files while at their
/// limit died 12 and 15 minutes in, the container exiting 255 with no OOM kill inside, while two
/// that only read or wrote big files there lived 20 minutes). So the guard keeps the sandbox below
/// its limit: above three quarters of it, it drops
/// the page cache of every file of 64 KiB or more where builds write, which the kernel reads again
/// from disk when wanted, at most once per GiB it grows; and above seven eighths after that, it
/// stops the largest Go command's process (oom_score_adj 1000, which only WRAPPER's commands and
/// what they start have) when it holds a sixteenth of the limit or more, such as a large package's
/// compile, so a small one, whose end would free little, goes on, writing a line to
/// `$dir/stopped`, which WRAPPER prints as its command ends. With `once` it checks once, for the
/// tests. Paths are below FAKE_PROVIDER_ROOT, as LIBEXEC's.
const GUARD: &str = r#"root=${FAKE_PROVIDER_ROOT-}
cg=$root/sys/fs/cgroup
max=$(cat "$cg/memory.max" 2>/dev/null) && [ "$max" -gt 0 ] 2>/dev/null || exit 0
trim=$((max / 4 * 3)) stop=$((max - max / 8)) floor=0
drop() {
  if command -v python3 >/dev/null 2>&1; then
    python3 -c '
import os, stat, sys
if not hasattr(os, "posix_fadvise"):
    sys.exit(0)
for top in sys.argv[1:]:
    for d, _, names in os.walk(top):
        for n in names:
            try:
                s = os.lstat(os.path.join(d, n))
                if not stat.S_ISREG(s.st_mode) or s.st_size < 65536:
                    continue
                fd = os.open(os.path.join(d, n), os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
                try:
                    os.posix_fadvise(fd, 0, 0, os.POSIX_FADV_DONTNEED)
                finally:
                    os.close(fd)
            except OSError:
                pass
' "$root/tmp" "$root/var/tmp" "$root/root/.cache" "$root/workspace"
  else
    find "$root/tmp" "$root/var/tmp" "$root/root/.cache" "$root/workspace" -xdev -type f -size +64k \
      -exec dd if={} iflag=nocache count=0 status=none ';' 2>/dev/null
  fi
}
while :; do
  cur=$(cat "$cg/memory.current") || exit 0
  if [ "$cur" -gt "$trim" ] && [ "$cur" -gt $((floor + 1073741824)) ]; then
    drop
    cur=$(cat "$cg/memory.current") || exit 0
    floor=$cur
  fi
  if [ "$cur" -gt "$stop" ]; then
    victim= most=$((max / 16 / 1024 - 1))
    for p in "$root"/proc/[0-9]*; do
      [ "$(cat "$p/oom_score_adj" 2>/dev/null)" = 1000 ] || continue
      rss=$(awk '/^VmRSS:/ {print $2}' "$p/status" 2>/dev/null)
      [ -n "$rss" ] && [ "$rss" -gt "$most" ] && { most=$rss victim=${p##*/}; }
    done
    if [ -n "$victim" ]; then
      # Its program's name and the package go named with -p, as compile's: compile of example.com/x.
      what=$(tr '\0' '\n' < "$root/proc/$victim/cmdline" 2>/dev/null |
        awk 'NR == 1 { n = split($0, a, "/"); name = a[n] } p { pkg = $0; p = 0 } $0 == "-p" { p = 1 }
          END { printf "%s%s", name, (pkg == "" ? "" : " of " pkg) }')
      kill -KILL "$victim" 2>/dev/null &&
        echo "the sandbox's memory guard stopped ${what:-a Go process} ($((most / 1024)) MiB), as the sandbox used $((cur >> 20)) of its $((max >> 20)) MiB, which past its limit would stop the whole sandbox" >> "$dir/stopped"
    fi
  fi
  [ "${1-}" != once ] || exit 0
  sleep 2
done"#;

/// The script that starts GUARD as root, once per sandbox, in a session of its own that outlives
/// the command, as the `start` command's databases do; it never fails.
fn guard() -> String {
    format!(
        r#"( dir=${{FAKE_PROVIDER_ROOT-}}{LIBEXEC}
  [ "$(id -u)" = 0 ] && mkdir -p "$dir" && chmod 755 "$dir" || exit 0
  ! kill -0 "$(cat "$dir/guard.pid" 2>/dev/null)" 2>/dev/null || exit 0
  : >> "$dir/stopped" && chmod 644 "$dir/stopped"
  export dir
  new=; ! command -v setsid >/dev/null 2>&1 || new=setsid
  $new sh -c '{script}' sh </dev/null >/dev/null 2>&1 &
  echo $! > "$dir/guard.pid"
) || :"#,
        script = GUARD.replace('\'', r"'\''")
    )
}

/// Holds the lock as root until it is cancelled or `$1` seconds pass, saying `held` once it does,
/// or `none` when the sandbox has no lock, as when install didn't run: only this shell holds it, so
/// the lock goes as it ends, whatever stops it.
const HOLD: &str = r#"flock=$(command -v flock) && [ -r "$lock" ] || { echo none; exit 0; }
exec 9<"$lock"
"$flock" 9 || { echo none; exit 0; }
echo held
sleep "$1" 9<&-"#;

/// The command that holds the lock for up to seconds (HOLD).
pub fn hold(seconds: u64) -> Vec<String> {
    let script = format!("lock=${{FAKE_PROVIDER_ROOT-}}{LIBEXEC}/lock\n{HOLD}");
    vec![
        "sh".into(),
        "-c".into(),
        script,
        "sh".into(),
        seconds.to_string(),
    ]
}

/// The script that installs WRAPPER over the `go` on PATH, as root, with GOMEMLIMIT limit; it says
/// why on stderr when it doesn't, which a checkout that succeeds doesn't keep, and never fails, so
/// the sandbox opens either way.
fn install(limit: &str) -> String {
    format!(
        r#"( dir=${{FAKE_PROVIDER_ROOT-}}{LIBEXEC} limit='{limit}'
  fail() {{ echo "whooper: go commands in this sandbox may run side by side: $*" >&2; exit 0; }}
  go=$(command -v go) || exit 0
  ! grep -q WHOOPER_GO_HELD "$go" 2>/dev/null || exit 0
  [ "$(id -u)" = 0 ] || fail "its commands don't run as root"
  flock=$(command -v flock) || fail "it has no flock"
  real=$(readlink -f "$go") || fail "couldn't resolve $go"
  mkdir -p "$dir" && chmod 755 "$dir" && : > "$dir/lock" && chmod 644 "$dir/lock" || fail "couldn't make $dir"
  # A go binary itself stays beside its name, where it finds its GOROOT; a link leads to it.
  if [ ! -L "$go" ]; then real=${{go%/*}}/.whooper-real-go; ln -f "$go" "$real" || fail "couldn't keep $go"; fi
  ln -sfn "$real" "$dir/go" || fail "couldn't link $dir/go"
  {{ printf '#!/bin/sh\n# Whooper: one heavy go command at a time in this sandbox (src/review/go_lock.rs).\n'
    printf "real='%s' lock='%s' flock='%s' limit='%s' stopped='%s'\n" "$dir/go" "$dir/lock" "$flock" "$limit" "$dir/stopped"
    cat <<'WHOOPER_GO'
{WRAPPER}
WHOOPER_GO
  }} > "$go.whooper-new" && chmod 755 "$go.whooper-new" && mv -f "$go.whooper-new" "$go" || fail "couldn't replace $go"
)"#
    )
}

/// The bytes of memory, a Kubernetes quantity such as `32Gi`; None when it isn't one.
pub fn bytes(memory: &str) -> Option<f64> {
    let units: [(&str, f64); 11] = [
        ("Ki", 1024f64),
        ("Mi", 1024f64.powi(2)),
        ("Gi", 1024f64.powi(3)),
        ("Ti", 1024f64.powi(4)),
        ("Pi", 1024f64.powi(5)),
        ("k", 1e3),
        ("M", 1e6),
        ("G", 1e9),
        ("T", 1e12),
        ("P", 1e15),
        ("", 1.0),
    ];
    units.iter().find_map(|(unit, times)| {
        memory
            .strip_suffix(unit)
            .and_then(|n| n.parse::<f64>().ok())
            .map(|n| n * times)
    })
}

/// GOMEMLIMIT for a sandbox of memory, a Kubernetes quantity such as `32Gi`: a quarter of it, in
/// GiB when whole, else MiB; None when memory isn't a quantity.
pub fn limit(memory: &str) -> Option<String> {
    let bytes = bytes(memory)?;
    let mib = (bytes / 4.0 / 1024f64.powi(2)).floor() as u64;
    match mib {
        0 => None,
        mib if mib % 1024 == 0 => Some(format!("{}GiB", mib / 1024)),
        mib => Some(format!("{mib}MiB")),
    }
}

/// command, the review's sandbox's checkout (`sh -c <script> sh ...`), run as root as the sandbox
/// opens, with install first, for a sandbox of memory.
pub fn first(mut command: EnvCommand, memory: &str) -> EnvCommand {
    if let (Some(limit), [sh, c, script, ..]) = (limit(memory), command.argv.as_mut_slice())
        && *sh == "sh"
        && *c == "-c"
    {
        *script = format!("{}\n{}\n{script}", guard(), install(&limit));
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use eevee_sandbox::spawn::Spawn;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::process::{Command, Stdio};

    #[test]
    fn the_limit_is_a_quarter_of_the_sandboxs_memory() {
        assert_eq!(limit("32Gi").as_deref(), Some("8GiB"));
        assert_eq!(limit("16Gi").as_deref(), Some("4GiB"));
        assert_eq!(limit("10Gi").as_deref(), Some("2560MiB"));
        assert_eq!(limit("32G").as_deref(), Some("7629MiB"));
        assert_eq!(limit("1Ki"), None);
        assert_eq!(limit("lots"), None);
    }

    #[test]
    fn install_goes_before_the_checkout_and_only_into_sh_scripts() {
        let checkout = first(EnvCommand::sh("echo checkout", ["a"]), "32Gi");
        let script = &checkout.argv[2];
        assert!(script.ends_with("\necho checkout"), "{script}");
        assert!(script.contains("limit='8GiB'"), "{script}");
        assert_eq!(checkout.argv[3..], ["sh", "a"]);
        let plain = EnvCommand::new(vec!["true".into()]);
        assert_eq!(first(plain.clone(), "32Gi"), plain);
    }

    fn script(at: &Path, name: &str, body: &str) {
        let path = at.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn sh(bin: &Path, root: &Path, line: &str) -> std::process::Output {
        Command::new("sh")
            .args(["-c", line])
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("FAKE_PROVIDER_ROOT", root)
            .env_remove("GOMEMLIMIT")
            .env_remove("WHOOPER_GO_HELD")
            .stdin(Stdio::null())
            .output_locked()
            .unwrap()
    }

    /// A fake sandbox for GUARD below a root: its cgroup's limit and use, and /proc entries for the
    /// given real processes, each as (pid, oom_score_adj, VmRSS in KiB).
    fn fake_sandbox(root: &Path, max: &str, current: u64, procs: &[(u32, i32, u64)]) {
        let cg = root.join("sys/fs/cgroup");
        fs::create_dir_all(&cg).unwrap();
        fs::write(cg.join("memory.max"), format!("{max}\n")).unwrap();
        fs::write(cg.join("memory.current"), format!("{current}\n")).unwrap();
        let _ = fs::remove_dir_all(root.join("proc"));
        for (pid, adj, rss) in procs {
            let p = root.join(format!("proc/{pid}"));
            fs::create_dir_all(&p).unwrap();
            fs::write(p.join("oom_score_adj"), format!("{adj}\n")).unwrap();
            fs::write(p.join("status"), format!("Name:\tx\nVmRSS:\t   {rss} kB\n")).unwrap();
            let cmdline = format!("/go/pkg/tool/linux_amd64/compile\0-o\0x.a\0-p\0pkg{pid}\0-N\0");
            fs::write(p.join("cmdline"), cmdline).unwrap();
        }
    }

    /// Runs GUARD's check once in the fake sandbox below root, with its stopped file in dir.
    fn guard_once(root: &Path, dir: &Path) -> std::process::Output {
        fs::create_dir_all(dir).unwrap();
        Command::new("sh")
            .args(["-c", GUARD, "sh", "once"])
            .env("FAKE_PROVIDER_ROOT", root)
            .env("dir", dir)
            .stdin(Stdio::null())
            .output_locked()
            .unwrap()
    }

    /// Past seven eighths of its limit the guard stops the largest Go process, and only one with
    /// Go's oom_score_adj, saying so; below it, or without a limit, it stops nothing.
    #[test]
    fn the_guard_stops_the_largest_go_process_near_the_sandboxs_limit() {
        let spawn = || {
            Command::new("sleep")
                .arg("30")
                .stdin(Stdio::null())
                .spawn_locked()
                .unwrap()
        };
        let (mut small, mut large, mut other) = (spawn(), spawn(), spawn());
        let ids = (small.id(), large.id(), other.id());
        // In KiB: a 1 GiB Go process, a 3 GiB one, and a 9 GiB one that isn't Go's.
        let procs = [
            (ids.0, 1000, 1 << 20),
            (ids.1, 1000, 3 << 20),
            (ids.2, 0, 9 << 20),
        ];
        let dir = tempfile::tempdir().unwrap();
        let (root, libexec) = (dir.path().join("root"), dir.path().join("libexec"));
        let gib: u64 = 1 << 30;
        let alive = |c: &mut std::process::Child| c.try_wait().unwrap().is_none();

        // Below seven eighths of 32 GiB, and with no limit, nothing stops.
        fake_sandbox(&root, &(32 * gib).to_string(), 27 * gib, &procs);
        let out = guard_once(&root, &libexec);
        assert!(out.status.success(), "{out:?}");
        fake_sandbox(&root, "max", 31 * gib, &procs);
        let out = guard_once(&root, &libexec);
        assert!(out.status.success(), "{out:?}");
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(alive(&mut small) && alive(&mut large) && alive(&mut other));
        assert!(!libexec.join("stopped").exists());

        // Past it, a Go process under a sixteenth of the limit (2 GiB) goes on: its end frees little.
        fake_sandbox(&root, &(32 * gib).to_string(), 29 * gib, &procs[..1]);
        let out = guard_once(&root, &libexec);
        assert!(out.status.success(), "{out:?}");
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(alive(&mut small));
        assert!(!libexec.join("stopped").exists());

        fake_sandbox(&root, &(32 * gib).to_string(), 29 * gib, &procs);
        let out = guard_once(&root, &libexec);
        assert!(out.status.success(), "{out:?}");
        assert!(
            large.wait().unwrap().code().is_none(),
            "the largest Go process is killed"
        );
        assert!(alive(&mut small) && alive(&mut other));
        let stopped = fs::read_to_string(libexec.join("stopped")).unwrap();
        assert_eq!(
            stopped,
            format!(
                "the sandbox's memory guard stopped compile of pkg{} (3072 MiB), as the sandbox used 29696 of its 32768 MiB, which past its limit would stop the whole sandbox\n",
                ids.1
            )
        );
        for c in [&mut small, &mut other] {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// Above three quarters of its limit the guard drops the page cache of the files where builds
    /// write, which changes none of them.
    #[test]
    fn the_guard_drops_page_cache_without_changing_files() {
        let dir = tempfile::tempdir().unwrap();
        let (root, libexec) = (dir.path().join("root"), dir.path().join("libexec"));
        let gib: u64 = 1 << 30;
        fake_sandbox(&root, &(32 * gib).to_string(), 25 * gib, &[]);
        let cache = root.join("root/.cache/go-build/ab");
        fs::create_dir_all(&cache).unwrap();
        let big = vec![7u8; 200_000];
        fs::write(cache.join("big-d"), &big).unwrap();
        fs::write(cache.join("small-d"), b"small").unwrap();
        std::os::unix::fs::symlink("/etc/hosts", cache.join("link")).unwrap();
        let out = guard_once(&root, &libexec);
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(fs::read(cache.join("big-d")).unwrap(), big);
        assert_eq!(fs::read(cache.join("small-d")).unwrap(), b"small");
        assert!(!libexec.join("stopped").exists());
    }

    /// guard starts GUARD only as root, and the checkout script holds it before install.
    #[test]
    fn the_guard_starts_before_install_and_only_as_root() {
        let checkout = first(EnvCommand::sh("echo checkout", ["a"]), "32Gi");
        let text = &checkout.argv[2];
        let (g, i) = (
            text.find("guard.pid").unwrap(),
            text.find("WHOOPER_GO_HELD").unwrap(),
        );
        assert!(g < i, "{text}");
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        script(&bin, "id", "echo 501");
        let out = sh(&bin, &dir.path().join("root"), &guard());
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert!(!dir.path().join("root").exists(), "not root: nothing made");
    }

    /// A heavy go command that fails says what the guard stopped while it ran, held or not, and
    /// nothing the guard stopped before it started; a light one says nothing.
    #[test]
    fn a_failed_go_build_says_what_the_guard_stopped_while_it_ran() {
        let dir = tempfile::tempdir().unwrap();
        let stopped = dir.path().join("stopped");
        // The go it wraps fails after the guard stops something, unless asked for env.
        script(
            dir.path(),
            "go",
            &format!(
                "[ \"$1\" = env ] && exit 0\necho \"the sandbox's memory guard stopped compile of ex/big\" >> '{}'\nexit 1",
                stopped.display()
            ),
        );
        let real = dir.path().join("go").display().to_string();
        let head = format!(
            "real='{real}' limit=8GiB lock=/dev/null flock=true stopped='{}'\n{WRAPPER}",
            stopped.display()
        );
        let run = |args: &[&str], held: bool| {
            let mut command = Command::new("sh");
            command
                .args(["-c", &head, "sh"])
                .args(args)
                .stdin(Stdio::null());
            if held {
                command.env("WHOOPER_GO_HELD", "1");
            } else {
                command.env_remove("WHOOPER_GO_HELD");
            }
            command.output_locked().unwrap()
        };
        for held in [true, false] {
            fs::write(&stopped, "an earlier stop\n").unwrap();
            let out = run(&["test", "./..."], held);
            assert_eq!(out.status.code(), Some(1), "{out:?}");
            let err = String::from_utf8_lossy(&out.stderr);
            assert_eq!(
                err, "whooper: the sandbox's memory guard stopped compile of ex/big\n",
                "held {held}"
            );
        }
        let out = run(&["env"], true);
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    }

    /// Every go command asks the kernel's OOM killer to take it, and what it starts, first; where
    /// there is no /proc, as on macOS, it runs as before, saying nothing.
    #[test]
    fn go_offers_itself_to_the_oom_killer_first_where_it_can() {
        assert!(
            WRAPPER.starts_with("{ echo 1000 > /proc/self/oom_score_adj; } 2>/dev/null || :\n")
        );
        let dir = tempfile::tempdir().unwrap();
        script(
            dir.path(),
            "go",
            "cat /proc/self/oom_score_adj 2>/dev/null || echo none",
        );
        let real = dir.path().join("go").display().to_string();
        let out = Command::new("sh")
            .args([
                "-c",
                &format!("real='{real}' limit=8GiB\n{WRAPPER}"),
                "sh",
                "env",
            ])
            .stdin(Stdio::null())
            .output_locked()
            .unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        let want = match Path::new("/proc/self/oom_score_adj").exists() {
            true => "1000\n",
            false => "none\n",
        };
        assert_eq!(String::from_utf8_lossy(&out.stdout), want);
    }

    /// The installed wrapper runs heavy go commands one at a time, the rest at once, every one with
    /// GOMEMLIMIT unless given, and a go a heavy one starts without waiting for the lock.
    #[test]
    fn heavy_go_commands_run_one_at_a_time_through_the_installed_go() {
        let Some(flock) = [
            "/usr/bin/flock",
            "/opt/homebrew/bin/flock",
            "/usr/local/bin/flock",
        ]
        .into_iter()
        .find(|p| Path::new(p).exists()) else {
            eprintln!("no flock here, so the wrapper's lock isn't tried");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let (bin, root) = (dir.path().join("bin"), dir.path().join("root"));
        fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(flock, bin.join("flock")).unwrap();
        script(&bin, "id", "echo 0");
        let log = dir.path().join("go.log");
        // The go it replaces logs its first argument, its name, and GOMEMLIMIT as it starts and ends,
        // taking 0.3 s; `go test nested` runs `go build` inside, as a test that builds a helper would.
        script(
            &bin,
            "go",
            &format!(
                "echo \"start $1 ${{0##*/}} $GOMEMLIMIT\" >> '{log}'\n[ \"$2\" != nested ] || go build\nsleep 0.3\necho \"end $1\" >> '{log}'",
                log = log.display()
            ),
        );
        let installed = sh(&bin, &root, &install("8GiB"));
        assert!(installed.status.success(), "{installed:?}");
        assert!(installed.stderr.is_empty(), "{installed:?}");
        assert!(root.join("usr/local/libexec/whooper-go/go").exists());
        // Installing again changes nothing.
        let again = sh(&bin, &root, &install("8GiB"));
        assert!(
            again.status.success() && again.stderr.is_empty(),
            "{again:?}"
        );

        let out = sh(
            &bin,
            &root,
            "go test ./a & go -C x build ./b & GOMEMLIMIT=2GiB go vet ./c & wait",
        );
        assert!(out.status.success(), "{out:?}");
        let lines = fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = lines.lines().collect();
        assert_eq!(lines.len(), 6, "{lines:?}");
        for pair in lines.chunks(2) {
            let name = pair[0].split(' ').nth(1).unwrap();
            assert_eq!(pair[1], format!("end {name}"), "one at a time: {lines:?}");
        }
        assert!(lines.contains(&"start test go 8GiB"), "{lines:?}");
        assert!(lines.contains(&"start -C go 8GiB"), "{lines:?}");
        assert!(lines.contains(&"start vet go 2GiB"), "{lines:?}");
        // At least one waits; under load a later one may start only after an earlier one ended.
        let waited = String::from_utf8_lossy(&out.stderr);
        assert!(
            (1..=2).contains(
                &waited
                    .matches("whooper: waiting for another go build in this sandbox")
                    .count()
            ),
            "{waited}"
        );

        // go run, go env, and a heavy go's own go don't wait.
        fs::remove_file(&log).unwrap();
        let out = sh(
            &bin,
            &root,
            "go test nested & sleep 0.1; go run . & go env & wait",
        );
        assert!(out.status.success(), "{out:?}");
        // None printed the wait line, and the nested build ran inside its test, not after it.
        assert!(out.stderr.is_empty(), "{out:?}");
        let lines = fs::read_to_string(&log).unwrap();
        let at = |line: &str| lines.lines().position(|l| l.starts_with(line));
        assert!(
            at("start build").unwrap() < at("end test").unwrap(),
            "nested: {lines}"
        );
    }
}
