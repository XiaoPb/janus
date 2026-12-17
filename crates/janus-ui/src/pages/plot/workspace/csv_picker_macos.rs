//! AppKit sheet for CSV imports. The filter belongs to the sheet, not the app.
use block2::RcBlock;
use futures_channel::oneshot;
use gpui_kit::Window;
use objc2::{
    MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::{Retained, Weak},
    sel,
};
use objc2_app_kit::{NSModalResponseCancel, NSModalResponseOK, NSOpenPanel, NSPopUpButton, NSView};
use objc2_foundation::{NSArray, NSObject, NSPoint, NSRect, NSSize, NSString};
use objc2_uniform_type_identifiers::UTType;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::RefCell, ffi::CStr, future::Future, os::unix::ffi::OsStrExt, path::PathBuf};

const CSV: isize = 0;
const TXT: isize = 1;
const ALL: isize = 2;

fn extension(index: isize) -> Result<Option<&'static str>, ()> {
    match index {
        CSV => Ok(Some("csv")),
        TXT => Ok(Some("txt")),
        ALL => Ok(None),
        _ => Err(()),
    }
}

fn apply_filter(panel: &NSOpenPanel, index: isize, csv: &UTType, txt: &UTType) {
    let types = match index {
        CSV => NSArray::from_slice(&[csv]),
        TXT => NSArray::from_slice(&[txt]),
        ALL => NSArray::from_slice(&[]),
        _ => return,
    };
    panel.setAllowedContentTypes(&types);
}

struct FilterIvars {
    panel: Weak<NSOpenPanel>,
    csv: Retained<UTType>,
    txt: Retained<UTType>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = FilterIvars]
    struct CsvPickerFilter;

    impl CsvPickerFilter {
        #[unsafe(method(updateCsvPickerFilter:))]
        fn update_filter(&self, sender: &NSPopUpButton) {
            use objc2::DefinedClass;
            if let Some(panel) = self.ivars().panel.load() {
                let index = sender.indexOfSelectedItem();
                apply_filter(&panel, index, &self.ivars().csv, &self.ivars().txt);
            }
        }
    }
);

fn selected_path(panel: &NSOpenPanel, popup: &NSPopUpButton) -> Result<PathBuf, ()> {
    let ext = extension(popup.indexOfSelectedItem())?;
    let urls = panel.URLs();
    if urls.count() != 1 {
        return Err(());
    }
    let url = urls.objectAtIndex(0);
    if !url.isFileURL() {
        return Err(());
    }
    // Copy while NSURL owns the borrowed file-system representation.
    let bytes = unsafe { CStr::from_ptr(url.fileSystemRepresentation().as_ptr()) }.to_bytes();
    let path = PathBuf::from(std::ffi::OsStr::from_bytes(bytes));
    if !path.is_absolute()
        || ext.is_some_and(|ext| {
            !path.extension().is_some_and(|value| {
                value
                    .as_encoded_bytes()
                    .eq_ignore_ascii_case(ext.as_bytes())
            })
        })
    {
        return Err(());
    }
    Ok(path)
}

fn start(
    window: &Window,
    all_files_label: &str,
) -> Result<oneshot::Receiver<Result<Option<PathBuf>, ()>>, ()> {
    let mtm = MainThreadMarker::new().ok_or(())?;
    let window_handle = HasWindowHandle::window_handle(window).map_err(|_| ())?;
    let RawWindowHandle::AppKit(handle) = window_handle.as_raw() else {
        return Err(());
    };
    // GPUI's handle borrows the native view for this UI-thread call. Retain its
    // NSWindow only while attaching the sheet; no GPUI view/pointer escapes.
    let view = unsafe { &*handle.ns_view.cast::<NSView>().as_ptr() };
    let owner = view.window().ok_or(())?;

    let panel = NSOpenPanel::openPanel(mtm);
    let csv = UTType::typeWithFilenameExtension(&NSString::from_str("csv")).ok_or(())?;
    let txt = UTType::typeWithFilenameExtension(&NSString::from_str("txt")).ok_or(())?;
    apply_filter(&panel, CSV, &csv, &txt);
    let frame = NSRect::new(NSPoint::new(0., 0.), NSSize::new(200., 28.));
    let popup = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), frame, false);
    let target = CsvPickerFilter::alloc(mtm).set_ivars(FilterIvars {
        panel: Weak::from_retained(&panel),
        csv,
        txt,
    });
    let target: Retained<CsvPickerFilter> = unsafe { msg_send![super(target), init] };

    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(false);
    for label in ["CSV (*.csv)", "TXT (*.txt)", all_files_label] {
        popup.addItemWithTitle(&NSString::from_str(label));
    }
    popup.selectItemAtIndex(CSV);
    // Target is kept alive by the sheet's completion handler.
    unsafe {
        popup.setTarget(Some(&target));
        popup.setAction(Some(sel!(updateCsvPickerFilter:)));
    }
    panel.setAccessoryView(Some(&popup));
    panel.setAccessoryViewDisclosed(true);

    let (sender, receiver) = oneshot::channel();
    let sender = RefCell::new(Some(sender));
    let callback_panel = Weak::from_retained(&panel);
    let done = RcBlock::new(move |response| {
        // AppKit's target slot is weak. Keep it alive until the sheet
        // completes without creating a panel/block retain cycle.
        let _target = &target;
        let Some(sender) = sender.borrow_mut().take() else {
            return;
        };
        let result = match response {
            r if r == NSModalResponseCancel => Ok(None),
            r if r == NSModalResponseOK => callback_panel
                .load()
                .ok_or(())
                .and_then(|panel| selected_path(&panel, &popup))
                .map(Some),
            _ => Err(()),
        };
        let _ = sender.send(result);
    });
    panel.beginSheetModalForWindow_completionHandler(&owner, &done);
    Ok(receiver)
}

pub(super) fn pick(
    window: &Window,
    all_files_label: &str,
) -> impl Future<Output = Result<Option<PathBuf>, ()>> + use<> {
    let receiver = start(window, all_files_label);
    async move { receiver?.await.map_err(|_| ())? }
}
