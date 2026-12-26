//! One running window (SM7, `O-` conditions). The first start listens on a named pipe; a later start hands its PDFs to it
//! and ends. A later start ends only with a receipt: without one it opens its files itself, so a file is never lost.
//!
//! Message: version, body length (both u32, little endian), then the body: the number of paths, and for each its length and
//! its UTF-16 units. Answer: one byte. There are no commands.

use std::ffi::OsString;
use std::hash::{Hash, Hasher};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer};
use tokio::time::{sleep, timeout, Instant};
use crate::open_requests::{is_whole_pdf_path, FileArguments, MAX_PATH_UNITS, MAX_WAITING};
use crate::start_win::{let_come_forward, listen, peer, runner, Runner};

const VERSION: u32 = 1;
const MAX_BODY: usize = 256 * 1024;
const ACCEPTED: u8 = 1;
const REFUSED: u8 = 0;
const HANGS: u8 = 2;
/// For each connection, reading and answering together.
const ANSWER_WITHIN: Duration = Duration::from_secs(2);
/// For a later start, everything together.
const HAND_OVER_WITHIN: Duration = Duration::from_secs(5);
const TRY_AGAIN: Duration = Duration::from_millis(20);
/// How often a copy that runs beside the first one looks whether it can listen now.
const LISTEN_AGAIN: Duration = Duration::from_secs(5);
const ACCESS_DENIED: i32 = 5;

/// `None` when the files do not fit in one message.
fn encode(files: &[PathBuf]) -> Option<Vec<u8>> {
    if files.len() > MAX_WAITING { return None; }
    let mut body = u32::try_from(files.len()).ok()?.to_le_bytes().to_vec();
    for file in files {
        let units: Vec<u16> = file.as_os_str().encode_wide().collect();
        if units.is_empty() || units.len() > MAX_PATH_UNITS { return None; }
        body.extend(u32::try_from(units.len()).ok()?.to_le_bytes());
        body.extend(units.iter().flat_map(|unit| unit.to_le_bytes()));
        if body.len() > MAX_BODY { return None; }
    }
    let mut message = VERSION.to_le_bytes().to_vec();
    message.extend(u32::try_from(body.len()).ok()?.to_le_bytes());
    message.extend(body);
    Some(message)
}

/// All of it or nothing.
fn decode(body: &[u8]) -> Option<Vec<PathBuf>> {
    fn number(body: &mut &[u8]) -> Option<usize> { let (number, rest) = body.split_first_chunk::<4>()?; *body = rest; usize::try_from(u32::from_le_bytes(*number)).ok() }
    let mut rest = body;
    let count = number(&mut rest)?;
    if count > MAX_WAITING { return None; }
    let mut files = Vec::with_capacity(count);
    for _ in 0..count {
        let units = number(&mut rest)?;
        if units == 0 || units > MAX_PATH_UNITS { return None; }
        let (path, after) = rest.split_at_checked(units * 2)?;
        rest = after;
        let units: Vec<u16> = path.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
        let path = PathBuf::from(OsString::from_wide(&units));
        if units.contains(&0) || !is_whole_pdf_path(&path) { return None; }
        files.push(path);
    }
    rest.is_empty().then_some(files)
}

/// Every user, session and level of rights has its own name, so those never meet. `scope` is the test data folder.
fn pipe_name(identifier: &str, me: &Runner, scope: Option<&Path>) -> String {
    let mut name = format!(r"\\.\pipe\{identifier}.open.{}.{}", me.user, me.session);
    if me.elevated { name.push_str(".elevated"); }
    if cfg!(debug_assertions) { name.push_str(".debug"); }
    if let Some(scope) = scope {
        let mut hasher = std::hash::DefaultHasher::new();
        scope.as_os_str().to_ascii_lowercase().hash(&mut hasher);
        name.push_str(&format!(".{:016x}", hasher.finish()));
    }
    name
}

/// What the first window does with the files of a later start. Unless it takes them, the later start opens them itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Taken { Yes, Closing, Hangs }
pub(crate) type Take = Arc<dyn Fn(Vec<PathBuf>) -> Taken + Send + Sync>;

pub(crate) struct Listener { name: String, me: Runner, pipe: Option<NamedPipeServer>, apart: bool }

pub(crate) enum Start {
    /// The first window has the files: this process ends.
    HandedOver,
    /// This process opens its files itself, and listens as soon as it can.
    Run(Option<Listener>),
}

impl Start {
    /// Whether this process needs a browser of its own. Copies of the app share one browser process, and it can wait for the
    /// window of any of them: beside a window that hangs, the new one would stay empty. Only a first window that says that it
    /// is closing is known to be well.
    pub(crate) fn apart(&self) -> bool { matches!(self, Self::Run(Some(listener)) if listener.apart) }
}

/// Runs before recovery, the PDF engine and the window are started (SM7 O-11).
pub(crate) async fn start(identifier: &str, arguments: &FileArguments, scope: Option<&Path>) -> Start {
    let Some(me) = runner(std::process::id()) else { return Start::Run(None) };
    let name = pipe_name(identifier, &me, scope);
    start_as(name, me, arguments, HAND_OVER_WITHIN).await
}

async fn start_as(name: String, me: Runner, arguments: &FileArguments, within: Duration) -> Start {
    let end = Instant::now() + within;
    // Files that were refused are named in a message, which only the process that got them can show.
    let message = if arguments.refused.is_empty() { encode(&arguments.files) } else { None };
    let mut apart = true;
    loop {
        if let Ok(pipe) = listen(&name, &me, true) { return Start::Run(Some(Listener { name, me, pipe: Some(pipe), apart: false })); }
        let Some(message) = &message else { break };
        match timeout(end.saturating_duration_since(Instant::now()), hand_over(&name, &me, message)).await {
            Ok(HandOver::Accepted) => return Start::HandedOver,
            Ok(HandOver::TryAgain) if Instant::now() + TRY_AGAIN < end => sleep(TRY_AGAIN).await,
            Ok(HandOver::Closing) => { apart = false; break; }
            _ => break,
        }
    }
    Start::Run(Some(Listener { name, me, pipe: None, apart }))
}

enum HandOver { Accepted, Closing, TryAgain, Failed }

async fn hand_over(name: &str, me: &Runner, message: &[u8]) -> HandOver {
    let mut pipe = match ClientOptions::new().open(name) {
        Ok(pipe) => pipe,
        // Someone else's pipe.
        Err(error) if error.raw_os_error() == Some(ACCESS_DENIED) => return HandOver::Failed,
        // Busy with another start, or just gone.
        Err(_) => return HandOver::TryAgain,
    };
    let Some(first) = peer(&pipe, true).filter(|process| runner(*process).as_ref() == Some(me)) else { return HandOver::Failed };
    let_come_forward(first);
    let mut answer = [REFUSED];
    let answered = async { pipe.write_all(message).await?; pipe.read_exact(&mut answer).await }.await;
    // The files may have been taken before the answer was lost; opened twice is better than not at all.
    match answer { _ if answered.is_err() => HandOver::Failed, [ACCEPTED] => HandOver::Accepted, [REFUSED] => HandOver::Closing, _ => HandOver::Failed }
}

impl Listener {
    /// Listens until the app ends. There is always one end waiting for the next start.
    pub(crate) async fn run(self, take: Take) {
        let Self { name, me, mut pipe, .. } = self;
        loop {
            let Some(waiting) = pipe.take() else {
                sleep(LISTEN_AGAIN).await;
                pipe = listen(&name, &me, true).ok();
                continue;
            };
            let connected = waiting.connect().await.is_ok();
            // The next end exists before this one is answered or dropped, so the name stays ours.
            while pipe.is_none() { match listen(&name, &me, false) { Ok(next) => pipe = Some(next), Err(_) => sleep(TRY_AGAIN).await } }
            if connected { let (me, take) = (me.clone(), take.clone()); tokio::spawn(async move { let _ = timeout(ANSWER_WITHIN, answer(waiting, &me, &take)).await; }); }
        }
    }
}

async fn answer(mut pipe: NamedPipeServer, me: &Runner, take: &Take) -> io::Result<()> {
    if peer(&pipe, false).and_then(runner).as_ref() != Some(me) { return Ok(()); }
    let version = pipe.read_u32_le().await?;
    let length = pipe.read_u32_le().await? as usize;
    let files = if version == VERSION && length <= MAX_BODY {
        let mut body = vec![0; length];
        pipe.read_exact(&mut body).await?;
        decode(&body)
    } else { None };
    // It asks the window first, which can take a second.
    let take = take.clone();
    let taken = tauri::async_runtime::spawn_blocking(move || files.map(|files| take(files))).await.unwrap_or(Some(Taken::Hangs));
    pipe.write_all(&[match taken { Some(Taken::Yes) => ACCEPTED, Some(Taken::Closing) | None => REFUSED, Some(Taken::Hangs) => HANGS }]).await?;
    pipe.flush().await?;
    // Closing at once could drop the answer before it is read: wait until the other side has closed.
    let _ = pipe.read(&mut [0]).await;
    Ok(())
}

#[cfg(test)]
#[path = "hand_over_tests.rs"]
mod tests;
