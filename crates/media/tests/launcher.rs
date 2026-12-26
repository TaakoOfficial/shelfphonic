//! Proves what a media tool can't do, and that every format still works inside those limits.
//! This program has its own `main`, because on Unix it must also be the program that limits
//! a tool, and, to try the things FFmpeg never would, a stand-in for a tool that was taken over.

use std::ffi::OsString;
use std::io::{ErrorKind, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use shelfphonic_media::audio::{AudioTools, Container, Encode, Input, Loudness, Mux, metadata_chapters};
use shelfphonic_media::launcher::{Launcher, Limits, Runner};
use shelfphonic_media::{MediaError, cover, pdf_cover};
use tokio::io::AsyncReadExt;

const STAND_IN: &str = "stand-in";
const LIMITS: Limits = Limits { memory: 1 << 31, cpu_seconds: 60 };

fn main() -> std::process::ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    #[cfg(unix)]
    if args.first().is_some_and(|a| a == shelfphonic_media::launcher::RUNNER_ARG) {
        return shelfphonic_media::launcher::run(args.into_iter().skip(1));
    }
    if args.first().is_some_and(|a| a == STAND_IN) {
        stand_in(&args[1], args.get(2));
        return std::process::ExitCode::SUCCESS;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("a runtime");
    runtime.block_on(tests());
    std::process::ExitCode::SUCCESS
}

/// Tries one thing a hostile file might make a tool do, and says how it went.
fn stand_in(what: &OsString, target: Option<&OsString>) {
    let path = || PathBuf::from(target.expect("a target"));
    let text = || target.and_then(|t| t.to_str()).expect("a target");
    let said = |done: bool| println!("{}", if done { "done" } else { "refused" });
    match what.to_str().expect("a task") {
        "environment" => std::env::vars_os().for_each(|(name, _)| println!("{}", name.to_string_lossy())),
        "folder" => println!("{}", std::env::current_dir().expect("a folder").display()),
        "read" => said(std::fs::read(path()).is_ok()),
        "write" => said(std::fs::write(path(), b"x").is_ok()),
        "connect" => said(std::net::TcpStream::connect(text()).is_ok()),
        "udp" => said(std::net::UdpSocket::bind("127.0.0.1:0").is_ok()),
        "spawn" => said(Command::new("/bin/true").status().is_ok()),
        "thread" => said(std::thread::spawn(|| ()).join().is_ok()),
        #[cfg(windows)]
        "forward" => {
            let program = std::env::current_exe().expect("the stand-in");
            Command::new(program).args([STAND_IN, "hold-output"]).status().expect("the forwarded tool");
        }
        // Asks for so many bytes at once, and says whether it got them.
        #[cfg(windows)]
        "allocate" => {
            let mut room = Vec::<u8>::new();
            said(room.try_reserve_exact(text().parse().expect("a size")).is_ok());
        }
        #[cfg(windows)]
        "forward-allocate" => {
            let program = std::env::current_exe().expect("the stand-in");
            Command::new(program).args([STAND_IN, "allocate", text()]).status().expect("the tool");
        }
        #[cfg(windows)]
        "write-too-much" => std::fs::write(path(), vec![0; 2 << 20]).expect("write"),
        // Goes on long after it should have been stopped, but not until the disk is full.
        #[cfg(windows)]
        "write-for-ever" => {
            let mut file = std::fs::OpenOptions::new().write(true).open(path()).expect("the file");
            for _ in 0..512 {
                file.write_all(&vec![0; 1 << 20]).expect("write");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        #[cfg(windows)]
        "hold-output" => {
            println!("ready");
            std::io::stdout().flush().expect("signal readiness");
            std::thread::sleep(std::time::Duration::from_secs(12));
        }
        #[cfg(target_os = "linux")]
        "signal-check" => said(rustix::process::test_kill_process(rustix::process::getpid()).is_ok()),
        #[cfg(target_os = "linux")]
        "explicit-limits" => {
            use rustix::process::{Resource, getpid, getrlimit, prlimit};
            let limits = getrlimit(Resource::Nofile);
            said(prlimit(Some(getpid()), Resource::Nofile, limits).is_ok());
        }
        "memory" => said(Vec::<u8>::new().try_reserve_exact(3 << 30).is_ok()),
        "spin" => loop {
            std::hint::black_box(0);
        },
        other => panic!("unknown task {other}"),
    }
}

async fn tests() {
    let wanted: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with('-')).collect();
    let runs = |name: &str| wanted.is_empty() || wanted.iter().any(|w| name.contains(w.as_str()));
    macro_rules! run {
        ($($test:ident),* $(,)?) => {$(
            if runs(stringify!($test)) {
                $test().await;
                println!("test {} ... ok", stringify!($test));
            }
        )*};
    }
    run!(
        a_tool_gets_no_environment_and_a_folder_of_its_own,
        a_program_that_is_not_there_is_unavailable,
        a_pdfs_first_page_is_drawn_or_the_tool_is_said_to_be_missing,
        every_format_is_read_and_converted,
        a_relative_path_and_an_odd_name_are_still_read,
        playlists_in_disguise_open_nothing,
        only_this_machine_is_read_over_the_network,
        new_files_are_made_inside_the_same_limits,
    );
    #[cfg(windows)]
    run!(
        dropping_a_forwarder_also_stops_the_tool,
        a_tool_and_what_it_starts_have_limited_memory,
        ffmpeg_is_held_to_the_memory_limit,
        a_file_being_put_together_cannot_outgrow_its_limit,
    );
    #[cfg(target_os = "linux")]
    run!(
        a_tool_can_open_only_what_it_was_asked_about,
        a_tool_can_reach_no_network_but_the_one_port,
        a_tool_can_start_no_process,
        a_tool_cannot_signal_or_set_limits_by_pid,
        a_tool_has_limited_memory_and_cpu_time,
        a_tool_putting_a_file_together_writes_only_that_file,
        a_tool_that_cannot_start_is_unavailable,
    );
}

/// Like a Chocolatey shim, the first process starts the real tool with inherited pipes.
#[cfg(windows)]
async fn dropping_a_forwarder_also_stops_the_tool() {
    use std::time::Duration;

    use shelfphonic_media::launcher::{Reach, ToolChild};
    use tokio::io::{AsyncBufReadExt, BufReader};

    let bench = Bench::new();
    let me = std::env::current_exe().expect("this program");
    let mut command =
        bench.launcher.command(me.to_str().expect("path"), Reach::Nothing, LIMITS).expect("a tool");
    command.args([STAND_IN, "forward"]).stdout(Stdio::piped());
    let mut child = ToolChild::spawn(command).expect("start the forwarder");
    let mut lines = BufReader::new(child.stdout.take().expect("output")).lines();
    let ready = tokio::time::timeout(Duration::from_secs(10), lines.next_line()).await;
    assert_eq!(ready.expect("the tool starts").expect("readiness").as_deref(), Some("ready"));
    drop(child);
    let end = tokio::time::timeout(Duration::from_secs(3), lines.next_line()).await;
    assert!(end.expect("a descendant kept the pipe open").expect("end of output").is_none());
}

/// Starts the stand-in as the server starts a tool, and returns what it said.
#[cfg(windows)]
async fn started(bench: &Bench, what: &str, target: &str, limits: Limits) -> String {
    use shelfphonic_media::launcher::{Reach, ToolChild};

    let me = std::env::current_exe().expect("this program");
    let mut command =
        bench.launcher.command(me.to_str().expect("path"), Reach::Nothing, limits).expect("a tool");
    command.args([STAND_IN, what, target]).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = ToolChild::spawn(command).expect("start the stand-in");
    let mut said = String::new();
    child.stdout.take().expect("output").read_to_string(&mut said).await.expect("its answer");
    child.wait().await.expect("an exit");
    said.trim().to_owned()
}

/// The stand-in asks for more than it is allowed, and then so does a process it starts.
#[cfg(windows)]
async fn a_tool_and_what_it_starts_have_limited_memory() {
    let bench = Bench::new();
    let small = Limits { memory: 256 << 20, cpu_seconds: 60 };
    let large = Limits { memory: 2 << 30, cpu_seconds: 60 };
    let asked = (512u64 << 20).to_string();
    for what in ["allocate", "forward-allocate"] {
        // Shows that it is the limit that refuses, and not the machine.
        assert_eq!(started(&bench, what, &asked, large).await, "done", "{what}");
        assert_eq!(started(&bench, what, &asked, small).await, "refused", "{what}");
    }
}

/// The real tool: a picture that needs more memory than it may have.
#[cfg(windows)]
async fn ffmpeg_is_held_to_the_memory_limit() {
    use shelfphonic_media::launcher::{Reach, ToolChild};

    let bench = Bench::new();
    let run = async |memory: u64| {
        let limits = Limits { memory, cpu_seconds: 60 };
        let mut command = bench.launcher.command("ffmpeg", Reach::Nothing, limits).expect("FFmpeg");
        // One frame of 8000 by 8000 is 256 MB as it is, before anything is done with it.
        command.args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", "color=size=8000x8000"]);
        command.args(["-frames:v", "1", "-pix_fmt", "rgba", "-f", "rawvideo", "-y", "NUL"]);
        command.stdout(Stdio::null()).stderr(Stdio::null());
        let mut child = ToolChild::spawn(command).expect("start FFmpeg");
        child.wait().await.expect("an exit").success()
    };
    assert!(run(2 << 30).await, "it works with room");
    assert!(!run(128 << 20).await, "it fails without");
}

/// Windows limits no file's size, so the server watches it and ends the tool.
#[cfg(windows)]
async fn a_file_being_put_together_cannot_outgrow_its_limit() {
    use shelfphonic_media::launcher::{Reach, ToolChild};

    let bench = Bench::new();
    let out = bench.path("out");
    let me = std::env::current_exe().expect("this program");
    let me = me.to_str().expect("path");
    let run = async |what: &str| {
        std::fs::write(&out, "").expect("a file");
        let reach = Reach::Write { read: &[], write: &out, most: 1 << 20 };
        let mut command = bench.launcher.command(me, reach, LIMITS).expect("a tool");
        command.args([STAND_IN, what]).arg(&out).stdout(Stdio::null());
        let mut child = ToolChild::spawn(command).expect("start the stand-in");
        let waited = tokio::time::timeout(std::time::Duration::from_secs(20), child.wait()).await;
        waited.expect("it is ended").map(|status| status.success()).map_err(|error| error.kind())
    };
    assert_eq!(run("write").await, Ok(true));
    // One that never stops by itself, and one that is over and done before it is looked at.
    assert_eq!(run("write-for-ever").await, Err(ErrorKind::FileTooLarge));
    assert!(std::fs::metadata(&out).expect("a file").len() < 512 << 20, "it was stopped in time");
    assert_eq!(run("write-too-much").await, Err(ErrorKind::FileTooLarge));
}

struct Bench {
    dir: tempfile::TempDir,
    launcher: Launcher,
}

impl Bench {
    fn new() -> Self {
        Self::with(true)
    }

    fn with(sandbox: bool) -> Self {
        let dir = tempfile::tempdir().expect("a folder");
        std::fs::create_dir(dir.path().join("work")).expect("a folder");
        let runner = cfg!(unix).then(|| {
            let me = std::env::current_exe().expect("this program");
            Runner::new(me, [shelfphonic_media::launcher::RUNNER_ARG])
        });
        let launcher = Launcher::new(dir.path().join("work"), runner, sandbox);
        Self { dir, launcher }
    }

    fn tools(&self) -> AudioTools {
        AudioTools { ffprobe: "ffprobe".into(), ffmpeg: "ffmpeg".into(), launcher: self.launcher.clone() }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// Runs the stand-in with the launcher's limits. Returns what it said.
    async fn attempt(
        &self,
        what: &str,
        target: &str,
        reach: shelfphonic_media::launcher::Reach<'_>,
        limits: Limits,
    ) -> std::process::Output {
        let me = std::env::current_exe().expect("this program");
        let me = me.to_str().expect("a plain path");
        let mut command = self.launcher.command(me, reach, limits).expect("the stand-in");
        command.args([STAND_IN, what, target]).stdout(Stdio::piped()).stderr(Stdio::piped());
        command.output().await.expect("the stand-in ran")
    }

    async fn says(&self, what: &str, target: &str, reach: shelfphonic_media::launcher::Reach<'_>) -> String {
        let output = self.attempt(what, target, reach, LIMITS).await;
        assert!(output.status.success(), "{what}: {output:?}");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }
}

/// Makes real audio with FFmpeg, from a tone.
fn make(path: &Path, args: &[&str]) {
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i", "sine=duration=3:sample_rate=48000"])
        .args(args)
        .arg(path)
        .status()
        .expect("these tests need FFmpeg");
    assert!(status.success(), "{path:?}");
}

/// A one page PDF, 300 by 400 points, with a black square on it. The font is not embedded.
fn page_with_a_square() -> Vec<u8> {
    let content = "0 0 0 rg 50 50 200 200 re f BT /F1 48 Tf 30 340 Td (Page one) Tj ET";
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>".to_owned(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_owned(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 400]/Resources<</Font<</F1 4 0 R>>>>/Contents 5 0 R>>"
            .to_owned(),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_owned(),
        format!("<</Length {}>>stream\n{content}\nendstream", content.len()),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (number, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        write!(out, "{} 0 obj\n{object}\nendobj\n", number + 1).expect("written");
    }
    let table = out.len();
    write!(out, "xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).expect("written");
    for offset in offsets {
        writeln!(out, "{offset:010} 00000 n ").expect("written");
    }
    write!(out, "trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{table}\n%%EOF\n", objects.len() + 1)
        .expect("written");
    out
}

/// Under the real limits. On Linux, where CI and the container run it, the tool is required;
/// elsewhere it is tried if it happens to be installed.
async fn a_pdfs_first_page_is_drawn_or_the_tool_is_said_to_be_missing() {
    let bench = Bench::new();
    let book = bench.path("A book, -odd name.pdf");
    std::fs::write(&book, page_with_a_square()).expect("written");

    let missing = pdf_cover::render(&bench.launcher, "no-such-pdftoppm", &book).await;
    assert!(matches!(missing, Err(MediaError::ToolUnavailable(_))), "{missing:?}");
    assert!(!pdf_cover::available(&bench.launcher, "no-such-pdftoppm"));
    if !pdf_cover::available(&bench.launcher, "pdftoppm") {
        if cfg!(target_os = "linux") {
            panic!("these tests need Poppler's pdftoppm");
        }
        println!("  pdftoppm is not installed: drawing a page was not tried");
        return;
    }

    let picture = pdf_cover::render(&bench.launcher, "pdftoppm", &book).await.expect("a picture");
    let stored = cover::store(&bench.path("covers"), &picture).expect("a picture that can be used");
    assert_eq!((stored.width, stored.height), (900, 1200));

    for junk in [&b"%PDF-1.4 and nothing more"[..], b""] {
        std::fs::write(&book, junk).expect("written");
        let drawn = pdf_cover::render(&bench.launcher, "pdftoppm", &book).await;
        assert!(matches!(drawn, Err(MediaError::Corrupt(_))), "{drawn:?}");
    }
}

async fn a_tool_gets_no_environment_and_a_folder_of_its_own() {
    use shelfphonic_media::launcher::Reach;
    let bench = Bench::new();
    let names = bench.says("environment", "", Reach::Nothing).await;
    let allowed = [
        "LD_LIBRARY_PATH",
        "SystemRoot",
        "windir",
        "MALLOC_ARENA_MAX",
        "OMP_NUM_THREADS",
        "OPENBLAS_NUM_THREADS",
    ];
    for name in names.lines() {
        assert!(allowed.iter().any(|a| a.eq_ignore_ascii_case(name)), "{name} reached the tool");
    }
    assert!(std::env::var_os("PATH").is_some(), "there was something to leave behind");

    let folder = bench.says("folder", "", Reach::Nothing).await;
    let expected = bench.path("work").canonicalize().expect("the work folder");
    assert_eq!(Path::new(&folder).canonicalize().expect("a folder"), expected);
}

async fn a_program_that_is_not_there_is_unavailable() {
    let bench = Bench::new();
    let mut tools = bench.tools();
    tools.ffprobe = "no-such-program".into();
    assert!(!tools.available().await);
    let result = tools.probe(Path::new("x.mp3")).await;
    assert!(matches!(result, Err(MediaError::ToolUnavailable("ffprobe"))), "{result:?}");
}

async fn every_format_is_read_and_converted() {
    let bench = Bench::new();
    let tools = bench.tools();
    assert!(tools.available().await, "these tests need FFmpeg");
    let art = bench.path("art.png");
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i", "color=size=64x64", "-frames:v", "1"])
        .arg(&art)
        .status()
        .expect("these tests need FFmpeg");
    assert!(status.success());
    let art = art.to_str().expect("a plain path").to_owned();
    let pictured: &[&str] = &["-i", &art, "-map", "0:a", "-map", "1:v", "-c:v", "copy"];
    let attached = [pictured, &["-disposition:v", "attached_pic"]].concat();
    let formats: &[(&str, &str, &[&str])] = &[
        ("book.m4b", "aac", &[&attached[..], &["-f", "mp4"]].concat()),
        ("track.m4a", "aac", &[]),
        ("lossless.m4a", "alac", &["-c:a", "alac"]),
        ("track.mp3", "mp3", &attached),
        ("track.flac", "flac", &attached),
        ("track.aac", "aac", &["-c:a", "aac", "-f", "adts"]),
        ("track.ogg", "vorbis", &["-c:a", "libvorbis"]),
        ("track.opus", "opus", &["-c:a", "libopus"]),
        ("track.wav", "pcm_s16le", &[]),
    ];
    for (name, codec, args) in formats {
        let path = bench.path(name);
        make(&path, args);
        let info = tools.probe(&path).await.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(info.codec, *codec, "{name}");
        assert!((2_500..4_000).contains(&info.duration_ms), "{name}: {}", info.duration_ms);
        let segment =
            tools.segment(&path, 1_000, 1_000, 5_000).await.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(segment.first(), Some(&0x47), "{name}: an MPEG-TS packet");
        let mut child = tools.convert(&path, 500).expect("FFmpeg starts");
        let mut converted = Vec::new();
        let mut output = child.stdout.take().expect("its output");
        output.read_to_end(&mut converted).await.expect("audio");
        assert!(converted.len() > 10_000, "{name}: {} bytes", converted.len());
        assert!(child.wait().await.expect("an exit").success(), "{name}");
        if info.has_cover {
            let cover = tools.extract_cover(&path).await.unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(cover.starts_with(b"\x89PNG"), "{name}");
        } else {
            assert!(!["book.m4b", "track.mp3", "track.flac"].contains(name), "{name} lost its picture");
        }
    }
}

async fn a_relative_path_and_an_odd_name_are_still_read() {
    let bench = Bench::new();
    let tools = bench.tools();
    let here = tempfile::tempdir_in(".").expect("a folder");
    // A name that must not be taken for a protocol or an option.
    let name = if cfg!(windows) { "-i concat a b.mp3" } else { "-i concat:a|b.mp3" };
    let relative = Path::new(here.path().file_name().expect("a name")).join(name);
    make(&std::path::absolute(&relative).expect("a full path"), &[]);
    tools.probe(&relative).await.expect("read from the folder the server stands in");
}

async fn playlists_in_disguise_open_nothing() {
    let bench = Bench::new();
    let tools = bench.tools();
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    listener.set_nonblocking(true).expect("a socket");
    let address = listener.local_addr().expect("an address");
    let secret = bench.path("secret.mp3");
    make(&secret, &[]);
    let file = secret.to_str().expect("a plain path").replace('\\', "/");
    let remote = format!("http://{address}/a.mp3");
    let playlists = [
        format!("#EXTM3U\n#EXT-X-TARGETDURATION:3\n#EXTINF:3,\n{file}\n#EXT-X-ENDLIST\n"),
        format!("#EXTM3U\n#EXT-X-TARGETDURATION:3\n#EXTINF:3,\n{remote}\n#EXT-X-ENDLIST\n"),
        format!("ffconcat version 1.0\nfile 'file:{file}'\n"),
        format!("ffconcat version 1.0\nfile '{remote}'\n"),
        format!(
            "<?xml version=\"1.0\"?><MPD xmlns=\"urn:mpeg:dash:schema:mpd:2011\" type=\"static\" \
             mediaPresentationDuration=\"PT3S\"><Period><AdaptationSet><Representation id=\"a\">\
             <BaseURL>{remote}</BaseURL></Representation></AdaptationSet></Period></MPD>"
        ),
        format!(
            "v=0\no=- 0 0 IN IP4 127.0.0.1\ns=x\nc=IN IP4 127.0.0.1\nt=0 0\nm=audio {} RTP/AVP 0\n",
            address.port()
        ),
    ];
    for (number, text) in playlists.iter().enumerate() {
        for extension in ["mp3", "m4b", "ogg"] {
            let path = bench.path(&format!("hostile{number}.{extension}"));
            std::fs::File::create(&path).and_then(|mut f| f.write_all(text.as_bytes())).expect("a file");
            // FFmpeg may make something of the text itself as audio, but never of what it names.
            if let Ok(info) = tools.probe(&path).await {
                assert!(info.duration_ms < 1_000, "{number}.{extension} followed the playlist");
            }
            let segment = tools.segment(&path, 0, 2_000, 0).await.unwrap_or_default();
            assert!(segment.len() < 4_000, "{number}.{extension} followed the playlist");
            let _ = tools.extract_cover(&path).await;
            let mut child = tools.convert(&path, 0).expect("FFmpeg starts");
            let mut converted = Vec::new();
            child.stdout.take().expect("its output").read_to_end(&mut converted).await.expect("an end");
            assert!(converted.len() < 4_000, "{number}.{extension} followed the playlist");
        }
    }
    let visit = listener.accept().map(|_| ()).map_err(|e| e.kind());
    assert_eq!(visit, Err(ErrorKind::WouldBlock), "a tool went to the network");
}

async fn only_this_machine_is_read_over_the_network() {
    let tools = Bench::new().tools();
    for address in ["http://example.com/a.mp3", "https://127.0.0.1:1/a", "concat:a|b", "/etc/passwd"] {
        let result = tools.probe(Input::Http(address)).await;
        assert!(matches!(result, Err(MediaError::Io(_))), "{address}: {result:?}");
    }
}

/// Decoding, encoding, checking and putting a file together, as the audiobook tools do.
async fn new_files_are_made_inside_the_same_limits() {
    use tokio::io::AsyncWriteExt;

    let bench = Bench::new();
    let tools = bench.tools();
    let source = bench.path("source.mp3");
    make(&source, &[]);
    tools.check(&source).await.expect("a sound file");

    let mut decoder = tools.decode(&source, 1).expect("FFmpeg starts");
    let mut pcm = Vec::new();
    decoder.stdout.take().expect("its output").read_to_end(&mut pcm).await.expect("audio");
    assert!(decoder.wait().await.expect("an exit").success());
    // Three seconds of 16-bit mono.
    assert!((250_000..280_000).contains(&pcm.len()), "{}", pcm.len());

    let mut meter = tools.measure(1, 60_000).expect("FFmpeg starts");
    let mut input = meter.stdin.take().expect("its input");
    let mut said = meter.stderr_pipe().expect("its report");
    let mut report = String::new();
    let feed = async {
        input.write_all(&pcm).await.expect("taken");
        drop(input);
    };
    let ((), heard) = tokio::join!(feed, said.read_to_string(&mut report));
    heard.expect("a report");
    assert!(meter.wait().await.expect("an exit").success(), "{report}");
    let loudness = Loudness::from_report(&report).expect("a report").expect("sound");

    let settings = Encode { channels: 1, bitrate_kbps: 64, loudness: Some(loudness), length_ms: 60_000 };
    let mut encoder = tools.encode(settings).expect("FFmpeg starts");
    let mut input = encoder.stdin.take().expect("its input");
    let mut output = encoder.stdout.take().expect("its output");
    let mut aac = Vec::new();
    let feed = async move {
        input.write_all(&pcm).await.expect("taken");
        drop(input);
    };
    let collect = output.read_to_end(&mut aac);
    let ((), collected) = tokio::join!(feed, collect);
    collected.expect("audio");
    assert!(encoder.wait().await.expect("an exit").success());

    let audio = bench.path("audio.aac");
    std::fs::write(&audio, &aac).expect("a file");
    let chapters = bench.path("chapters.txt");
    let text = metadata_chapters([(0, 1000, "One"), (1000, 3000, "Two")]);
    std::fs::write(&chapters, text).expect("a file");
    let cover = bench.path("cover.jpg");
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i", "color=size=64x64", "-frames:v", "1"])
        .arg(&cover)
        .status()
        .expect("these tests need FFmpeg");
    assert!(status.success());
    let tags = [("album", "Made".to_owned())];
    let out = bench.path("book.m4b");
    std::fs::File::create(&out).expect("a file");
    let mux = Mux {
        audio: &audio,
        chapters: Some(&chapters),
        cover: Some(&cover),
        tags: &tags,
        container: Container::Mp4,
        out: &out,
        most_bytes: 10 << 20,
    };
    tools.mux(&mux).await.expect("put together");
    let info = tools.probe(&out).await.expect("readable");
    assert_eq!(info.chapters.len(), 2);
    assert!(info.has_cover);
    assert_eq!(info.tags.book.title.as_deref(), Some("Made"));

    // A playlist that names another file gives nothing away.
    let secret = bench.path("secret.mp3");
    make(&secret, &[]);
    let hostile = bench.path("hostile.mp3");
    let name = secret.to_str().expect("a plain path").replace('\\', "/");
    std::fs::write(&hostile, format!("ffconcat version 1.0\nfile 'file:{name}'\n")).expect("a file");
    let out = bench.path("copy.mp3");
    std::fs::File::create(&out).expect("a file");
    let mux =
        Mux { audio: &hostile, chapters: None, cover: None, container: Container::Mp3, out: &out, ..mux };
    assert!(tools.mux(&mux).await.is_err() || std::fs::metadata(&out).expect("a file").len() < 4_000);
    assert!(tools.check(&hostile).await.is_err());
}

#[cfg(target_os = "linux")]
async fn a_tool_putting_a_file_together_writes_only_that_file() {
    use shelfphonic_media::launcher::Reach;
    let bench = Bench::new();
    let text = |p: &Path| p.to_str().expect("a plain path").to_owned();
    let [input, beside, out, other] = ["input", "beside", "out", "other"].map(|n| bench.path(n));
    for path in [&input, &beside, &out, &other] {
        std::fs::write(path, "x").expect("a file");
    }
    let read: [&Path; 2] = [&input, &beside];
    let reach = Reach::Write { read: &read, write: &out, most: 1 << 20 };
    assert_eq!(bench.says("write", &text(&out), reach).await, "done");
    if !landlock(&bench).await {
        return;
    }
    assert_eq!(bench.says("read", &text(&beside), reach).await, "done");
    assert_eq!(bench.says("write", &text(&beside), reach).await, "refused");
    assert_eq!(bench.says("read", &text(&other), reach).await, "refused");
    assert_eq!(bench.says("write", &text(&other), reach).await, "refused");
    assert_eq!(bench.says("write", &text(&bench.path("new")), reach).await, "refused");
    assert_eq!(bench.says("write", "/proc/self/fd/0", reach).await, "refused");
}

/// Whether the kernel has Landlock. Without it the file checks can't be made, which is said
/// rather than passed over.
#[cfg(target_os = "linux")]
async fn landlock(bench: &Bench) -> bool {
    let report = bench.launcher.report().await.expect("a report");
    println!("  the kernel's sandbox: {report}");
    assert!(report.contains("system calls: enforced"), "{report}");
    let present = !report.contains("files: not enforced");
    if !present {
        println!("  SKIPPED the file checks: this kernel has no Landlock");
    }
    present
}

#[cfg(target_os = "linux")]
async fn a_tool_can_open_only_what_it_was_asked_about() {
    use shelfphonic_media::launcher::Reach;
    let bench = Bench::new();
    let (input, secret) = (bench.path("input"), bench.path("secret"));
    std::fs::write(&input, "audio").expect("a file");
    std::fs::write(&secret, "key").expect("a file");
    let text = |p: &Path| p.to_str().expect("a plain path").to_owned();

    // Writing is refused on any kernel: no file may grow.
    let target = bench.path("work/made");
    let output = bench.attempt("write", &text(&target), Reach::File(&input), LIMITS).await;
    assert!(!String::from_utf8_lossy(&output.stdout).contains("done"), "{output:?}");
    assert!(std::fs::read(&target).unwrap_or_default().is_empty());

    if !landlock(&bench).await {
        return;
    }
    assert!(!target.exists());
    assert_eq!(bench.says("read", "/proc/self/fd/0", Reach::File(&input)).await, "done");
    assert_eq!(bench.says("read", &text(&secret), Reach::File(&input)).await, "refused");
    assert_eq!(bench.says("read", &text(&secret), Reach::Nothing).await, "refused");
    assert_eq!(bench.says("read", "/etc/passwd", Reach::File(&input)).await, "refused");
    // The server's own memory and environment.
    let server = format!("/proc/{}/environ", std::process::id());
    assert_eq!(bench.says("read", &server, Reach::File(&input)).await, "refused");
    // Turning the sandbox off leaves the file as readable as it was.
    let open = Bench::with(false);
    assert_eq!(open.says("read", &text(&secret), Reach::Nothing).await, "done");
}

#[cfg(target_os = "linux")]
async fn a_tool_can_reach_no_network_but_the_one_port() {
    use shelfphonic_media::launcher::Reach;
    let bench = Bench::new();
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let other = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = listener.local_addr().expect("an address");
    let elsewhere = other.local_addr().expect("an address").to_string();
    let input = bench.path("input");
    std::fs::write(&input, "audio").expect("a file");

    for reach in [Reach::File(&input), Reach::Nothing] {
        assert_eq!(bench.says("connect", &address.to_string(), reach).await, "refused");
        assert_eq!(bench.says("udp", "", reach).await, "refused");
    }
    let reach = Reach::Loopback(address.port());
    assert_eq!(bench.says("connect", &address.to_string(), reach).await, "done");
    assert_eq!(bench.says("udp", "", reach).await, "refused");
    // Landlock learnt about TCP ports in Linux 6.7.
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").expect("a kernel");
    let mut parts = release.split(['.', '-']).map(|p| p.trim().parse::<u32>().unwrap_or(0));
    let version = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    if landlock(&bench).await && version >= (6, 7) {
        assert_eq!(bench.says("connect", &elsewhere, reach).await, "refused");
    } else {
        println!("  SKIPPED the check of other ports: it needs Linux 6.7 with Landlock");
    }
}

#[cfg(target_os = "linux")]
async fn a_tool_can_start_no_process() {
    use shelfphonic_media::launcher::Reach;
    let bench = Bench::new();
    assert_eq!(bench.says("spawn", "", Reach::Nothing).await, "refused");
    assert_eq!(bench.says("thread", "", Reach::Nothing).await, "done");
}

#[cfg(target_os = "linux")]
async fn a_tool_cannot_signal_or_set_limits_by_pid() {
    use shelfphonic_media::launcher::Reach;
    let open = Bench::with(false);
    let confined = Bench::new();
    for operation in ["signal-check", "explicit-limits"] {
        assert_eq!(open.says(operation, "", Reach::Nothing).await, "done");
        assert_eq!(confined.says(operation, "", Reach::Nothing).await, "refused");
    }
}

#[cfg(target_os = "linux")]
async fn a_tool_has_limited_memory_and_cpu_time() {
    use std::os::unix::process::ExitStatusExt;

    use shelfphonic_media::launcher::Reach;
    let bench = Bench::new();
    assert_eq!(bench.says("memory", "", Reach::Nothing).await, "refused");
    let short = Limits { cpu_seconds: 1, ..LIMITS };
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(120),
        bench.attempt("spin", "", Reach::Nothing, short),
    )
    .await
    .expect("stopped by its CPU limit");
    assert!(matches!(output.status.signal(), Some(9 | 24)), "{output:?}");
}

#[cfg(target_os = "linux")]
async fn a_tool_that_cannot_start_is_unavailable() {
    use std::os::unix::fs::PermissionsExt;
    let bench = Bench::new();
    let broken = bench.path("broken");
    // A script for an interpreter that isn't there, which `exec` refuses.
    std::fs::write(&broken, "#!/no/such/interpreter\n").expect("a file");
    std::fs::set_permissions(&broken, std::fs::Permissions::from_mode(0o755)).expect("a mode");
    let mut tools = bench.tools();
    tools.ffprobe = broken.to_str().expect("a plain path").into();
    let input = bench.path("x.mp3");
    std::fs::write(&input, b"audio").expect("an input");
    let result = tools.probe(&input).await;
    // Not the file's fault, so it is read again once the tool works.
    assert!(matches!(result, Err(MediaError::ToolUnavailable("ffprobe"))), "{result:?}");
}
