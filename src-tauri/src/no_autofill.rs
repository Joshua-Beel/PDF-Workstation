//! Keeps WebView2 from storing what is typed into the app: general autofill and password autosave are switched off
//! in every webview as it is created. tauri.conf.json also turns general autofill off for each configured window;
//! Tauri has no option for password autosave.

use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{plugin::{Builder, TauriPlugin}, Wry};
use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2Controller, ICoreWebView2Settings4};
use windows::core::Interface;

static FAILED: AtomicBool = AtomicBool::new(false);

/// For "About this build": whether switching off failed in any webview since the app started.
#[tauri::command]
pub(crate) fn autofill_off_failed() -> bool { FAILED.load(Ordering::Relaxed) }

fn failed(error: impl std::fmt::Display) {
    FAILED.store(true, Ordering::Relaxed);
    eprintln!("Autofill could not be switched off: {error}");
}

pub(crate) fn plugin() -> TauriPlugin<Wry> {
    Builder::new("no-autofill").on_webview_ready(|webview| {
        let result = webview.with_webview(|platform| {
            // SAFETY: Tauri runs this on the webview's own thread with a live controller.
            if let Err(error) = unsafe { switch_off(&platform.controller()) } { failed(error); }
        });
        if let Err(error) = result { failed(error); }
    }).build()
}

unsafe fn switch_off(controller: &ICoreWebView2Controller) -> windows::core::Result<()> {
    let settings: ICoreWebView2Settings4 = controller.CoreWebView2()?.Settings()?.cast()?;
    settings.SetIsGeneralAutofillEnabled(false)?;
    settings.SetIsPasswordAutosaveEnabled(false)
}
