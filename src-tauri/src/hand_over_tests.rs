use super::*;
use crate::open_requests::file_arguments;
use std::sync::Mutex;

fn me() -> Runner { runner(std::process::id()).expect("Windows tells who runs this test") }
fn unique(test: &str) -> String { pipe_name("local.test", &me(), Some(&PathBuf::from(format!(r"C:\{test}\{}", std::process::id())))) }
fn files(paths: &[&str]) -> FileArguments { file_arguments(paths.iter().map(OsString::from)) }
fn wait<T>(future: impl std::future::Future<Output = T>) -> T { tauri::async_runtime::block_on(future) }
const SOON: Duration = Duration::from_secs(5);
const SHORT: Duration = Duration::from_millis(400);

type Files = Arc<Mutex<Vec<PathBuf>>>;
fn collect(answer: Taken) -> (Files, Take) {
    let taken = Files::default(); let into = taken.clone();
    (taken, Arc::new(move |files| { if answer == Taken::Yes { into.lock().unwrap().extend(files); } answer }))
}
async fn first(name: &str) -> Listener { match start_as(name.into(), me(), &files(&[]), SOON).await { Start::Run(Some(listener)) if listener.pipe.is_some() => listener, _ => panic!("the first start listens") } }
/// Whether the files were handed over. If not, this start opens them itself.
async fn later(name: &str, paths: &[&str], within: Duration) -> bool { matches!(start_as(name.into(), me(), &files(paths), within).await, Start::HandedOver) }

#[test]
fn a_message_keeps_every_name_exactly_and_bad_ones_are_refused_whole() {
    let odd = PathBuf::from(OsString::from_wide(&[0x43, 0x3a, 0x5c, 0xd800, 0x2e, 0x70, 0x64, 0x66]));
    let long = PathBuf::from(format!(r"C:\{}.pdf", "a".repeat(MAX_PATH_UNITS - 7)));
    let paths = vec![PathBuf::from(r"C:\Pläne 日本\a b.pdf"), PathBuf::from(r"\\server\share\x.PDF"), odd, long];
    let message = encode(&paths).unwrap();
    let body = &message[8..];
    assert_eq!((&message[..4], usize::try_from(u32::from_le_bytes(message[4..8].try_into().unwrap())).unwrap()), (&VERSION.to_le_bytes()[..], body.len()));
    assert_eq!(decode(body), Some(paths));
    assert_eq!(decode(&encode(&[]).unwrap()[8..]), Some(vec![]));
    for cut in [0, 3, 4, 7, 9, body.len() - 1] { assert_eq!(decode(&body[..cut]), None, "{cut}"); }
    assert_eq!(decode(&[body, &[0][..]].concat()), None);
    for bad in ["a.pdf", r"C:\a.txt", "C:\\a\0.pdf", "-x"] { assert_eq!(decode(&encode(&[r"C:\good.pdf".into(), bad.into()]).unwrap()[8..]), None, "{bad}"); }
    let one = PathBuf::from(r"C:\a.pdf");
    assert!(encode(&vec![one.clone(); MAX_WAITING]).is_some() && encode(&vec![one; MAX_WAITING + 1]).is_none());
    assert_eq!(decode(&u32::MAX.to_le_bytes()), None);
    assert!(encode(&vec![PathBuf::from(format!(r"C:\{}.pdf", "a".repeat(30_000))); 5]).is_none(), "over 256 KiB");
}

#[test]
fn the_name_differs_by_user_session_rights_and_test_folder() {
    let me = me();
    let names = [pipe_name("app", &me, None), pipe_name("app", &Runner { user: "S-1-5-21-1".into(), ..me.clone() }, None), pipe_name("app", &Runner { session: me.session + 1, ..me.clone() }, None), pipe_name("app", &Runner { elevated: !me.elevated, ..me.clone() }, None), pipe_name("app", &me, Some(Path::new(r"C:\one"))), pipe_name("app", &me, Some(Path::new(r"C:\two")))];
    for (at, name) in names.iter().enumerate() { assert!(name.starts_with(r"\\.\pipe\app.open.S-1-") && name.len() < 256 && !names[..at].contains(name), "{name}"); }
    assert_eq!(pipe_name("app", &me, Some(Path::new(r"C:\ONE"))), names[4]);
}

#[test]
fn ten_starts_at_once_leave_one_window_with_every_file() {
    wait(async {
        let name = unique("ten");
        let starts = (0..10).map(|n| { let name = name.clone(); tokio::spawn(async move {
            let path = format!(r"C:\{n}.pdf");
            match start_as(name, me(), &files(&[&path]), SOON).await {
                Start::HandedOver => (Vec::new(), None),
                Start::Run(listener) => {
                    let (taken, take) = collect(Taken::Yes);
                    let listener = listener.unwrap();
                    assert!(listener.pipe.is_some(), "a start beside the first one");
                    (vec![PathBuf::from(path)], Some((taken, tokio::spawn(listener.run(take)))))
                }
            }
        }) }).collect::<Vec<_>>();
        let (mut opened, mut windows) = (Vec::new(), Vec::new());
        for start in starts { let (own, window) = start.await.unwrap(); opened.extend(own); windows.extend(window); }
        assert_eq!(windows.len(), 1);
        opened.extend(windows[0].0.lock().unwrap().clone());
        opened.sort();
        assert_eq!(opened, (0..10).map(|n| PathBuf::from(format!(r"C:\{n}.pdf"))).collect::<Vec<_>>());
        windows[0].1.abort();
    });
}

#[test]
fn without_a_receipt_a_later_start_opens_its_files_itself() {
    wait(async {
        // The first process hangs: it holds the name and never answers.
        let name = unique("hang"); let frozen = first(&name).await;
        assert!(!later(&name, &[r"C:\a.pdf"], SHORT).await);
        drop(frozen);
        // It is closing.
        let name = unique("closing"); let (_, take) = collect(Taken::Closing); let window = tokio::spawn(first(&name).await.run(take));
        assert!(!later(&name, &[r"C:\a.pdf"], SOON).await);
        window.abort();
        // A file that must be named in a message, and more files than a message holds.
        let name = unique("named"); let (taken, take) = collect(Taken::Yes); let window = tokio::spawn(first(&name).await.run(take));
        assert!(!later(&name, &[r"C:\a.pdf", "notes.txt"], SOON).await);
        let many: Vec<String> = (0..33).map(|n| format!(r"C:\{n}.pdf")).collect();
        assert!(!later(&name, &many.iter().map(String::as_str).collect::<Vec<_>>(), SOON).await);
        assert!(taken.lock().unwrap().is_empty());
        // Without a file the window only comes forward.
        assert!(later(&name, &[], SOON).await);
        window.abort();
    });
}

#[test]
fn only_a_start_beside_a_window_that_may_hang_gets_a_browser_of_its_own() {
    wait(async {
        let start = |name: String, paths: &'static [&'static str], within| async move { start_as(name, me(), &files(paths), within).await };
        // The process hangs, its window hangs, and a first window that was not asked because a file has to be named.
        let name = unique("apart-1"); let frozen = first(&name).await;
        assert!(!Start::Run(None).apart() && start(name, &[r"C:\a.pdf"], SHORT).await.apart());
        drop(frozen);
        for (test, answer, paths, apart) in [("apart-2", Taken::Hangs, &[r"C:\a.pdf"][..], true), ("apart-3", Taken::Yes, &[r"C:\a.pdf", "notes.txt"], true), ("apart-4", Taken::Closing, &[r"C:\a.pdf"], false)] {
            let name = unique(test); let listener = first(&name).await;
            assert!(!listener.apart);
            let window = tokio::spawn(listener.run(collect(answer).1));
            let later = start(name, paths, SOON).await;
            assert!(matches!(later, Start::Run(Some(_))) && later.apart() == apart, "{test}");
            window.abort();
        }
    });
}

#[test]
fn a_copy_beside_the_first_one_listens_once_the_first_is_gone() {
    wait(async {
        let name = unique("next"); let frozen = first(&name).await;
        let Start::Run(Some(beside)) = start_as(name.clone(), me(), &files(&[r"C:\a.pdf"]), SHORT).await else { panic!("runs beside it") };
        assert!(beside.pipe.is_none());
        let (taken, take) = collect(Taken::Yes); let window = tokio::spawn(beside.run(take));
        drop(frozen); sleep(LISTEN_AGAIN + Duration::from_secs(1)).await;
        assert!(later(&name, &[r"C:\b.pdf"], SOON).await);
        assert_eq!(*taken.lock().unwrap(), [PathBuf::from(r"C:\b.pdf")]);
        window.abort();
    });
}

#[test]
fn another_program_user_or_session_gets_and_gives_nothing() {
    wait(async {
        let others = [Runner { program: r"c:\other.exe".into(), ..me() }, Runner { user: "S-1-5-18".into(), ..me() }, Runner { session: me().session + 1, ..me() }, Runner { elevated: !me().elevated, ..me() }, Runner { level: "S-1-16-4096".into(), ..me() }];
        for other in others {
            let name = unique("other"); let (taken, take) = collect(Taken::Yes);
            // The listener expects someone else than this process.
            let mut listener = first(&name).await; listener.me = other.clone();
            let window = tokio::spawn(listener.run(take));
            assert!(!later(&name, &[r"C:\a.pdf"], SHORT).await);
            // The later start expects someone else than this process.
            assert!(matches!(hand_over(&name, &other, &encode(&[r"C:\a.pdf".into()]).unwrap()).await, HandOver::Failed));
            assert!(taken.lock().unwrap().is_empty());
            window.abort(); let _ = window.await;
        }
    });
}

#[test]
fn bad_messages_are_refused_and_the_next_start_is_still_served() {
    async fn send(name: &str, message: &[u8]) -> Option<u8> {
        let mut pipe = loop { if let Ok(pipe) = ClientOptions::new().open(name) { break pipe; } sleep(TRY_AGAIN).await; };
        pipe.write_all(message).await.ok()?;
        let mut answer = [9]; pipe.read_exact(&mut answer).await.ok().map(|_| answer[0])
    }
    wait(async {
        let name = unique("bad"); let (taken, take) = collect(Taken::Yes); let window = tokio::spawn(first(&name).await.run(take));
        let good = encode(&[r"C:\a.pdf".into()]).unwrap();
        let mut version = good.clone(); version[0] = 2;
        assert_eq!(send(&name, &version).await, Some(REFUSED));
        // The length is refused before anything is reserved or read.
        assert_eq!(send(&name, &[VERSION.to_le_bytes(), u32::MAX.to_le_bytes()].concat()).await, Some(REFUSED));
        assert_eq!(send(&name, &[&VERSION.to_le_bytes()[..], &4u32.to_le_bytes(), &33u32.to_le_bytes()].concat()).await, Some(REFUSED));
        // Cut off: no answer within the time, and none for a sender that ends in the middle.
        let begun = Instant::now();
        assert_eq!(send(&name, &good[..good.len() - 1]).await, None);
        assert!(begun.elapsed() < ANSWER_WITHIN * 3);
        drop({ let mut pipe = loop { if let Ok(pipe) = ClientOptions::new().open(&name) { break pipe; } sleep(TRY_AGAIN).await; }; pipe.write_all(&good[..5]).await.unwrap(); pipe });
        // A slow sender holds up nobody.
        let slow = loop { if let Ok(pipe) = ClientOptions::new().open(&name) { break pipe; } sleep(TRY_AGAIN).await; };
        assert!(later(&name, &[r"C:\b.pdf"], SOON).await);
        assert_eq!(*taken.lock().unwrap(), [PathBuf::from(r"C:\b.pdf")]);
        drop(slow); window.abort();
    });
}
