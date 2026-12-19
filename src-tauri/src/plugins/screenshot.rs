mod hint;

use std::{
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use objc2::{
    class, msg_send,
    rc::Retained,
    runtime::{AnyObject, Bool},
};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSString, NSURL};
use tauri::{AppHandle, Manager};

use super::require;
use crate::{
    commands::{OcrLine, ScreenshotCapture},
    core::{
        on_main,
        window::{Launcher, View},
        AppError, AppResult,
    },
};

#[link(name = "Vision", kind = "framework")]
#[link(name = "NaturalLanguage", kind = "framework")]
extern "C" {}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

pub(crate) async fn capture(
    app: AppHandle,
    session: String,
    on_recognizing: tauri::ipc::Channel<()>,
) -> AppResult<ScreenshotCapture> {
    let origin = session.clone();
    on_main(app.clone(), move |app| {
        require(app, &origin, View::ScreenshotTranslation)?;
        // These APIs inspect or request permission for this process.
        if !unsafe { CGPreflightScreenCaptureAccess() || CGRequestScreenCaptureAccess() } {
            return Err(AppError::ScreenCapturePermission);
        }
        app.state::<Launcher>().begin_screenshot(app, &origin)
    })
    .await?;
    let worker = app.clone();
    let origin = session.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        capture_region(&worker, || {
            worker
                .state::<Launcher>()
                .require_view(&origin, View::ScreenshotTranslation)
                .is_ok()
        })
    })
    .await
    .map_err(|_| AppError::Internal)
    .and_then(|result| result);
    let cancelled = matches!(outcome, Ok(None));
    let origin = session.clone();
    on_main(app.clone(), move |app| {
        let launcher = app.state::<Launcher>();
        if cancelled
            && launcher
                .require_view(&origin, View::ScreenshotTranslation)
                .is_ok()
        {
            return launcher.hide(app, Some(&origin), false);
        }
        launcher.finish_screenshot(app, &origin)
    })
    .await?;
    let Some(directory) = outcome? else {
        return Ok(ScreenshotCapture::Cancelled);
    };
    // Restore the launcher before starting Vision. The worker owns the temporary file.
    let _ = on_recognizing.send(());
    let result = tauri::async_runtime::spawn_blocking(move || {
        objc2::rc::autoreleasepool(|_| recognize(&directory.path().join(CAPTURE_FILE)))
    })
    .await
    .map_err(|_| AppError::Internal)?;
    require(&app, &session, View::ScreenshotTranslation)?;
    result
}

const CAPTURE_FILE: &str = "region.png";

fn capture_region(
    app: &AppHandle,
    current: impl Fn() -> bool,
) -> AppResult<Option<tempfile::TempDir>> {
    let directory = tempfile::tempdir().map_err(|_| AppError::StorageError)?;
    let path = directory.path().join(CAPTURE_FILE);
    // Let the window server commit the launcher hide before selection starts.
    thread::sleep(Duration::from_millis(100));
    if !current() {
        return Err(AppError::StaleSession);
    }
    let mut process = Command::new("/usr/sbin/screencapture")
        .args(["-i", "-s", "-x"])
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| AppError::Unavailable)?;
    let hint = hint::follow_cursor(app);
    let deadline = Instant::now() + Duration::from_secs(120);
    let status = loop {
        match process.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if current() && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(50));
            }
            outcome => {
                let _ = process.kill();
                let _ = process.wait();
                return Err(if outcome.is_err() {
                    AppError::Unavailable
                } else if current() {
                    AppError::Timeout
                } else {
                    AppError::StaleSession
                });
            }
        }
    };
    drop(hint);
    if !path.is_file() && (status.success() || status.code() == Some(1)) {
        return Ok(None);
    }
    if !status.success() {
        return Err(AppError::Unavailable);
    }
    Ok(Some(directory))
}

fn recognize(path: &Path) -> AppResult<ScreenshotCapture> {
    let url = NSURL::from_file_path(path).ok_or(AppError::Unavailable)?;
    let options = NSDictionary::<NSString, AnyObject>::new();
    // Vision and Natural Language objects are owned locally on this worker.
    // The selectors use the Objective-C signatures from the system frameworks.
    unsafe {
        let request: Retained<AnyObject> = msg_send![class!(VNRecognizeTextRequest), new];
        let _: () = msg_send![&request, setAutomaticallyDetectsLanguage: Bool::YES];
        let requests = NSArray::from_slice(&[&*request]);
        let handler: Option<Retained<AnyObject>> = msg_send![
            msg_send![class!(VNImageRequestHandler), alloc],
            initWithURL: &*url,
            options: &*options
        ];
        let handler = handler.ok_or(AppError::Unavailable)?;
        let mut error: *mut NSError = std::ptr::null_mut();
        let ok: Bool = msg_send![&handler, performRequests: &*requests, error: &mut error];
        if !ok.as_bool() {
            if let Some(error) = error.as_ref() {
                tracing::warn!(domain = %error.domain(), code = error.code(), "screenshot OCR failed");
            }
            return Err(AppError::Unavailable);
        }

        let observations: Option<Retained<NSArray<AnyObject>>> = msg_send![&request, results];
        let Some(observations) = observations else {
            return Ok(ScreenshotCapture::NoText);
        };
        let mut lines = Vec::new();
        for observation in &*observations {
            let candidates: Retained<NSArray<AnyObject>> =
                msg_send![&observation, topCandidates: 1usize];
            let Some(candidate) = candidates.firstObject() else {
                continue;
            };
            let line: Retained<NSString> = msg_send![&candidate, string];
            let value = line.to_string();
            let value = value.trim();
            if !value.chars().any(char::is_alphabetic) {
                continue;
            }
            let language: Option<Retained<NSString>> =
                msg_send![class!(NLLanguageRecognizer), dominantLanguageForString: &*line];
            lines.push(OcrLine {
                text: value.to_owned(),
                language: language.map(|code| code.to_string()),
            });
        }
        Ok(if lines.is_empty() {
            ScreenshotCapture::NoText
        } else {
            ScreenshotCapture::Recognized { lines }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires access to the macOS Vision services outside the shell sandbox"]
    fn vision_treats_blank_capture_as_no_text() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("blank.png");
        image::RgbImage::from_pixel(240, 120, image::Rgb([255, 255, 255]))
            .save(&path)
            .unwrap();
        assert!(matches!(
            objc2::rc::autoreleasepool(|_| recognize(&path)),
            Ok(ScreenshotCapture::NoText)
        ));
    }
}
