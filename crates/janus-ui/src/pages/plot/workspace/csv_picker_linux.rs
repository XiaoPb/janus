//! Linux plot import chooser. Filtering changes visibility, not parser selection.
use ashpd::desktop::{
    ResponseError,
    file_chooser::{FileFilter, OpenFileRequest},
};
use futures_channel::oneshot;
use std::{io, path::PathBuf, process::Command};

type Selection = Result<Option<PathBuf>, &'static str>;

// Use literal alternatives: some GTK implementations support only '*' and
// '?' in filename patterns, even when the portal accepts character classes.
const CSV_GLOBS: &[&str] = &[
    "*.csv", "*.csV", "*.cSv", "*.cSV", "*.Csv", "*.CsV", "*.CSv", "*.CSV",
];
const TXT_GLOBS: &[&str] = &[
    "*.txt", "*.txT", "*.tXt", "*.tXT", "*.Txt", "*.TxT", "*.TXt", "*.TXT",
];

fn filters(all: &str) -> [(&str, &[&'static str]); 3] {
    [("CSV", CSV_GLOBS), ("TXT", TXT_GLOBS), (all, &["*"])]
}

fn plot_filters(all: &str) -> [FileFilter; 3] {
    filters(all).map(|(label, pats)| {
        pats.iter().fold(FileFilter::new(label), |filter, pattern| {
            filter.glob(pattern)
        })
    })
}

pub(super) async fn pick(all_files_label: &str) -> Selection {
    let filters = plot_filters(all_files_label);
    // An empty parent is supported by the portal. Do not hold or pass a raw
    // Wayland surface pointer across an async operation.
    let request = match OpenFileRequest::default()
        .multiple(false)
        .current_filter(filters[0].clone())
        .filters(filters)
        .send()
        .await
    {
        Ok(request) => request,
        // This is a missing interface, not an ambiguous error after opening
        // the chooser or the user's cancellation. Never show a second dialog
        // after an unclassified portal failure.
        Err(ashpd::Error::PortalNotFound(_)) => return zenity(all_files_label).await,
        Err(ashpd::Error::Portal(ashpd::PortalError::Cancelled(_))) => return Ok(None),
        Err(_) => return Err("Could not open the file chooser."),
    };
    let response = match request.response() {
        Ok(response) => response,
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => return Ok(None),
        Err(_) => return Err("Could not complete file selection."),
    };
    let [uri] = response.uris() else {
        return Err("Choose one local file.");
    };
    // A remote URI or non-file selection is not a filesystem path. Final
    // regular-file/size/UTF-8 checks belong to the existing CSV reader.
    let path = uri.to_file_path().map_err(|_| "Choose one local file.")?;
    Ok(Some(path))
}

fn zenity_args(all: &str) -> [String; 3] {
    filters(all).map(|(label, pats)| format!("--file-filter={label} | {}", pats.join(" ")))
}

async fn zenity(all: &str) -> Selection {
    let args = zenity_args(all);
    let (send, receive) = oneshot::channel();
    std::thread::Builder::new()
        .name("csv-picker-zenity".into())
        .spawn(move || {
            // Literal arguments only, never a shell or a user-derived command.
            let result = Command::new("zenity")
                .arg("--file-selection")
                .args(args)
                .output()
                .map_err(|err| {
                    if err.kind() == io::ErrorKind::NotFound {
                        "No supported file chooser is available."
                    } else {
                        "Could not open the file chooser."
                    }
                })
                .and_then(|out| {
                    if out.status.code() == Some(1)
                        && out.stdout.is_empty()
                        && out.stderr.is_empty()
                    {
                        return Ok(None);
                    }
                    if !out.status.success() {
                        return Err("Could not complete file selection.");
                    }
                    zenity_path(&out.stdout).map(Some)
                });
            let _ = send.send(result);
        })
        .map_err(|_| "Could not open the file chooser.")?;
    receive
        .await
        .map_err(|_| "Could not complete file selection.")?
}

fn zenity_path(bytes: &[u8]) -> Result<PathBuf, &'static str> {
    let invalid = "Choose one local file.";
    let text = std::str::from_utf8(bytes).map_err(|_| invalid)?;
    // Strip exactly the record terminator; whitespace may belong to the path.
    let text = text.strip_suffix('\n').ok_or(invalid)?;
    if text.contains(['\n', '\0']) {
        return Err(invalid);
    }
    let path = PathBuf::from(text);
    if !path.is_absolute() {
        return Err(invalid);
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_filters_are_three_ordered_named_globs() {
        let [csv, txt, all] = plot_filters("所有文件");
        for (filter, label, glob) in [
            (csv, "CSV", CSV_GLOBS),
            (txt, "TXT", TXT_GLOBS),
            (all, "所有文件", &["*"]),
        ] {
            assert_eq!(filter.label(), label);
            assert_eq!(filter.pattern_filters(), glob);
            assert!(filter.mimetype_filters().is_empty());
        }
    }

    #[test]
    fn zenity_globs_are_literal_arguments_and_preserve_localized_all() {
        assert_eq!(
            zenity_args("所有文件"),
            [
                "--file-filter=CSV | *.csv *.csV *.cSv *.cSV *.Csv *.CsV *.CSv *.CSV",
                "--file-filter=TXT | *.txt *.txT *.tXt *.tXT *.Txt *.TxT *.TXt *.TXT",
                "--file-filter=所有文件 | *",
            ]
        );
    }

    #[test]
    fn zenity_accepts_one_absolute_utf8_path_without_trimming_filename() {
        assert_eq!(
            zenity_path(b"/tmp/data .txt \n").unwrap(),
            PathBuf::from("/tmp/data .txt ")
        );
        for invalid in [
            &b"relative.csv\n"[..],
            &b"file:///tmp/a.csv\n"[..],
            &b"/tmp/\xff.csv\n"[..],
            &b"/tmp/a.csv\n/tmp/b.csv\n"[..],
            &b"/tmp/a\0.csv\n"[..],
        ] {
            assert!(zenity_path(invalid).is_err());
        }
    }
}
