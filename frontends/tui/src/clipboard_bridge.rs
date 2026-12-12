//! Map Core clipboard operations to editor actions and TUI messages.
use crate::app::App;
use loom_core::{ClipboardPaste, Core, CoreSession};

pub fn copy_last(app: &mut App, core: &Core) {
    match app.last_assistant_text() {
        Some(text) => copy(app, core, &text),
        None => app.input_error("There is no assistant response to copy yet.".into()),
    }
}

pub fn copy(app: &mut App, core: &Core, text: &str) {
    let outcome = core.copy_text(text);
    app.clipboard_result(outcome.message, outcome.method.is_some());
}

pub fn save(app: &mut App, core: &Core) {
    match app.last_assistant_text() {
        Some(text) => match core.save_copy_to_file(&text) {
            Ok(path) => {
                app.clipboard_result(format!("Saved response to {}.", path.display()), true)
            }
            Err(error) => app.clipboard_result(error.to_string(), false),
        },
        None => app.input_error("There is no assistant response to save yet.".into()),
    }
}

pub fn paste(image_only: bool, app: &mut App, core: &Core, session: &CoreSession) {
    match core.paste_from_clipboard(session) {
        Ok(ClipboardPaste::Text(text)) if !image_only => {
            let text = core.resolve_pasted_paths(&text).unwrap_or(text);
            app.insert_paste(&text);
            app.clipboard_result("Pasted clipboard text.".into(), true);
        }
        Ok(ClipboardPaste::Text(_)) => {
            app.input_error("The clipboard does not contain an image.".into())
        }
        Ok(ClipboardPaste::Image(data)) => {
            app.add_image_attachment(data, session.model_supports_images())
        }
        Ok(ClipboardPaste::Files {
            text,
            attachments,
            warnings,
        }) if !image_only => {
            app.add_pasted_files(&text, attachments, warnings);
            app.clipboard_result("Pasted clipboard files as attachments.".into(), true);
        }
        Ok(ClipboardPaste::Files { .. }) => {
            app.input_error("The clipboard does not contain an image.".into())
        }
        Err(error) => app.input_error(format!(
            "Could not read the clipboard: {error}. Use terminal paste or @path."
        )),
    }
}
