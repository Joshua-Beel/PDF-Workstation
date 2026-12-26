use super::*;

fn arguments(texts: &[&str]) -> FileArguments { file_arguments(texts.iter().map(OsString::from)) }

#[test]
fn a_window_that_is_gone_is_told_from_one_that_is_only_asked_to_close() {
    let requests = OpenRequests::default();
    assert!(requests.stop(&[]) && !requests.gone(), "it can still hang");
    requests.close();
    assert!(requests.gone() && !requests.take_over(Vec::new()));
}

#[test]
fn only_whole_pdf_paths_are_files_and_options_are_ignored() {
    let found = arguments(&["", "--flag", "-x", "/S", "/UPDATE", r"C:\a b\Plan.PDF", "C:/a/plan.pdf", r"\\server\share\x.pdf", "//server/share/y.pdf", r"\\?\C:\long.pdf"]);
    assert_eq!(found.files, [r"C:\a b\Plan.PDF", "C:/a/plan.pdf", r"\\server\share\x.pdf", "//server/share/y.pdf", r"\\?\C:\long.pdf"].map(PathBuf::from));
    assert!(found.refused.is_empty());
    let found = arguments(&["plan.pdf", r"folder\plan.pdf", r"\plan.pdf", "C:plan.pdf", r"C:\notes.txt", r"C:\pdf", r"C:\x.pdf ", "https://example.com/a.pdf"]);
    assert!(found.files.is_empty());
    assert_eq!(found.refused, ["plan.pdf", "plan.pdf", "plan.pdf", "plan.pdf", "notes.txt", "pdf", "x.pdf ", "a.pdf"]);
}

#[test]
fn long_paths_are_kept_up_to_the_limit_of_windows() {
    let path = |units: usize| OsString::from(format!(r"C:\{}.pdf", "a".repeat(units - 7)));
    assert_eq!(file_arguments([path(300), path(MAX_PATH_UNITS)]).files.len(), 2);
    let found = file_arguments([path(MAX_PATH_UNITS + 1)]);
    assert!(found.files.is_empty() && found.refused[0].chars().count() == MAX_SHOWN_NAME + 1 && found.refused[0].ends_with('…'));
}

#[test]
fn at_most_32_wait_in_order_without_repeats_and_the_rest_are_named_once() {
    let requests = OpenRequests::default();
    let paths: Vec<String> = (0..70).map(|n| format!(r"C:\{n}.pdf")).collect();
    requests.add(arguments(&[r"C:\0.pdf", r"C:\0.pdf", "bad.txt"]));
    requests.add(arguments(&paths.iter().map(String::as_str).collect::<Vec<_>>()));
    let list = requests.list();
    assert_eq!(list.files.iter().map(|file| file.name.clone()).collect::<Vec<_>>(), (0..32).map(|n| format!("{n}.pdf")).collect::<Vec<_>>());
    assert_eq!((list.refused.len(), list.too_many.len(), list.too_many[0].as_str(), list.unnamed), (1, 32, "32.pdf", 6));
    let again = requests.list();
    assert_eq!((again.files.len(), again.refused.len(), again.too_many.len(), again.unnamed), (32, 0, 0, 0));
    // Only the numbers the page showed are cancelled.
    requests.cancel(&list.files[..31].iter().map(|file| file.id).collect::<Vec<_>>());
    requests.add(arguments(&[r"C:\new.pdf"]));
    assert_eq!(requests.list().files.iter().map(|file| file.name.as_str()).collect::<Vec<_>>(), ["31.pdf", "new.pdf"]);
    assert!(requests.take(list.files[0].id).is_none());
}

#[test]
fn nothing_is_taken_once_the_app_closes_and_no_file_is_forgotten() {
    let requests = OpenRequests::default();
    assert!(requests.take_over(vec![r"C:\a.pdf".into()]));
    // The page did not know of it, so the user was not asked.
    assert!(!requests.stop(&[]));
    assert!(requests.take_over(vec![r"C:\b.pdf".into()]));
    let known = ids(&requests);
    assert!(requests.stop(&known) && !requests.take_over(vec![r"C:\c.pdf".into()]));
    assert_eq!(ids(&requests), known);
    requests.resume();
    assert!(requests.take_over(vec![r"C:\c.pdf".into()]));
}

#[test]
fn a_window_that_hangs_gets_no_files_unless_the_app_is_still_starting() {
    let (requests, soon, late) = (OpenRequests::default(), std::time::Duration::from_secs(1), STARTING);
    assert!(requests.usable(soon, || panic!("not asked while starting")));
    assert!(!requests.usable(late, || true), "a page that never came opens nothing");
    // The page is there.
    requests.list();
    for time in [soon, late] { assert!(requests.usable(time, || true) && !requests.usable(time, || false)); }
}

fn service() -> PdfService { PdfService::start(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium/bin/pdfium.dll")) }
fn wait<T>(future: impl std::future::Future<Output = T>) -> T { tauri::async_runtime::block_on(future) }
fn ids(requests: &OpenRequests) -> Vec<u64> { requests.list().files.iter().map(|file| file.id).collect() }

#[test]
fn a_waiting_file_opens_by_its_number_and_one_that_is_open_is_found_by_any_path() {
    let (service, folder) = (service(), tempfile::tempdir().unwrap());
    let sample = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf");
    // Not a name in Unicode: the file still opens (SM7, tests).
    let odd = <OsString as std::os::windows::ffi::OsStringExt>::from_wide(&[0x70, 0xd800, 0x2e, 0x70, 0x64, 0x66]);
    let (plan, link, copy, odd) = (folder.path().join("Pläne 日本.pdf"), folder.path().join("link.pdf"), folder.path().join("copy.pdf"), folder.path().join(odd));
    for path in [&plan, &copy, &odd] { std::fs::copy(&sample, path).unwrap(); }
    std::fs::hard_link(&plan, &link).unwrap();
    let missing = folder.path().join("missing.pdf");
    let requests = OpenRequests::default();
    requests.add(file_arguments([&plan, &link, &copy, &odd, &missing].map(|path| path.clone().into_os_string())));
    let [plan_id, link_id, copy_id, odd_id, missing_id] = ids(&requests)[..] else { panic!("five wait") };
    assert_eq!(wait(requests.check(&service, plan_id)), Ok(CheckedFile::Ready));
    let Some(OpenedFile::New(OpenResult::Opened { document, .. })) = wait(requests.open(&service, plan_id)).unwrap() else { panic!("opens") };
    assert_eq!(wait(requests.check(&service, link_id)), Ok(CheckedFile::Open { document: document.id }));
    assert_eq!(wait(requests.check(&service, copy_id)), Ok(CheckedFile::Ready));
    assert_eq!(wait(requests.check(&service, odd_id)), Ok(CheckedFile::Ready));
    assert!(matches!(wait(requests.open(&service, odd_id)).unwrap(), Some(OpenedFile::New(OpenResult::Opened { .. }))));
    assert!(!ids(&requests).contains(&odd_id), "an opened file no longer waits");
    // The same path is the same tab, also when another program has put a new file there.
    std::fs::remove_file(&plan).unwrap(); std::fs::copy(&sample, &plan).unwrap();
    requests.add(file_arguments([OsString::from(plan.to_string_lossy().to_uppercase())]));
    let again = *ids(&requests).last().unwrap();
    assert_eq!(wait(requests.check(&service, again)), Ok(CheckedFile::Open { document: document.id }));
    // A bad file is named by its error, leaves the queue and stops nothing.
    assert!(wait(requests.check(&service, missing_id)).unwrap_err().contains("could not be found"));
    assert_eq!(wait(requests.check(&service, missing_id)), Ok(CheckedFile::Gone));
    assert!(wait(requests.open(&service, missing_id)).unwrap().is_none());
    // Cancelled while it waits: neither checked nor opened.
    requests.cancel(&[copy_id]);
    assert_eq!(wait(requests.check(&service, copy_id)), Ok(CheckedFile::Gone));
    assert!(wait(requests.open(&service, copy_id)).unwrap().is_none());
}

/// Both were checked before either was open, or the user was quicker (SM7 O-23).
#[test]
fn a_file_that_was_opened_since_the_check_does_not_open_twice() {
    let (service, folder) = (service(), tempfile::tempdir().unwrap());
    let sample = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf");
    let [plan, link, own] = ["plan.pdf", "link.pdf", "own.pdf"].map(|name| folder.path().join(name));
    for path in [&plan, &own] { std::fs::copy(&sample, path).unwrap(); }
    std::fs::hard_link(&plan, &link).unwrap();
    let requests = OpenRequests::default();
    requests.add(file_arguments([&plan, &link, &own].map(|path| path.clone().into_os_string())));
    let known = ids(&requests);
    for id in &known { assert_eq!(wait(requests.check(&service, *id)), Ok(CheckedFile::Ready)); }
    let Some(OpenedFile::New(OpenResult::Opened { document: first, .. })) = wait(requests.open(&service, known[0])).unwrap() else { panic!("opens") };
    let OpenResult::Opened { document: users, .. } = wait(service.begin_open_from(own, OpenOrigin::UserChosen)).unwrap() else { panic!("opens") };
    for (id, document) in [(known[1], first.id), (known[2], users.id)] {
        let shown = wait(requests.open(&service, id)).unwrap().unwrap();
        assert_eq!(serde_json::to_value(&shown).unwrap(), serde_json::json!({ "state": "open", "document": document }));
    }
    assert!(ids(&requests).is_empty());
}

#[test]
fn a_file_on_a_share_is_looked_for_and_not_refused_as_one_from_the_page() {
    let requests = OpenRequests::default();
    requests.add(arguments(&[r"\\localhost\no-such-share\a.pdf"]));
    let error = wait(requests.check(&service(), ids(&requests)[0])).unwrap_err();
    assert!(error.contains("could not be found or read"), "{error}");
}

/// The page gives numbers only. Nothing it can call takes a path and treats it as one from Windows (SM7 O-15).
#[test]
fn the_page_cannot_add_a_file_or_use_the_origin_of_windows() {
    let commands = include_str!("open_requests.rs").split("#[tauri::command]").skip(1).map(|text| text.lines().find(|line| line.contains("fn ")).unwrap()).collect::<Vec<_>>();
    assert_eq!(commands.len(), 6);
    for command in commands { assert!(!command.contains("String,") && !command.contains("path") && !command.contains("PathBuf"), "{command}"); }
    assert!(!include_str!("main.rs").contains("OpenOrigin::Windows"));
}
