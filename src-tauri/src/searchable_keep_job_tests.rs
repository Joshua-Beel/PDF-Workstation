use std::sync::atomic::{AtomicUsize, Ordering};

use lopdf::{dictionary, Object, Permissions};

use super::*;
use crate::ocr_preprocess::Skew;
use crate::ocr_process::OcrCancellation;
use crate::searchable_layer::tests::{bytes_of, document_of};

const ENGINE: &str = "test engine 1";
const INK: &str = "0 g 104 676 8 12 re f 118 676 8 12 re f 132 676 8 12 re f 146 676 8 12 re f";
/// One word at (100, 100) of a 612 x 792 page, in the pixels of its 150 DPI picture.
const WORD_ROW: &str = "5\t1\t1\t1\t1\t1\t209\t209\t160\t40\t95\tQopal";

/// Reads `Qopal` on every page, or fails on all of them.
struct Reads { fails: bool, calls: AtomicUsize, failing: std::ops::Range<usize> }

impl Reads {
    fn new() -> Self { Self { fails: false, calls: AtomicUsize::new(0), failing: 0..0 } }
}

impl PageRecognizer for Reads {
    fn recognize_tsv(&self, p6: &[u8], _: &OcrCancellation) -> Result<(String, Skew), PageError> {
        let call = self.calls.fetch_add(1, Ordering::AcqRel);
        if self.fails || self.failing.contains(&call) { return Err(PageError::Page(crate::searchable_pdf_stream::PageIssue::EngineStopped, "stopped".into())); }
        let mut parts = p6.split(|byte| byte.is_ascii_whitespace()).skip(1).map(|part| std::str::from_utf8(part).unwrap());
        let (width, height) = (parts.next().unwrap(), parts.next().unwrap());
        let rows = [
            "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext".to_owned(),
            format!("1\t1\t0\t0\t0\t0\t0\t0\t{width}\t{height}\t-1\t"),
            "2\t1\t1\t0\t0\t0\t209\t209\t160\t40\t-1\t".into(),
            "3\t1\t1\t1\t0\t0\t209\t209\t160\t40\t-1\t".into(),
            "4\t1\t1\t1\t1\t0\t209\t209\t160\t40\t-1\t".into(),
            WORD_ROW.into(),
        ];
        Ok((rows.join("\n") + "\n", Skew::NONE))
    }
}

fn service() -> PdfService { PdfService::start(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium/bin/pdfium.dll")) }

fn scan(pages: usize) -> Vec<u8> { bytes_of(document_of(&vec![(INK, vec![]); pages])) }

struct Fixture { folder: tempfile::TempDir, service: PdfService, id: u64, revision: u64 }

impl Fixture {
    fn new(source: &[u8]) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("scan.pdf");
        std::fs::write(&path, source).unwrap();
        let service = service();
        let opened = tauri::async_runtime::block_on(service.open(path)).unwrap();
        let request = opened.ocr_request(0);
        Self { folder, service, id: request.document_id, revision: request.revision }
    }
    fn root(&self) -> PathBuf { self.folder.path().join("data").join(ROOT_NAME) }
    fn destination(&self) -> PathBuf { self.folder.path().join("copy.pdf") }
    fn start(&self) -> Job { start(&self.service, &self.root(), self.id, self.revision, &self.destination(), ENGINE).unwrap() }
    fn run(&self, job: Job, recognizer: &Reads, control: &JobControl, at: &dyn Fn(Stage, &mut Vec<u8>)) -> Ended {
        run(job, &Run { service: &self.service, recognizer, control, workers: 2, progress: &|_| {}, at })
    }
    fn folders(&self) -> usize { job_folders(&self.root()).len() }
    fn text(&self, page: u16) -> String {
        let opened = tauri::async_runtime::block_on(self.service.open(self.destination())).unwrap();
        let request = opened.ocr_request(0);
        let text = tauri::async_runtime::block_on(self.service.text(request.document_id, page, request.revision)).unwrap();
        tauri::async_runtime::block_on(self.service.close(request.document_id)).unwrap();
        text
    }
}

fn nothing(_: Stage, _: &mut Vec<u8>) {}

#[test]
fn a_job_saves_a_checked_copy_and_leaves_no_folder() {
    let fixture = Fixture::new(&scan(3));
    let job = fixture.start();
    let base = job.base.to_vec();
    // Nothing in the folder reads as the document.
    let kept = std::fs::read(job.folder.join(BASE)).unwrap();
    assert!(kept.len() > base.len() && !kept.windows(5).any(|bytes| bytes == b"%PDF-") && !kept.windows(INK.len()).any(|bytes| bytes == INK.as_bytes()));
    // The base cannot be changed while the job holds it.
    assert!(OpenOptions::new().write(true).open(job.folder.join(BASE)).is_err());
    let ended = fixture.run(job, &Reads::new(), &JobControl::default(), &nothing);
    let Ended::Saved { pages } = ended else { panic!("{ended:?}") };
    assert_eq!(pages.iter().map(|page| page.added).collect::<Vec<_>>(), [1, 1, 1], "{pages:?}");
    let saved = std::fs::read(fixture.destination()).unwrap();
    assert!(saved.len() > base.len() && saved.starts_with(&base));
    assert!(fixture.text(2).contains("Qopal"));
    assert_eq!(fixture.folders(), 0);
}

/// Run in a child process that ends itself at the `SM4_KEEP_STOP`th stage it reaches.
const KILL_ROOT: &str = "SM4_KEEP_ROOT";
const KILL_AT: &str = "SM4_KEEP_STOP";
const KILL_NAME: &str = "searchable_keep_job::tests::a_job_killed_again_and_again_gives_the_same_bytes";
const KILLED: i32 = 77;

#[test]
fn a_job_killed_again_and_again_gives_the_same_bytes() {
    if let Some(root) = std::env::var_os(KILL_ROOT) {
        let root = PathBuf::from(root);
        let (service, stop) = (service(), std::env::var(KILL_AT).unwrap().parse::<usize>().unwrap());
        let id = list(&root)[0].id.clone();
        let reached = AtomicUsize::new(0);
        let job = resume(&root, &id, ENGINE, None).unwrap();
        let ended = run(job, &Run { service: &service, recognizer: &Reads::new(), control: &JobControl::default(), workers: 2, progress: &|_| {}, at: &|_, _| {
            if reached.fetch_add(1, Ordering::AcqRel) + 1 == stop { std::process::exit(KILLED); }
        } });
        assert!(matches!(ended, Ended::Saved { .. }), "{ended:?}");
        return;
    }
    let fixture = Fixture::new(&scan(6));
    let ended = fixture.run(fixture.start(), &Reads::new(), &JobControl::default(), &nothing);
    assert!(matches!(ended, Ended::Saved { .. }), "{ended:?}");
    let whole = std::fs::read(fixture.destination()).unwrap();
    std::fs::remove_file(fixture.destination()).unwrap();

    let job = fixture.start();
    let folder = job.folder.clone();
    assert!(list(&fixture.root()).is_empty(), "a running job is not listed");
    drop(job);
    let mut kills = 0;
    // Stops after one page, between pages, at the written copy, while comparing and just before the name.
    for stop in [1, 3, 2, 3, 5, 9, 2, 100].into_iter() {
        let listed = list(&fixture.root());
        assert_eq!((listed.len(), listed[0].source_name.as_deref()), (1, Some("scan.pdf")));
        let status = crate::child_job::test_output(std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", KILL_NAME, "--nocapture", "--test-threads=1"]).env(KILL_ROOT, fixture.root()).env(KILL_AT, stop.to_string())).unwrap();
        if status.status.success() { break; }
        assert_eq!(status.status.code(), Some(KILLED), "{}", String::from_utf8_lossy(&status.stdout));
        kills += 1;
        // A line cut short by the kill is cut off.
        let mut journal = OpenOptions::new().append(true).open(folder.join(JOURNAL)).unwrap();
        journal.write_all(b"half a li").unwrap();
    }
    assert!(kills >= 4, "{kills}");
    assert!(std::fs::read(fixture.destination()).unwrap() == whole, "not the same bytes");
    assert_eq!(fixture.folders(), 0);
}

#[test]
fn a_page_that_looks_different_with_its_text_gets_none() {
    let fixture = Fixture::new(&scan(3));
    let comparisons = AtomicUsize::new(0);
    let ended = fixture.run(fixture.start(), &Reads::new(), &JobControl::default(), &|stage, pixels| {
        // Only the first round: rewritten without the page's text, it must look as the document does.
        if stage == Stage::Compare(1) && comparisons.fetch_add(1, Ordering::AcqRel) < 2 { pixels[0] ^= 1; }
    });
    let Ended::Saved { pages } = ended else { panic!("{ended:?}") };
    assert_eq!((pages[0].added, pages[1].added, pages[1].alone, pages[2].added), (1, 0, Some(Alone::Changed), 1), "{pages:?}");
    assert!(fixture.text(0).contains("Qopal") && !fixture.text(1).contains("Qopal"));
    // Every check ran again on the rewritten copy, where the page was compared as an untouched one.
    assert_eq!(comparisons.load(Ordering::Acquire), 4);
}

#[test]
fn nothing_is_saved_when_no_page_keeps_text_or_an_untouched_page_differs() {
    let fixture = Fixture::new(&scan(2));
    let spoil_all = |stage: Stage, pixels: &mut Vec<u8>| if matches!(stage, Stage::Compare(_)) { pixels[0] ^= 1; };
    let ended = fixture.run(fixture.start(), &Reads::new(), &JobControl::default(), &spoil_all);
    let Ended::Failed { reason, pages } = ended else { panic!("{ended:?}") };
    assert_eq!(reason, NO_TEXT);
    assert!(pages.iter().all(|page| page.alone == Some(Alone::Changed)), "{pages:?}");
    assert!(!fixture.destination().exists());
    assert_eq!(fixture.folders(), 0);

    // Page 2 loses its text to the first difference; untouched, a difference on it is not forgiven.
    let second = AtomicUsize::new(0);
    let ended = fixture.run(fixture.start(), &Reads::new(), &JobControl::default(), &|stage, pixels| {
        if stage == Stage::Compare(1) && second.fetch_add(1, Ordering::AcqRel) != 1 { pixels[0] ^= 1; }
    });
    let Ended::Failed { reason, .. } = ended else { panic!("{ended:?}") };
    assert_eq!(reason, crate::searchable_append_check::NOT_EXPECTED);
    assert_eq!(fixture.folders(), 0);
}

#[test]
fn pause_keeps_the_job_and_cancel_removes_it_at_every_stage() {
    let fixture = Fixture::new(&scan(2));
    for stage in [Stage::Read(0), Stage::Written, Stage::Checked, Stage::Compare(0), Stage::Publish] {
        for cancel in [false, true] {
            let control = JobControl::default();
            let ended = fixture.run(fixture.start(), &Reads::new(), &control, &|reached, _| {
                if reached == stage { if cancel { control.cancel() } else { control.pause() } }
            });
            assert!(!fixture.destination().exists(), "{stage:?} {cancel}");
            if cancel {
                assert!(matches!(ended, Ended::Cancelled(None)), "{stage:?}: {ended:?}");
                assert_eq!(fixture.folders(), 0);
            } else {
                assert!(matches!(ended, Ended::Paused(_)), "{stage:?}: {ended:?}");
                let id = list(&fixture.root())[0].id.clone();
                assert!(!fixture.root().join(&id).join(OUTPUT).exists(), "a paused job keeps no output");
                for kept in std::fs::read_dir(fixture.root().join(&id)).unwrap() {
                    let kept = std::fs::read(kept.unwrap().path()).unwrap();
                    assert!(!kept.windows(5).any(|bytes| bytes == b"Qopal" || bytes == b"%PDF-"), "the words and the document are not readable");
                }
                discard(&fixture.root(), &id).unwrap();
                assert_eq!(fixture.folders(), 0);
            }
        }
    }
}

#[test]
fn an_existing_file_is_never_replaced() {
    let fixture = Fixture::new(&scan(1));
    let destination = fixture.destination();
    // It appears while the job runs.
    let ended = fixture.run(fixture.start(), &Reads::new(), &JobControl::default(), &|stage, _| if stage == Stage::Publish { std::fs::write(&destination, b"mine").unwrap(); });
    assert!(matches!(&ended, Ended::Paused(reason) if reason == EXISTS), "{ended:?}");
    assert_eq!(std::fs::read(&destination).unwrap(), b"mine");
    let id = list(&fixture.root())[0].id.clone();
    assert!(resume(&fixture.root(), &id, ENGINE, Some(destination.as_path())).err().unwrap() == EXISTS);
    let other = fixture.folder.path().join("other.pdf");
    let job = resume(&fixture.root(), &id, ENGINE, Some(other.as_path())).unwrap();
    assert!(matches!(fixture.run(job, &Reads::new(), &JobControl::default(), &nothing), Ended::Saved { .. }));
    assert!(other.exists());
}

#[test]
fn the_copy_for_another_drive_is_named_only_after_it_reads_back() {
    let fixture = Fixture::new(&scan(1));
    let part = fixture.folder.path().join("copy.part");
    std::fs::write(&part, b"checked bytes").unwrap();
    let sealed = crate::searchable_append::seal(&part).unwrap();
    // While sealed, the file can be neither replaced nor moved.
    assert!(std::fs::rename(&part, fixture.folder.path().join("moved")).is_err());
    assert!(OpenOptions::new().write(true).open(&part).is_err());
    let control = JobControl::default();
    let reads = Reads::new();
    let run = Run { service: &fixture.service, recognizer: &reads, control: &control, workers: 1, progress: &|_| {}, at: &nothing };
    let destination = fixture.destination();
    assert!(copy_then_name(&run, fixture.folder.path(), &sealed, &destination).is_ok());
    assert_eq!(std::fs::read(&destination).unwrap(), b"checked bytes");
    assert!(copy_then_name(&run, fixture.folder.path(), &sealed, &destination).is_err());
    let temporaries = std::fs::read_dir(fixture.folder.path()).unwrap().flatten().filter(|entry| entry.file_name().to_string_lossy().starts_with(".tmp")).count();
    assert_eq!(temporaries, 0);
}

#[test]
fn clean_up_takes_only_what_no_running_or_recent_job_needs() {
    let fixture = Fixture::new(&scan(1));
    let root = fixture.root();
    let running = fixture.start();
    let paused = fixture.start();
    let paused_folder = paused.folder.clone();
    let paused_id = paused.id.clone();
    drop(paused);
    // A job cut short before its manifest goes at once.
    let unfinished = root.join("0123456789abcdef01234567");
    std::fs::create_dir(&unfinished).unwrap();
    std::fs::write(unfinished.join(BASE), b"document").unwrap();
    sweep(&root);
    assert!(!unfinished.exists() && running.folder.exists() && paused_folder.exists());
    assert!(discard(&root, &running.id).is_err());
    assert!(resume(&root, &running.id, ENGINE, None).is_err());
    // Gone since it was listed, as when another window finished it.
    assert_eq!(resume(&root, "0123456789abcdef01234567", ENGINE, None).err().unwrap(), GONE);

    assert!(resume(&root, &paused_id, "another engine", None).err().unwrap().contains("another OCR engine"));
    let base = std::fs::read(paused_folder.join(BASE)).unwrap();
    let mut changed = base.clone();
    let at = changed.len() - 9;
    changed[at] ^= 1;
    std::fs::write(paused_folder.join(BASE), &changed).unwrap();
    assert_eq!(resume(&root, &paused_id, ENGINE, None).err().unwrap(), DAMAGED);
    std::fs::write(paused_folder.join(BASE), &base).unwrap();
    drop(resume(&root, &paused_id, ENGINE, None).unwrap());

    let age = |folder: &Path, by: Duration| for name in [BASE, MANIFEST] {
        OpenOptions::new().write(true).open(folder.join(name)).unwrap().set_modified(SystemTime::now() - by).unwrap();
    };
    age(&paused_folder, KEPT_FOR - Duration::from_secs(3600));
    sweep(&root);
    assert!(paused_folder.exists());
    std::fs::write(paused_folder.join(MANIFEST), br#"{"format":2}"#).unwrap();
    let listed = list(&root);
    assert_eq!((listed.len(), listed[0].source_name.clone()), (1, None), "a job of another version can only be discarded");
    age(&paused_folder, KEPT_FOR + Duration::from_secs(3600));
    sweep(&root);
    assert!(!paused_folder.exists());
}

#[test]
fn a_refused_document_gets_no_job_folder() {
    let fixture = Fixture::new(&scan(1));
    let refused = |fixture: &Fixture, revision: u64, destination: PathBuf| {
        let reason = start(&fixture.service, &fixture.root(), fixture.id, revision, &destination, ENGINE).err().unwrap();
        assert!(!fixture.root().exists(), "{reason}");
        reason
    };
    assert!(refused(&fixture, fixture.revision + 1, fixture.destination()).contains("changed"));
    assert_eq!(refused(&fixture, fixture.revision, fixture.folder.path().join("scan.pdf")), EXISTS);
    assert!(refused(&fixture, fixture.revision, fixture.folder.path().join("copy.txt")).contains(".pdf"));
    std::fs::create_dir(fixture.folder.path().join("data")).unwrap();
    assert!(refused(&fixture, fixture.revision, fixture.folder.path().join("data").join("copy.pdf")).contains("data folder"));

    let mut certified = document_of(&[(INK, vec![])]);
    certified.catalog_mut().unwrap().set("Perms", Object::Dictionary(dictionary! {}));
    let certified = Fixture::new(&bytes_of(certified));
    assert!(refused(&certified, certified.revision, certified.destination()).contains("Signed"));
    for permissions in [Permissions::PRINTABLE, Permissions::all()] {
        let restricted = Fixture::new(&crate::searchable_append::tests::restricted(permissions));
        assert_eq!(refused(&restricted, restricted.revision, restricted.destination()), crate::searchable_append::PROTECTED);
    }
    for (source, name) in crate::faithful_load::tests::view_only_files() {
        let view_only = Fixture::new(&source);
        let reason = refused(&view_only, view_only.revision, view_only.destination());
        assert!(!reason.is_empty(), "{name}");
    }
}

#[test]
fn a_copy_that_would_not_open_is_not_named_and_low_memory_only_pauses() {
    assert!(opens_again(&scan(1)).is_ok());
    assert!(matches!(opens_again(b"%PDF-1.7 no more"), Err(Stop::Refuse(_))));
    // A file over a limit of opening: more object headers than one file may hold.
    let mut many = scan(1);
    many.extend("\n1 0 obj".repeat(crate::load_budget::MAX_LOAD_OBJECTS + 1).into_bytes());
    assert!(matches!(opens_again(&many), Err(Stop::Refuse(reason)) if reason.contains("objects")));
    assert!(matches!(pause_or_refuse(format!("{LOW_MEMORY} to read this PDF.")), Stop::Pause(_)));
    assert!(matches!(pause_or_refuse(NO_TEXT.into()), Stop::Refuse(_)));
}

/// A job folder would hold what the owner password opened, so an unlocked document gets none.
#[test]
fn an_owner_unlocked_document_gets_no_job_folder() {
    let fixture = Fixture::new(&crate::searchable_append::tests::restricted(Permissions::all()));
    tauri::async_runtime::block_on(fixture.service.owner_unlock(fixture.id, fixture.revision, "owner".into())).unwrap();
    let reason = start(&fixture.service, &fixture.root(), fixture.id, fixture.revision, &fixture.destination(), ENGINE).err().unwrap();
    assert!(reason.starts_with("Save an unlocked copy first"), "{reason}");
    assert!(!fixture.root().exists());
}

/// An attachment that was not decrypted would be copied scrambled. Such a document gets no job folder: it is
/// refused as protected, and after an unlock by the unlock rule, which comes before the attachment rule.
#[test]
fn a_document_with_a_scrambled_attachment_gets_no_job_folder() {
    let mut document = document_of(&[(INK, vec![])]);
    let stream = document.add_object(lopdf::Stream::new(dictionary! { "Type" => "EmbeddedFile", "Params" => dictionary! { "Size" => 5 } }, b"plain".to_vec()).with_compression(false));
    let spec = dictionary! { "Type" => "Filespec", "F" => Object::string_literal("inside.txt"), "EF" => dictionary! { "F" => stream } };
    document.catalog_mut().unwrap().set("Names", dictionary! { "EmbeddedFiles" => dictionary! { "Names" => vec![Object::string_literal("inside.txt"), spec.into()] } });
    document.trailer.set("ID", vec![Object::string_literal("sm4-attachment"), Object::string_literal("sm4-attachment")]);
    let filter: std::sync::Arc<dyn lopdf::encryption::crypt_filters::CryptFilter> = std::sync::Arc::new(lopdf::encryption::crypt_filters::Aes128CryptFilter);
    let state = lopdf::EncryptionState::try_from(lopdf::EncryptionVersion::V4 { document: &document, encrypt_metadata: true, crypt_filters: std::collections::BTreeMap::from([(b"StdCF".to_vec(), filter)]), stream_filter: b"StdCF".to_vec(), string_filter: b"StdCF".to_vec(), owner_password: "owner", user_password: "", permissions: Permissions::all() }).unwrap();
    document.encrypt(&state).unwrap();
    document.get_object_mut(stream).unwrap().as_stream_mut().unwrap().set_content(vec![0xA5; 40]);
    let fixture = Fixture::new(&bytes_of(document));
    let refused = || {
        let reason = start(&fixture.service, &fixture.root(), fixture.id, fixture.revision, &fixture.destination(), ENGINE).err().unwrap();
        assert!(!fixture.root().exists(), "{reason}");
        reason
    };
    assert_eq!(refused(), crate::searchable_append::PROTECTED);
    tauri::async_runtime::block_on(fixture.service.owner_unlock(fixture.id, fixture.revision, "owner".into())).unwrap();
    assert!(refused().starts_with("Save an unlocked copy first"));
    // The attachment really is one the app will not copy.
    let copy = tauri::async_runtime::block_on(fixture.service.save_at(fixture.id, fixture.revision, None, fixture.folder.path().join("saved.pdf")));
    assert!(copy.err().unwrap().contains("could not confirm"));
}

#[test]
fn a_base_of_several_pieces_is_read_back() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join(BASE);
    let base: Vec<u8> = (0..BASE_PIECE + 5).map(|at| at as u8).collect();
    write_base(&path, &base, "one").unwrap();
    let read = |job, length| read_base(&mut File::open(&path).unwrap(), job, length).unwrap();
    assert!(read("one", base.len() as u64).unwrap() == base);
    assert!(read("two", base.len() as u64).is_none() && read("one", base.len() as u64 - 1).is_none());
}

/// A crash while the copy goes to another drive leaves a temporary file beside it and the note of its name.
#[test]
fn a_temporary_file_left_by_a_crash_goes_at_the_next_start_and_at_resume() {
    let fixture = Fixture::new(&scan(1));
    let root = fixture.root();
    let job = fixture.start();
    let (id, folder) = (job.id.clone(), job.folder.clone());
    drop(job);
    let temporary = fixture.folder.path().join(".tmpA1b2C3");
    let leave = || {
        std::fs::write(&temporary, b"a whole copy").unwrap();
        std::fs::write(folder.join(OUTPUT), b"a whole copy").unwrap();
        left_copies::mark_for_test(&folder, &temporary);
    };
    leave();
    sweep(&root);
    assert!(folder.exists() && !temporary.exists() && !folder.join(OUTPUT).exists() && !folder.join(PUBLISH_TEMP_MARKER).exists());
    leave();
    let job = resume(&root, &id, ENGINE, None).unwrap();
    assert!(!temporary.exists() && !folder.join(OUTPUT).exists());
    assert!(matches!(fixture.run(job, &Reads::new(), &JobControl::default(), &nothing), Ended::Saved { .. }));
}

/// The drive of the chosen file is away when a cut-off save is discarded, or when its job is run again.
#[test]
fn a_temporary_file_whose_drive_is_away_is_told_and_stands_in_the_way_of_nothing() {
    use crate::left_copies::{mark_for_test, set_test_drive, TestDrive};
    let fixture = Fixture::new(&scan(1));
    let root = fixture.root();
    let jobs = crate::large_ocr_commands::LargeOcrJobs::new(fixture.service.clone(), fixture.folder.path().join("no-engine"), fixture.folder.path().join("data").join("ocr-jobs")).telling_of(root.clone());
    let copy = fixture.folder.path().join(".tmpA1b2C3");
    let only_the_list = |folder: &Path| {
        let names: Vec<_> = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(names, [left_copies::LEFT_COPIES_FILE], "nothing of the document stays");
        assert!(list(&root).is_empty());
    };
    for saved in [false, true] {
        let job = fixture.start();
        let (id, folder) = (job.id.clone(), job.folder.clone());
        drop(job);
        std::fs::write(&copy, b"a whole copy").unwrap();
        mark_for_test(&folder, &copy);
        set_test_drive(fixture.folder.path(), Some(TestDrive::Away));
        sweep(&root);
        assert_eq!(list(&root).len(), 1, "a kept job stays");
        if saved {
            let job = resume(&root, &id, ENGINE, None).unwrap();
            assert!(matches!(fixture.run(job, &Reads::new(), &JobControl::default(), &nothing), Ended::Saved { .. }));
        } else {
            discard(&root, &id).unwrap();
        }
        only_the_list(&folder);
        sweep(&root);
        only_the_list(&folder);
        let told = jobs.status().leftover.expect("told");
        assert!(told.message.starts_with(&format!("A temporary copy may still be at {}.", copy.display())) && told.folders == [id.clone()], "{}", told.message);
        if saved { jobs.close_leftover(&[id], true).unwrap(); }
        set_test_drive(fixture.folder.path(), None);
        sweep(&root);
        assert!(jobs.status().leftover.is_none() && !folder.exists());
        assert_eq!(copy.exists(), saved, "a forgotten copy stays");
    }
    // An earlier version left a folder with only the note, and no drive in it.
    let folder = root.join("ab".repeat(12));
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join(PUBLISH_TEMP_MARKER), copy.as_os_str().as_encoded_bytes()).unwrap();
    sweep(&root);
    only_the_list(&folder);
    assert!(copy.exists() && jobs.status().leftover.is_some_and(|told| told.message.contains("cannot tell which drive")));
}

/// Another drive has the letter of the one that holds the copy.
#[test]
fn a_file_on_another_drive_is_never_taken_for_the_temporary_file() {
    let fixture = Fixture::new(&scan(1));
    let job = fixture.start();
    let folder = job.folder.clone();
    drop(job);
    let copy = fixture.folder.path().join(".tmpA1b2C3");
    std::fs::write(&copy, b"another drive's file").unwrap();
    left_copies::mark_for_test(&folder, &copy);
    let volume = folder.join(left_copies::PUBLISH_TEMP_VOLUME);
    let noted: u32 = std::fs::read_to_string(&volume).unwrap().parse().unwrap();
    std::fs::write(&volume, (noted ^ 1).to_string()).unwrap();
    discard(&fixture.root(), &folder.file_name().unwrap().to_string_lossy()).unwrap();
    assert!(copy.exists() && left_copies::has_list(&folder) && !folder.join(BASE).exists());
}

#[test]
fn a_broken_engine_pauses_the_job_and_its_failures_are_tried_again() {
    let failing = || Reads { fails: true, ..Reads::new() };
    let fixture = Fixture::new(&scan(8));
    let recognizer = failing();
    let ended = fixture.run(fixture.start(), &recognizer, &JobControl::default(), &nothing);
    assert!(matches!(&ended, Ended::Paused(reason) if reason == ENGINE_FAILING), "{ended:?}");
    // Five pages, two tries each, and the page read beside the fifth.
    assert_eq!(recognizer.calls.load(Ordering::Acquire), 12);
    let id = list(&fixture.root())[0].id.clone();
    let job = resume(&fixture.root(), &id, ENGINE, None).unwrap();
    let ended = fixture.run(job, &Reads::new(), &JobControl::default(), &nothing);
    let Ended::Saved { pages } = ended else { panic!("{ended:?}") };
    assert!(pages.iter().all(|page| page.added == 1), "{pages:?}");
    std::fs::remove_file(fixture.destination()).unwrap();

    // Fewer pages than five, none recognised: the job is still kept.
    let fixture = Fixture::new(&scan(2));
    let ended = fixture.run(fixture.start(), &failing(), &JobControl::default(), &nothing);
    assert!(matches!(&ended, Ended::Paused(reason) if reason == ENGINE_FAILING), "{ended:?}");
    assert_eq!(fixture.folders(), 1);

    // One bad page among good ones is reported and the copy saved.
    let fixture = Fixture::new(&scan(3));
    let one = Reads { failing: 0..2, ..Reads::new() };
    let ended = run(fixture.start(), &Run { service: &fixture.service, recognizer: &one, control: &JobControl::default(), workers: 1, progress: &|_| {}, at: &nothing });
    let Ended::Saved { pages } = ended else { panic!("{ended:?}") };
    assert_eq!((pages[0].alone, pages[1].added, pages[2].added), (Some(Alone::Recognition), 1, 1), "{pages:?}");
}

#[test]
fn pages_that_can_never_be_read_are_left_without_text_and_named() {
    let one_worker = |fixture: &Fixture, job: Job, reads: &Reads| run(job, &Run { service: &fixture.service, recognizer: reads, control: &JobControl::default(), workers: 1, progress: &|_| {}, at: &nothing });
    let resumed = |fixture: &Fixture| resume(&fixture.root(), &list(&fixture.root())[0].id, ENGINE, None).unwrap();
    // Pages 3 to 7 of 7 fail every time: five in a row, at the end of the document.
    let fixture = Fixture::new(&scan(7));
    let ended = one_worker(&fixture, fixture.start(), &Reads { failing: 2..12, ..Reads::new() });
    assert!(matches!(&ended, Ended::Paused(reason) if reason == ENGINE_FAILING), "{ended:?}");
    // The engine stops working altogether: nothing is left out on its word.
    let ended = one_worker(&fixture, resumed(&fixture), &Reads { fails: true, ..Reads::new() });
    assert!(matches!(&ended, Ended::Paused(reason) if reason == ENGINE_FAILING), "{ended:?}");
    // The five fail again, and a page read before is read again, so the copy is saved without their text.
    let ended = one_worker(&fixture, resumed(&fixture), &Reads { failing: 0..10, ..Reads::new() });
    let Ended::Saved { pages } = ended else { panic!("{ended:?}") };
    assert_eq!(pages.iter().map(|page| (page.added, page.alone)).collect::<Vec<_>>(), [[(1, None); 2].as_slice(), [(0, Some(Alone::Recognition)); 5].as_slice()].concat());

    // A document of which no page can ever be read ends, instead of pausing for good.
    let fixture = Fixture::new(&scan(1));
    let failing = || Reads { fails: true, ..Reads::new() };
    assert!(matches!(one_worker(&fixture, fixture.start(), &failing()), Ended::Paused(_)));
    let ended = one_worker(&fixture, resumed(&fixture), &failing());
    assert!(matches!(&ended, Ended::Failed { reason, .. } if reason == NOTHING_RECOGNISED), "{ended:?}");
    assert_eq!(fixture.folders(), 0);
}

#[test]
fn the_job_checks_the_text_of_pages_given_text_and_of_pages_left_alone() {
    let fixture = Fixture::new(&scan(2));
    let reads = AtomicUsize::new(0);
    let ended = fixture.run(fixture.start(), &Reads::new(), &JobControl::default(), &|stage, spoil| {
        if stage == Stage::Characters(1) && reads.fetch_add(1, Ordering::AcqRel) == 0 { spoil.push(1); }
    });
    let Ended::Saved { pages } = ended else { panic!("{ended:?}") };
    assert_eq!((pages[0].added, pages[1].added, pages[1].alone), (1, 0, Some(Alone::Changed)), "{pages:?}");
    std::fs::remove_file(fixture.destination()).unwrap();

    // The same page again, now left alone: a difference in what it reads refuses the copy.
    let ended = fixture.run(fixture.start(), &Reads::new(), &JobControl::default(), &|stage, spoil| if stage == Stage::Characters(1) { spoil.push(1); });
    assert!(matches!(&ended, Ended::Failed { reason, .. } if reason == crate::searchable_append_check::NOT_EXPECTED), "{ended:?}");
    assert!(!fixture.destination().exists());
}

#[test]
fn a_copy_that_reads_back_differently_gets_no_name() {
    let fixture = Fixture::new(&scan(1));
    let ended = fixture.run(fixture.start(), &Reads::new(), &JobControl::default(), &|stage, back| if stage == Stage::Copied { back[0] ^= 1; });
    assert!(matches!(&ended, Ended::Paused(reason) if reason == NOT_SAVED), "{ended:?}");
    let left: Vec<_> = std::fs::read_dir(fixture.folder.path()).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).filter(|name| name.starts_with(".tmp") || name == "copy.pdf").collect();
    assert!(left.is_empty(), "{left:?}");
}

/// The saved copy can be read by whoever may read files of the chosen folder.
#[test]
fn the_copy_takes_the_permissions_of_its_folder() {
    let fixture = Fixture::new(&scan(1));
    let shared = fixture.folder.path().join("shared");
    std::fs::create_dir(&shared).unwrap();
    let icacls = |arguments: &[&std::ffi::OsStr]| {
        let output = crate::child_job::test_output(std::process::Command::new("icacls").args(arguments)).unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    // Everyone, by its fixed identifier.
    icacls(&[shared.as_os_str(), "/grant".as_ref(), "*S-1-1-0:(OI)(CI)R".as_ref()]);
    let destination = shared.join("copy.pdf");
    let job = start(&fixture.service, &fixture.root(), fixture.id, fixture.revision, &destination, ENGINE).unwrap();
    assert!(matches!(fixture.run(job, &Reads::new(), &JobControl::default(), &nothing), Ended::Saved { .. }));
    let found = icacls(&[destination.as_os_str(), "/findsid".as_ref(), "*S-1-1-0".as_ref()]);
    assert!(found.contains("copy.pdf"), "{found}");
}

/// D3: a helper process that dies is the engine's failure, never a page's.
#[test]
fn a_helper_that_dies_is_tried_again_and_never_recorded_against_a_page() {
    const CHILD: &str = "SM4_KEEP_HELPER_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = crate::child_job::test_output(std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "searchable_keep_job::tests::a_helper_that_dies_is_tried_again_and_never_recorded_against_a_page", "--nocapture", "--test-threads=1"])
            .env(CHILD, "1").env(crate::pdf_helper::HELPER_SETTING_VARIABLE, "1")).unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && stdout.contains("keep-helper-ok"), "child failed:\n{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
        return;
    }
    // Once while pages are read: the page is read after all.
    let fixture = Fixture::new(&scan(4));
    assert_eq!(fixture.service.test_engine_blocking(false), "helper");
    let kills = AtomicUsize::new(0);
    let ended = fixture.run(fixture.start(), &Reads::new(), &JobControl::default(), &|stage, _| if stage == Stage::Read(1) && kills.fetch_add(1, Ordering::AcqRel) == 0 { assert_eq!(fixture.service.test_engine_blocking(true), "true"); });
    let Ended::Saved { pages } = ended else { panic!("{ended:?}") };
    assert!(pages.iter().all(|page| page.added == 1), "{pages:?}");
    std::fs::remove_file(fixture.destination()).unwrap();

    // While the copy is compared: the job pauses, is not refused, and finishes when continued.
    let ended = fixture.run(fixture.start(), &Reads::new(), &JobControl::default(), &|stage, _| if stage == Stage::Compare(1) { fixture.service.test_engine_blocking(true); });
    assert!(matches!(&ended, Ended::Paused(reason) if reason == ENGINE_SET_ASIDE), "{ended:?}");
    let job = resume(&fixture.root(), &list(&fixture.root())[0].id, ENGINE, None).unwrap();
    let ended = fixture.run(job, &Reads::new(), &JobControl::default(), &nothing);
    assert!(matches!(&ended, Ended::Saved { pages } if pages.iter().all(|page| page.added == 1)), "{ended:?}");
    println!("keep-helper-ok");
}

#[test]
fn words_read_under_other_rules_are_read_again() {
    let fixture = Fixture::new(&scan(2));
    let control = JobControl::default();
    let ended = fixture.run(fixture.start(), &Reads::new(), &control, &|stage, _| if stage == Stage::Written { control.pause() });
    assert!(matches!(ended, Ended::Paused(_)), "{ended:?}");
    let id = list(&fixture.root())[0].id.clone();
    let folder = fixture.root().join(&id);
    let mut manifest = read_manifest(&folder).unwrap().unwrap();
    manifest.rules = 0;
    write_manifest(&folder, &manifest).unwrap();
    let job = resume(&fixture.root(), &id, ENGINE, None).unwrap();
    let reads = Reads::new();
    assert!(matches!(fixture.run(job, &reads, &JobControl::default(), &nothing), Ended::Saved { .. }));
    assert_eq!(reads.calls.load(Ordering::Acquire), 2);
}

/// D7: stopped after the copy got its name and before the job was cleared.
#[test]
fn a_job_whose_copy_is_already_there_finishes() {
    let fixture = Fixture::new(&scan(2));
    let control = JobControl::default();
    let copy = std::cell::RefCell::new(Vec::new());
    let ended = fixture.run(fixture.start(), &Reads::new(), &control, &|stage, back| if stage == Stage::Copied { copy.borrow_mut().clone_from(back); control.pause(); });
    assert!(matches!(ended, Ended::Paused(_)), "{ended:?}");
    let id = list(&fixture.root())[0].id.clone();
    // Another file there is left alone.
    std::fs::write(fixture.destination(), b"mine").unwrap();
    let ended = fixture.run(resume(&fixture.root(), &id, ENGINE, None).unwrap(), &Reads::new(), &JobControl::default(), &nothing);
    assert!(matches!(&ended, Ended::Paused(reason) if reason == EXISTS), "{ended:?}");
    std::fs::write(fixture.destination(), &*copy.borrow()).unwrap();
    let ended = fixture.run(resume(&fixture.root(), &id, ENGINE, None).unwrap(), &Reads::new(), &JobControl::default(), &nothing);
    assert!(matches!(&ended, Ended::Saved { pages } if pages.len() == 2 && pages[1].added == 1), "{ended:?}");
    assert_eq!(fixture.folders(), 0);
}

#[test]
fn a_copy_another_program_holds_pauses_the_job() {
    let fixture = Fixture::new(&scan(1));
    let job = fixture.start();
    let (id, output) = (job.id.clone(), job.folder.join(OUTPUT));
    let held = std::cell::RefCell::new(None);
    // As a scanner or a backup does: it reads, and lets nobody rename the file meanwhile.
    let hold = |stage, _: &mut Vec<u8>| if matches!(stage, Stage::Written) { *held.borrow_mut() = Some(OpenOptions::new().read(true).share_mode(FILE_SHARE_READ.0).open(&output).unwrap()); };
    let ended = fixture.run(job, &Reads::new(), &JobControl::default(), &hold);
    assert!(matches!(&ended, Ended::Paused(reason) if reason.starts_with(crate::searchable_append::READ_FAILED)), "{ended:?}");
    drop(held.borrow_mut().take());
    let job = resume(&fixture.root(), &id, ENGINE, None).unwrap();
    let ended = fixture.run(job, &Reads::new(), &JobControl::default(), &nothing);
    assert!(matches!(ended, Ended::Saved { .. }), "{ended:?}");
}

#[test]
fn work_that_cannot_be_read_for_a_moment_is_kept_not_called_damaged() {
    let fixture = Fixture::new(&scan(1));
    let job = fixture.start();
    let (id, folder) = (job.id.clone(), job.folder.clone());
    drop(job);
    let again = || resume(&fixture.root(), &id, ENGINE, None);
    for name in [BASE, MANIFEST] {
        let held = OpenOptions::new().read(true).share_mode(0).open(folder.join(name)).unwrap();
        assert_eq!(again().err().unwrap(), UNREADABLE, "{name}");
        assert_eq!(list(&fixture.root())[0].try_again, name == MANIFEST);
        drop(held);
    }
    assert!(again().is_ok());
}

/// The app's side: one job at a time, its end shown, and the kept ones listed and discarded.
#[test]
fn the_app_runs_one_job_and_lists_what_it_keeps() {
    use crate::searchable_keep_commands::{Engine, Recognizer, SearchableJobs, State};
    let fixture = Fixture::new(&scan(2));
    let wait = |jobs: &SearchableJobs| {
        while jobs.is_running() { std::thread::sleep(Duration::from_millis(50)); }
        jobs.status()
    };
    let jobs_with = |fails: bool| {
        let engine: Engine = Box::new(move |_| Ok(Box::new(Reads { fails, ..Reads::new() }) as Recognizer));
        SearchableJobs::new(fixture.service.clone(), fixture.root(), ENGINE.into(), Some(engine))
    };
    let broken = jobs_with(true);
    broken.start(fixture.id, fixture.revision, &fixture.destination()).unwrap();
    let status = wait(&broken);
    assert!(matches!(&status.job.as_ref().unwrap().progress, State::Paused { reason } if reason == ENGINE_FAILING), "{status:?}");
    assert_eq!((status.kept.len(), status.kept_days), (1, 7));

    let jobs = jobs_with(false);
    jobs.resume(&status.kept[0].id, None).unwrap();
    let status = wait(&jobs);
    let Some(State::Saved { summary }) = status.job.as_ref().map(|job| &job.progress) else { panic!("{status:?}") };
    assert_eq!((summary.pages, summary.with_text, summary.not_done_count, status.kept.len()), (2, 2, 0, 0));
    jobs.dismiss();
    assert!(jobs.status().job.is_none());

    // A refused start leaves nothing behind, and no job shown.
    assert!(jobs.start(fixture.id, fixture.revision, &fixture.destination()).is_err());
    assert!(jobs.status().job.is_none() && !jobs.is_running());
    std::fs::remove_file(fixture.destination()).unwrap();
    broken.start(fixture.id, fixture.revision, &fixture.destination()).unwrap();
    let kept = wait(&broken).kept;
    broken.discard(&kept[0].id).unwrap();
    assert!(broken.status().kept.is_empty() && broken.status().job.is_none());
}

/// K19: the copy keeps the document's scripts and actions, and opening it in the app still runs none of them.
#[test]
fn a_copy_of_a_hostile_file_keeps_its_actions_and_runs_none() {
    use crate::comments::lockdown_tests::{hostile_actions_pdf, LOCKDOWN_CHILD, LOCKDOWN_COPY, LOCKDOWN_NAME};
    let folder = tempfile::tempdir().unwrap();
    let marker = folder.path().join("launched.txt");
    let fixture = Fixture::new(&hostile_actions_pdf(&marker));
    let ended = fixture.run(fixture.start(), &Reads::new(), &JobControl::default(), &nothing);
    let Ended::Saved { pages } = ended else { panic!("{ended:?}") };
    assert_eq!(pages[0].added, 1, "{pages:?}");
    let copy = lopdf::Document::load(fixture.destination()).unwrap();
    let catalog = copy.catalog().unwrap();
    assert!(catalog.has(b"OpenAction") && catalog.has(b"AA") && catalog.has(b"Names"), "the document's actions are kept");
    let output = crate::child_job::test_output(std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", LOCKDOWN_NAME, "--nocapture", "--test-threads=1"])
        .env(LOCKDOWN_CHILD, "1").env(LOCKDOWN_COPY[0], fixture.destination()).env(LOCKDOWN_COPY[1], &marker)).unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success() && stdout.contains("annotation-lockdown-ok"), "child failed:\n{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn a_job_too_large_stops_while_pages_are_read() {
    let record = |text: String| Record { page: 0, words: vec![([0; 4], text)], covered: 0, under_mark: 0, already_there: 0, alone: None };
    let many: String = (0..MAX_DISTINCT_CHARACTERS as u32 + 1).filter_map(|code| char::from_u32(0x4E00 + code)).collect();
    assert!(matches!(Added::default().count(&record(many), 0), Err(Stop::Refuse(reason)) if reason == TOO_MANY_CHARACTERS));
    assert!(matches!(Added::default().count(&record("a".into()), MAX_STREAM_OUTPUT_BYTES), Err(Stop::Refuse(reason)) if reason == TOO_LARGE));
    assert!(Added::default().count(&record("a".into()), 1000).is_ok());
    assert_eq!(check_space(&std::env::temp_dir(), u64::MAX - SPARE_DISK).unwrap_err(), NO_SPACE);
}

#[test]
fn a_thousand_pages_go_through_one_job() {
    let fixture = Fixture::new(&scan(1000));
    let started = std::time::Instant::now();
    let ended = fixture.run(fixture.start(), &Reads::new(), &JobControl::default(), &nothing);
    let Ended::Saved { pages } = ended else { panic!("{ended:?}") };
    println!("1,000 pages: {} seconds", started.elapsed().as_secs());
    assert_eq!(pages.iter().map(|page| page.added).sum::<usize>(), 1000);
    assert!(fixture.text(999).contains("Qopal"));
}

/// The folder of an OCR engine as the app carries it (`bin/tesseract.exe` and `tessdata`).
const ENGINE_FOLDER: &str = "SM4_OCR_ENGINE";

fn real_engine() -> Option<OcrProcessRunner> {
    let Some(folder) = std::env::var_os(ENGINE_FOLDER).map(PathBuf::from) else {
        eprintln!("SKIPPED: set {ENGINE_FOLDER} to an OCR engine folder");
        return None;
    };
    let program = std::fs::read(folder.join("bin/tesseract.exe")).unwrap();
    let identity = crate::ocr_process::OcrExecutableIdentity { bytes: program.len() as u64, sha256: sha256(&program) };
    Some(OcrProcessRunner::new(folder.join("bin/tesseract.exe"), folder.join("tessdata"), identity).unwrap())
}

const LINES: [&str; 3] = ["The quick brown fox jumps over the lazy dog", "Meadow lanterns drift above quiet water", "Seven green bottles stand on the wall"];

/// Made-up text as a scan has it: each page is one picture of typed lines, with no text of its own.
fn typed_scan(service: &PdfService, pages: usize) -> Vec<u8> {
    let mut content = String::new();
    for (row, line) in LINES.iter().enumerate() { content += &format!("BT /F1 20 Tf 72 {} Td ({line}) Tj ET ", 700 - 40 * row); }
    let mut typed = document_of(&[(&content, vec![])]);
    let font = typed.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let page = *typed.get_pages().get(&1).unwrap();
    typed.get_object_mut(page).unwrap().as_dict_mut().unwrap().set("Resources", dictionary! { "Font" => dictionary! { "F1" => font } });
    let typed = Loaded::open(service, bytes_of(typed).into()).unwrap();
    let (width, height) = (1275_u32, 1650_u32);
    let pixels = typed.picture(0, RenderMode::Viewer, width, height).ok().flatten().unwrap();
    let grey: Vec<u8> = pixels.chunks_exact(4).map(|pixel| pixel[1]).collect();
    let mut scan = document_of(&vec![("q 612 0 0 792 0 0 cm /Scan Do Q", vec![]); pages]);
    let mut picture = lopdf::Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => i64::from(width), "Height" => i64::from(height), "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8 }, grey);
    picture.compress().unwrap();
    let picture = scan.add_object(picture);
    for page in scan.get_pages().into_values().collect::<Vec<_>>() {
        scan.get_object_mut(page).unwrap().as_dict_mut().unwrap().set("Resources", dictionary! { "XObject" => dictionary! { "Scan" => picture } });
    }
    bytes_of(scan)
}

#[test]
fn the_ocr_engine_reads_made_up_pages_and_pause_stops_the_page_being_read() {
    let Some(runner) = real_engine() else { return };
    let _serial = crate::ocr_process::test_lock();
    let source = typed_scan(&service(), 2);
    let fixture = Fixture::new(&source);

    /// The engine, paused when it has started on its first page and before it has the picture, so it cannot finish first.
    struct PausedWhileReading<'a> { engine: &'a TesseractRecognizer, control: &'a JobControl, started: Arc<AtomicUsize>, stopped: std::sync::Mutex<Vec<bool>> }
    impl PageRecognizer for PausedWhileReading<'_> {
        fn recognize_tsv(&self, p6: &[u8], cancellation: &OcrCancellation) -> Result<(String, Skew), PageError> {
            let (control, started) = (self.control.clone(), self.started.clone());
            crate::ocr_process::ENGINE_RUNS.set(Some(Box::new(move || { started.fetch_add(1, Ordering::AcqRel); control.pause(); })));
            let result = self.engine.recognize_tsv(p6, cancellation);
            self.stopped.lock().unwrap().push(matches!(result, Err(PageError::Cancelled)));
            result
        }
    }

    let control = JobControl::default();
    let engine = engine_recognizer(runner, &control).unwrap();
    let pausing = PausedWhileReading { engine: &engine, control: &control, started: Default::default(), stopped: Default::default() };
    let ended = run(fixture.start(), &Run { service: &fixture.service, recognizer: &pausing, control: &control, workers: 1, progress: &|_| {}, at: &nothing });
    assert!(matches!(ended, Ended::Paused(_)), "{ended:?}");
    assert_eq!(pausing.started.load(Ordering::Acquire), 1, "the engine was running when the pause came");
    assert_eq!(*pausing.stopped.lock().unwrap(), [true], "the engine was stopped on the page it was reading");
    assert!(!fixture.destination().exists());
    drop(engine);

    let control = JobControl::default();
    let engine = engine_recognizer(real_engine().unwrap(), &control).unwrap();
    let id = list(&fixture.root())[0].id.clone();
    let job = resume(&fixture.root(), &id, ENGINE, None).unwrap();
    let ended = run(job, &Run { service: &fixture.service, recognizer: &engine, control: &control, workers: 2, progress: &|_| {}, at: &nothing });
    let Ended::Saved { pages } = ended else { panic!("{ended:?}") };
    println!("words added by page: {:?}", pages.iter().map(|page| page.added).collect::<Vec<_>>());
    for page in 0..2 {
        let text = fixture.text(page);
        for line in LINES { for word in line.split(' ') { assert!(text.contains(word), "page {page} lacks {word}: {text:?}"); } }
    }
}

#[repr(C)]
struct MemoryCounters { size: u32, faults: u32, peak_working_set: usize, working_set: usize, peak_paged: usize, paged: usize, peak_non_paged: usize, non_paged: usize, pagefile: usize, peak_pagefile: usize }

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> isize;
    fn K32GetProcessMemoryInfo(process: isize, counters: *mut MemoryCounters, size: u32) -> i32;
}

/// The most memory this process has had committed.
fn peak_bytes() -> usize {
    let mut counters: MemoryCounters = unsafe { std::mem::zeroed() };
    counters.size = std::mem::size_of::<MemoryCounters>() as u32;
    assert!(unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.size) } != 0);
    counters.peak_pagefile
}

/// Run alone: what a job over a large document adds to the process.
#[test]
#[ignore = "a measurement"]
fn memory_of_a_job_over_a_large_document() {
    const PADDING: usize = 200 * 1024 * 1024;
    let mut document = document_of(&[(INK, vec![])]);
    let padding = document.add_object(lopdf::Stream::new(dictionary! {}, vec![b'x'; PADDING]).with_compression(false));
    document.catalog_mut().unwrap().set("Padding", padding);
    let fixture = Fixture::new(&bytes_of(document));
    let before = peak_bytes();
    let ended = fixture.run(fixture.start(), &Reads::new(), &JobControl::default(), &nothing);
    assert!(matches!(ended, Ended::Saved { .. }), "{ended:?}");
    println!("document {} MiB, peak before the job {} MiB, after {} MiB", PADDING >> 20, before >> 20, peak_bytes() >> 20);
}
