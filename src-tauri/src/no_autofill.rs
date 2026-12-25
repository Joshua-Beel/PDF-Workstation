//! Keeps WebView2 from storing what is typed into the app: general autofill and password autosave are switched off
//! in every webview as it is created. tauri.conf.json also turns general autofill off for each configured window;
//! Tauri has no option for password autosave.

use tauri::{plugin::{Builder, TauriPlugin}, Wry};
use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2Controller, ICoreWebView2Settings4};
use windows::core::Interface;

pub(crate) fn plugin() -> TauriPlugin<Wry> {
    Builder::new("no-autofill").on_webview_ready(|webview| {
        let result = webview.with_webview(|platform| {
            // SAFETY: Tauri runs this on the webview's own thread with a live controller.
            if let Err(error) = unsafe { switch_off(&platform.controller()) } { eprintln!("Autofill could not be switched off: {error}"); }
        });
        if let Err(error) = result { eprintln!("Autofill could not be switched off: {error}"); }
    }).build()
}

unsafe fn switch_off(controller: &ICoreWebView2Controller) -> windows::core::Result<()> {
    let settings: ICoreWebView2Settings4 = controller.CoreWebView2()?.Settings()?.cast()?;
    settings.SetIsGeneralAutofillEnabled(false)?;
    settings.SetIsPasswordAutosaveEnabled(false)
}
