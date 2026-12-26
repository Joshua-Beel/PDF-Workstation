//! The app's side of the searchable copy that keeps its pages: one job at a time on its own thread, and the list of
//! the ones that are kept. The rules of the job are in `searchable_keep_job`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;

use crate::large_ocr_job::{automatic_workers, JobControl, PageRecognizer};
use crate::searchable_keep_job::{self as job, Ended, Job, Phase, Run};
use crate::searchable_read::{Alone, PageReport};
use crate::service::PdfService;

pub(crate) const UNAVAILABLE: &str = "OCR is not available in this build.";
const BUSY: &str = "A searchable copy is already being made.";
const BROKE_OFF: &str = "The searchable copy stopped unexpectedly. It keeps the pages it has read.";
/// Pages named in a report; the rest are only counted.
const NAMED_PAGES: usize = 20;

pub(crate) type Recognizer = Box<dyn PageRecognizer + Send>;
/// Makes the recogniser of one job, answering to that job's stop signal.
pub(crate) type Engine = Box<dyn Fn(&JobControl) -> Result<Recognizer, String> + Send + Sync>;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NotDone { pub page: usize, pub reason: &'static str }

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Summary { pub pages: usize, pub with_text: usize, pub left_out_words: usize, pub not_done: Vec<NotDone>, pub not_done_count: usize }

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub(crate) enum State {
    Running { phase: Option<Phase>, done: usize, total: usize },
    Saved { summary: Summary },
    Paused { reason: String },
    Cancelled { note: Option<String> },
    Failed { reason: String },
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Current { pub id: String, pub source_name: String, pub destination: String, pub progress: State }

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Kept { pub id: String, pub source_name: Option<String>, pub taken_at: Option<u64>, pub try_again: bool }

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status { pub available: bool, pub job: Option<Current>, pub kept: Vec<Kept>, pub kept_days: u64 }

struct Active { control: Arc<JobControl>, current: Arc<Mutex<Current>> }

struct Inner { service: PdfService, root: PathBuf, engine_id: String, engine: Option<Engine>, active: Mutex<Option<Active>> }

#[derive(Clone)]
pub(crate) struct SearchableJobs { inner: Arc<Inner> }

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> { mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) }

fn running(active: &Active) -> bool { matches!(held(&active.current).progress, State::Running { .. }) }

fn summary(pages: &[PageReport]) -> Summary {
    let reason = |alone: Alone| match alone {
        Alone::AlreadySearchable => "already searchable",
        Alone::Recognition => "text could not be recognised",
        Alone::Changed => "adding text would have changed how it looks",
        _ => "this page could not take text safely",
    };
    // Every page that received no text is named, also one where nothing went wrong.
    let why = |page: &PageReport| match page.alone {
        Some(alone) => Some(reason(alone)),
        None if page.added > 0 => None,
        None if page.already_there > 0 => Some("its words are already searchable"),
        None if page.covered + page.under_mark > 0 => Some("every word found was covered or marked"),
        None => Some("no words found"),
    };
    let not_done: Vec<NotDone> = pages.iter().filter_map(|page| why(page).map(|reason| NotDone { page: page.page, reason })).collect();
    Summary {
        pages: pages.len(), with_text: pages.iter().filter(|page| page.added > 0).count(),
        left_out_words: pages.iter().map(|page| page.covered + page.under_mark).sum(),
        not_done_count: not_done.len(), not_done: not_done.into_iter().take(NAMED_PAGES).collect(),
    }
}

impl SearchableJobs {
    pub(crate) fn new(service: PdfService, root: PathBuf, engine_id: String, engine: Option<Engine>) -> Self {
        Self { inner: Arc::new(Inner { service, root, engine_id, engine, active: Mutex::new(None) }) }
    }

    /// Startup clean-up, off the thread that starts the app.
    pub(crate) fn sweep_in_background(&self) {
        let inner = self.inner.clone();
        std::thread::spawn(move || job::sweep(&inner.root));
    }

    pub(crate) fn status(&self) -> Status {
        let current = held(&self.inner.active).as_ref().map(|active| held(&active.current).clone());
        let kept = job::list(&self.inner.root).into_iter().map(|listed| Kept { id: listed.id, source_name: listed.source_name, taken_at: listed.taken_at, try_again: listed.try_again }).collect();
        Status { available: self.inner.engine.is_some(), job: current, kept, kept_days: job::KEPT_FOR.as_secs() / (24 * 60 * 60) }
    }

    pub(crate) fn is_running(&self) -> bool { held(&self.inner.active).as_ref().is_some_and(running) }

    pub(crate) fn start(&self, document: u64, revision: u64, destination: &Path) -> Result<(), String> {
        let inner = &self.inner;
        self.launch(destination, || job::start(&inner.service, &inner.root, document, revision, destination, &inner.engine_id))
    }

    pub(crate) fn resume(&self, id: &str, destination: Option<&Path>) -> Result<(), String> {
        let inner = &self.inner;
        self.launch(destination.unwrap_or(Path::new("")), || job::resume(&inner.root, id, &inner.engine_id, destination))
    }

    fn launch(&self, destination: &Path, make: impl FnOnce() -> Result<Job, String>) -> Result<(), String> {
        let engine = self.inner.engine.as_ref().ok_or(UNAVAILABLE)?;
        let control = Arc::new(JobControl::default());
        let current = Arc::new(Mutex::new(Current { id: String::new(), source_name: String::new(), destination: destination.to_string_lossy().into_owned(), progress: State::Running { phase: None, done: 0, total: 0 } }));
        // The place is taken before the slow part, so that two starts cannot both pass.
        let before = {
            let mut active = held(&self.inner.active);
            if active.as_ref().is_some_and(running) { return Err(BUSY.into()); }
            active.replace(Active { control: control.clone(), current: current.clone() })
        };
        let made = engine(&control).and_then(|recognizer| make().map(|job| (recognizer, job)));
        let (recognizer, work) = match made {
            Ok(made) => made,
            Err(reason) => { *held(&self.inner.active) = before; return Err(reason); }
        };
        {
            let mut shown = held(&current);
            shown.id = work.id.clone();
            shown.source_name = work.source_name().to_owned();
            shown.destination = work.destination().to_owned();
        }
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            let shown = current.clone();
            let progress = move |progress: job::Progress| held(&shown).progress = State::Running { phase: Some(progress.phase), done: progress.done, total: progress.total };
            let ended = finished(|| job::run(work, &Run { service: &inner.service, recognizer: &*recognizer, control: &control, workers: automatic_workers(), progress: &progress, at: &|_, _| {} }));
            // The engine is free again before the job is shown as ended.
            drop(recognizer);
            held(&current).progress = ended;
        });
        Ok(())
    }

    pub(crate) fn pause(&self) {
        if let Some(active) = held(&self.inner.active).as_ref() { active.control.pause(); }
    }

    pub(crate) fn cancel(&self) {
        if let Some(active) = held(&self.inner.active).as_ref() { active.control.cancel(); }
    }

    /// Takes a finished job's message away.
    pub(crate) fn dismiss(&self) {
        let mut active = held(&self.inner.active);
        if !active.as_ref().is_some_and(running) { *active = None; }
    }

    pub(crate) fn discard(&self, id: &str) -> Result<(), String> {
        job::discard(&self.inner.root, id)?;
        let mut active = held(&self.inner.active);
        if active.as_ref().is_some_and(|active| held(&active.current).id == id) { *active = None; }
        Ok(())
    }
}

/// What the panel shows of a job's end. A fault in the job's thread leaves its work, so it shows as paused.
fn finished(work: impl FnOnce() -> Ended) -> State {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)) {
        Ok(Ended::Saved { pages }) => State::Saved { summary: summary(&pages) },
        Ok(Ended::Paused(reason)) => State::Paused { reason },
        Ok(Ended::Cancelled(note)) => State::Cancelled { note },
        Ok(Ended::Failed { reason, .. }) => State::Failed { reason },
        Err(_) => State::Paused { reason: BROKE_OFF.into() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fault_in_the_job_shows_it_as_paused() {
        let state = finished(|| panic!("simulated job fault"));
        assert!(matches!(&state, State::Paused { reason } if reason == BROKE_OFF), "{state:?}");
    }

    #[test]
    fn every_page_without_text_is_named() {
        let page = |page, added, covered, already_there| PageReport { page, added, covered, already_there, ..PageReport::default() };
        let told = summary(&[page(0, 3, 1, 0), page(1, 0, 0, 0), page(2, 0, 2, 0), page(3, 0, 0, 4)]);
        assert_eq!(told.with_text, 1);
        assert_eq!(told.not_done.iter().map(|page| (page.page, page.reason)).collect::<Vec<_>>(),
            [(1, "no words found"), (2, "every word found was covered or marked"), (3, "its words are already searchable")]);
    }
}

/// The engine of this build, where it has one.
pub(crate) fn built_in_engine(resource_dir: PathBuf) -> (String, Option<Engine>) {
    let id = option_env!("PDF_WORKSTATION_OCR_ENGINE_SHA256").unwrap_or("none").to_owned();
    if !matches!(crate::ocr_commands::configured_runner(&resource_dir), Ok(Some(_))) { return (id, None); }
    let engine: Engine = Box::new(move |control| {
        let runner = crate::ocr_commands::configured_runner(&resource_dir).ok().flatten().ok_or(UNAVAILABLE)?;
        let recognizer = job::engine_recognizer(runner, control).map_err(|_| "OCR is already running.".to_owned())?;
        Ok(Box::new(recognizer) as Recognizer)
    });
    (id, Some(engine))
}
