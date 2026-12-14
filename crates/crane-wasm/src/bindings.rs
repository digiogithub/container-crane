//! Thin `wasm-bindgen` layer over the pure modules. Plain data only crosses the
//! boundary: strings, `Uint32Array`/`Uint8Array` and string arrays.

use wasm_bindgen::prelude::*;

use crate::logs::{self, Level};
use crate::stream::{Framing, StreamDecoder};

/// Log line buffer used by the log viewer worker.
#[wasm_bindgen(js_name = LogBuffer)]
pub struct JsLogBuffer {
    inner: logs::LogBuffer,
}

#[wasm_bindgen(js_class = LogBuffer)]
impl JsLogBuffer {
    #[wasm_bindgen(constructor)]
    pub fn new(max_lines: u32) -> JsLogBuffer {
        JsLogBuffer { inner: logs::LogBuffer::new(max_lines as usize) }
    }

    /// Appends a text chunk; returns the number of complete lines added.
    pub fn push(&mut self, chunk: &str) -> u32 {
        self.inner.push(chunk) as u32
    }

    /// Commits the pending partial line; returns whether a line was added.
    pub fn flush(&mut self) -> bool {
        self.inner.flush()
    }

    pub fn len(&self) -> u32 {
        self.inner.len() as u32
    }

    #[wasm_bindgen(js_name = isEmpty)]
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    /// Lines evicted so far (as a JS number; exact up to 2^53).
    pub fn dropped(&self) -> f64 {
        self.inner.dropped() as f64
    }

    pub fn clear(&mut self) {
        self.inner.clear();
    }

    /// Indices of matching lines. Throws on an invalid regular expression.
    pub fn filter(&self, query: &str, is_regex: bool, case_sensitive: bool) -> Result<Vec<u32>, JsError> {
        self.inner.filter(query, is_regex, case_sensitive).map_err(|e| JsError::new(&e.to_string()))
    }

    /// Indices of lines at `level` (`error`/`warn`/`info`/`debug`) or more severe.
    /// An empty or unknown level returns every line.
    #[wasm_bindgen(js_name = filterLevel)]
    pub fn filter_level(&self, level: &str) -> Vec<u32> {
        match Level::parse(level) {
            Some(min) => self.inner.filter_level(min),
            None => (0..self.inner.len() as u32).collect(),
        }
    }

    /// Text and level filter in one pass. Throws on an invalid regular expression.
    pub fn search(&self, query: &str, is_regex: bool, case_sensitive: bool, level: &str) -> Result<Vec<u32>, JsError> {
        self.inner
            .search(query, is_regex, case_sensitive, Level::parse(level))
            .map_err(|e| JsError::new(&e.to_string()))
    }

    /// [`search`](Self::search) over the lines from `start` on (indices stay absolute).
    #[wasm_bindgen(js_name = searchFrom)]
    pub fn search_from(
        &self,
        query: &str,
        is_regex: bool,
        case_sensitive: bool,
        level: &str,
        start: u32,
    ) -> Result<Vec<u32>, JsError> {
        self.inner
            .search_from(query, is_regex, case_sensitive, Level::parse(level), start as usize)
            .map_err(|e| JsError::new(&e.to_string()))
    }

    /// Raw lines (ANSI codes kept) in `start..end`.
    pub fn lines(&self, start: u32, end: u32) -> Vec<String> {
        self.inner.lines(start as usize, end as usize, false)
    }

    /// ANSI-stripped lines in `start..end`.
    #[wasm_bindgen(js_name = linesPlain)]
    pub fn lines_plain(&self, start: u32, end: u32) -> Vec<String> {
        self.inner.lines(start as usize, end as usize, true)
    }

    /// Lines at the given indices (e.g. a visible window of filter results).
    #[wasm_bindgen(js_name = linesAt)]
    pub fn lines_at(&self, indices: &[u32], plain: bool) -> Vec<String> {
        self.inner.lines_at(indices, plain)
    }

    /// Levels at the given indices: 0 unknown, 1 debug, 2 info, 3 warn, 4 error.
    #[wasm_bindgen(js_name = levelsAt)]
    pub fn levels_at(&self, indices: &[u32]) -> Vec<u8> {
        self.inner.levels_at(indices)
    }
}

/// Validates multi-document YAML; returns `{ok, documents, diagnostics:[{document,line,column,severity,message}]}` as JSON.
#[wasm_bindgen(js_name = yamlValidate)]
pub fn yaml_validate(text: &str) -> String {
    crate::yaml::validate_json(text)
}

/// Converts JSON text to YAML. Throws on invalid JSON.
#[wasm_bindgen(js_name = jsonToYaml)]
pub fn json_to_yaml(json: &str) -> Result<String, JsError> {
    crate::yaml::json_to_yaml(json).map_err(|e| JsError::new(&e))
}

/// Parses multi-document YAML into a JSON array of the documents. Throws on invalid YAML.
#[wasm_bindgen(js_name = yamlToJson)]
pub fn yaml_to_json(text: &str) -> Result<String, JsError> {
    crate::manifest::yaml_to_json(text).map_err(|e| JsError::new(&e))
}

/// Line diff of two Kubernetes objects given as JSON text (`null` for a missing side),
/// after removing server-managed fields and masking Secret values. `context` lines are
/// kept around changes; a negative value keeps every line. Returns
/// `{rows:[{k,o,n,s}], added, removed, oldLines, newLines}` as JSON.
#[wasm_bindgen(js_name = manifestDiff)]
pub fn manifest_diff(left: &str, right: &str, context: i32) -> Result<String, JsError> {
    let context = usize::try_from(context).ok();
    crate::manifest::diff_objects_json(left, right, context).map_err(|e| JsError::new(&e))
}

/// Strips ANSI escape sequences.
#[wasm_bindgen(js_name = stripAnsi)]
pub fn strip_ansi(text: &str) -> String {
    crate::ansi::strip(text)
}

/// Level of a single line (`error`, `warn`, `info`, `debug` or empty).
#[wasm_bindgen(js_name = detectLevel)]
pub fn detect_level(line: &str) -> String {
    logs::detect_level(&crate::ansi::strip(line)).as_str().to_owned()
}

/// Incremental decoder of streamed log bytes (Docker multiplexed frames, UTF-8 split
/// across chunks). `framing`: `auto`, `raw` or `docker`.
#[wasm_bindgen(js_name = StreamDecoder)]
pub struct JsStreamDecoder {
    inner: StreamDecoder,
}

#[wasm_bindgen(js_class = StreamDecoder)]
impl JsStreamDecoder {
    #[wasm_bindgen(constructor)]
    pub fn new(framing: &str) -> JsStreamDecoder {
        JsStreamDecoder { inner: StreamDecoder::new(Framing::parse(framing)) }
    }

    /// Decodes a chunk; returns the complete text so far.
    pub fn push(&mut self, chunk: &[u8]) -> String {
        self.inner.push(chunk)
    }

    /// Ends the stream and returns any held-back text.
    pub fn finish(&mut self) -> String {
        self.inner.finish()
    }

    /// `auto` (not decided yet), `raw` or `docker`.
    pub fn framing(&self) -> String {
        self.inner.framing().as_str().to_owned()
    }
}
