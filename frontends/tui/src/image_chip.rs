//! Human-readable attachment labels for the input area and transcript.

use loom_protocol::attachment::Attachment;

pub fn label(index: usize, attachment: &Attachment) -> String {
    let kind = match attachment {
        Attachment::Image { .. } => return format!("@image-{index}.png"),
        Attachment::Document { .. } => "Document",
        Attachment::Text { .. } => "Text",
        Attachment::File { .. } => "File",
    };
    format!("[{kind} #{index}]")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_each_attachment_kind() {
        assert_eq!(
            label(
                1,
                &Attachment::Image {
                    mime: "image/png".into(),
                    data: vec![1],
                }
            ),
            "@image-1.png"
        );
        assert_eq!(
            label(
                2,
                &Attachment::Document {
                    mime: "application/pdf".into(),
                    filename: "report.pdf".into(),
                    data: vec![1],
                }
            ),
            "[Document #2]"
        );
        assert_eq!(
            label(
                3,
                &Attachment::Text {
                    filename: "notes.txt".into(),
                    content: "hi".into(),
                }
            ),
            "[Text #3]"
        );
    }
}
