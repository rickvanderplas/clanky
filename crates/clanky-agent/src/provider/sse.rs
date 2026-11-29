//! Minimal server-sent events reader for streaming model responses.

use super::ProviderError;
use std::io::BufRead;

pub(crate) struct SseEvent {
    pub data: String,
}

/// Calls `f` for every event in `reader` until the stream ends or `f` returns `Ok(false)`.
pub(crate) fn for_each_event(
    reader: impl BufRead,
    mut f: impl FnMut(SseEvent) -> Result<bool, ProviderError>,
) -> Result<(), ProviderError> {
    let mut data = String::new();
    for line in reader.lines() {
        let line = line.map_err(|e| ProviderError(format!("stream interrupted: {e}")))?;
        let line = line.strip_suffix('\r').unwrap_or(&line);
        if line.is_empty() {
            if !data.is_empty() {
                let ev = SseEvent {
                    data: std::mem::take(&mut data),
                };
                if !f(ev)? {
                    return Ok(());
                }
            }
            continue;
        }
        if line.starts_with(':') {
            continue;
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        if field == "data" {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(value);
        }
    }
    if !data.is_empty() {
        f(SseEvent { data })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_events_and_joins_data_lines() {
        let input = ": comment\nevent: a\ndata: 1\ndata: 2\n\ndata: x\r\n\r\ndata: tail";
        let mut seen = Vec::new();
        for_each_event(input.as_bytes(), |e| {
            seen.push(e.data);
            Ok(true)
        })
        .unwrap();
        assert_eq!(seen, ["1\n2", "x", "tail"]);
    }
}
