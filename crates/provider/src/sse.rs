//! Parse Server-Sent Events from fragmented HTTP streams.

use crate::ProviderStream;
use futures_util::{stream, Stream, StreamExt};
use nonius_protocol::{NoniusError, Result, StreamEvent};
use std::{collections::VecDeque, fmt::Display};
use tokio_util::sync::CancellationToken;

const MAX_SSE_LINE_BYTES: usize = 1024 * 1024;
const MAX_SSE_EVENT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

#[derive(Default)]
pub(super) struct SseDecoder {
    buffer: Vec<u8>,
    event: Option<String>,
    data: Option<Vec<String>>,
    data_bytes: usize,
}

impl SseDecoder {
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<SseEvent>> {
        self.buffer.extend_from_slice(chunk);
        let mut events = Vec::new();
        while let Some(newline) = self.buffer.iter().position(|byte| *byte == b'\n') {
            if newline > MAX_SSE_LINE_BYTES {
                return Err(NoniusError::Provider(
                    "SSE line exceeds the size limit".into(),
                ));
            }
            let mut line = self.buffer.drain(..=newline).collect::<Vec<_>>();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if let Some(event) = self.process_line(&line)? {
                events.push(event);
            }
        }
        if self.buffer.len() > MAX_SSE_LINE_BYTES {
            return Err(NoniusError::Provider(
                "SSE line exceeds the size limit".into(),
            ));
        }
        Ok(events)
    }

    pub fn finish(&mut self) -> Result<Vec<SseEvent>> {
        let mut events = Vec::new();
        if !self.buffer.is_empty() {
            let line = std::mem::take(&mut self.buffer);
            if let Some(event) = self.process_line(&line)? {
                events.push(event);
            }
        }
        if let Some(event) = self.dispatch() {
            events.push(event);
        }
        Ok(events)
    }

    fn process_line(&mut self, bytes: &[u8]) -> Result<Option<SseEvent>> {
        let line = std::str::from_utf8(bytes)
            .map_err(|error| NoniusError::Provider(format!("SSE is not valid UTF-8: {error}")))?;
        if line.is_empty() {
            return Ok(self.dispatch());
        }
        if line.starts_with(':') {
            return Ok(None);
        }

        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => self.event = Some(value.to_owned()),
            "data" => {
                self.data_bytes = self.data_bytes.saturating_add(value.len());
                if self.data_bytes > MAX_SSE_EVENT_BYTES {
                    return Err(NoniusError::Provider(
                        "SSE event exceeds the size limit".into(),
                    ));
                }
                self.data
                    .get_or_insert_with(Vec::new)
                    .push(value.to_owned());
            }
            _ => {}
        }
        Ok(None)
    }

    fn dispatch(&mut self) -> Option<SseEvent> {
        let data = self.data.take();
        let event = self.event.take();
        self.data_bytes = 0;
        let data = data?;
        let event = SseEvent {
            event,
            data: data.join("\n"),
        };
        Some(event)
    }
}

struct SseStreamState<S, F> {
    source: S,
    decoder: SseDecoder,
    parser: F,
    cancel: CancellationToken,
    queued: VecDeque<Result<StreamEvent>>,
    finished: bool,
}

pub(super) fn provider_stream<S, B, E, F>(
    source: S,
    cancel: CancellationToken,
    parser: F,
) -> ProviderStream
where
    S: Stream<Item = std::result::Result<B, E>> + Send + Unpin + 'static,
    B: AsRef<[u8]> + Send + 'static,
    E: Display + Send + 'static,
    F: FnMut(SseEvent) -> Result<Vec<StreamEvent>> + Send + 'static,
{
    let state = SseStreamState {
        source,
        decoder: SseDecoder::default(),
        parser,
        cancel,
        queued: VecDeque::new(),
        finished: false,
    };

    Box::pin(stream::unfold(state, |mut state| async move {
        loop {
            if !state.finished && state.cancel.is_cancelled() {
                state.finished = true;
                return Some((Err(NoniusError::Cancelled), state));
            }
            if let Some(event) = state.queued.pop_front() {
                return Some((event, state));
            }
            if state.finished {
                return None;
            }

            let cancel = state.cancel.clone();
            tokio::select! {
                _ = cancel.cancelled() => {
                    state.finished = true;
                    return Some((Err(NoniusError::Cancelled), state));
                }
                item = state.source.next() => {
                    match item {
                        Some(Ok(chunk)) => match state.decoder.push(chunk.as_ref()) {
                            Ok(events) => parse_events(&mut state, events),
                            Err(error) => {
                                state.finished = true;
                                state.queued.push_back(Err(error));
                            }
                        },
                        Some(Err(error)) => {
                            state.finished = true;
                            state.queued.push_back(Err(NoniusError::Network(error.to_string())));
                        }
                        None => {
                            state.finished = true;
                            match state.decoder.finish() {
                                Ok(events) => parse_events(&mut state, events),
                                Err(error) => state.queued.push_back(Err(error)),
                            }
                        }
                    }
                }
            }
        }
    }))
}

fn parse_events<S, F>(state: &mut SseStreamState<S, F>, events: Vec<SseEvent>)
where
    F: FnMut(SseEvent) -> Result<Vec<StreamEvent>>,
{
    for event in events {
        match (state.parser)(event) {
            Ok(events) => state.queued.extend(events.into_iter().map(Ok)),
            Err(error) => {
                state.queued.push_back(Err(error));
                state.finished = true;
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;

    #[test]
    fn decodes_chunk_boundaries_comments_and_multiline_data() {
        let mut decoder = SseDecoder::default();
        assert!(decoder.push(b": keepalive\n").unwrap().is_empty());
        assert!(decoder.push(b"event: message\n").unwrap().is_empty());
        assert!(decoder.push(b"data: {\"text\":\n").unwrap().is_empty());
        let events = decoder.push(b"data: \"hello\"}\r\n\r\n").unwrap();

        assert_eq!(
            events,
            [SseEvent {
                event: Some("message".into()),
                data: "{\"text\":\n\"hello\"}".into(),
            }]
        );
    }

    #[test]
    fn finishes_an_event_without_a_trailing_blank_line() {
        let mut decoder = SseDecoder::default();
        decoder.push(b"data: [DONE]").unwrap();
        assert_eq!(
            decoder.finish().unwrap(),
            [SseEvent {
                event: None,
                data: "[DONE]".into(),
            }]
        );
    }

    #[test]
    fn rejects_unbounded_sse_lines_and_events() {
        let mut line_decoder = SseDecoder::default();
        assert!(matches!(
            line_decoder.push(&vec![b'x'; MAX_SSE_LINE_BYTES + 1]),
            Err(NoniusError::Provider(_))
        ));

        let mut event_decoder = SseDecoder::default();
        let data_line = format!("data: {}\n", "x".repeat(MAX_SSE_EVENT_BYTES));
        assert!(matches!(
            event_decoder.push(data_line.as_bytes()),
            Err(NoniusError::Provider(_))
        ));
    }

    #[tokio::test]
    async fn cancellation_and_invalid_utf8_are_reported() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        let mut stream = provider_stream(
            stream::iter([Ok::<_, std::io::Error>(b"data: x\n\n".to_vec())]),
            cancel,
            |_| Ok(Vec::new()),
        );
        assert_eq!(stream.next().await, Some(Err(NoniusError::Cancelled)));

        let mut decoder = SseDecoder::default();
        assert!(matches!(
            decoder.push(b"data: \xff\n\n"),
            Err(NoniusError::Provider(_))
        ));
    }

    #[tokio::test]
    async fn streams_split_sse_fixture_through_provider_parser() {
        let chunks = [
            b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}]}\n\n"
                .to_vec(),
            b"data: [DONE]\n\n".to_vec(),
        ];
        let stream = provider_stream(
            stream::iter(chunks.into_iter().map(Ok::<_, std::io::Error>)),
            CancellationToken::new(),
            crate::openai::parse_event,
        );
        let events = stream.collect::<Vec<_>>().await;
        assert_eq!(
            events,
            [
                Ok(StreamEvent::TextDelta { text: "hi".into() }),
                Ok(StreamEvent::Finished { reason: None }),
            ]
        );
    }
}
