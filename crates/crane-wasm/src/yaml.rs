//! Multi-document YAML syntax validation with positioned diagnostics.

use serde::{Deserialize, Serialize};
use serde_yaml_ng::Value;

/// One problem found in the input. `line` and `column` are 1-based (0 when unknown).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    /// 0-based index of the YAML document (`---` separated) that failed.
    pub document: usize,
    pub line: usize,
    pub column: usize,
    pub severity: &'static str,
    pub message: String,
}

/// Validation result returned to the editor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    pub ok: bool,
    /// Documents parsed successfully before the first error (or in total when `ok`).
    pub documents: usize,
    pub diagnostics: Vec<Diagnostic>,
}

/// Parses every document in `text` and reports syntax errors with their position.
///
/// The YAML parser cannot resynchronise after a syntax error, so at most one error
/// diagnostic is reported (the first one).
pub fn validate(text: &str) -> Report {
    let mut documents = 0;
    let mut diagnostics = Vec::new();
    for (index, document) in serde_yaml_ng::Deserializer::from_str(text).enumerate() {
        match Value::deserialize(document) {
            Ok(_) => documents += 1,
            Err(err) => {
                let (line, column) = err.location().map_or((0, 0), |l| (l.line(), l.column()));
                diagnostics.push(Diagnostic {
                    document: index,
                    line,
                    column,
                    severity: "error",
                    message: err.to_string(),
                });
                break;
            }
        }
    }
    Report { ok: diagnostics.is_empty(), documents, diagnostics }
}

/// [`validate`] serialised as JSON (the shape crossing the WASM boundary).
pub fn validate_json(text: &str) -> String {
    // Serialising a struct of strings and integers cannot fail.
    serde_json::to_string(&validate(text))
        .unwrap_or_else(|_| String::from(r#"{"ok":false,"documents":0,"diagnostics":[]}"#))
}

/// Converts a JSON document to YAML (for read-only YAML views of API objects).
/// Object keys come out sorted (apiVersion, kind, metadata, spec, status for Kubernetes objects).
pub fn json_to_yaml(json: &str) -> Result<String, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    serde_yaml_ng::to_string(&value).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_multi_document_yaml() {
        let report = validate("a: 1\n---\nkind: Pod\nmetadata:\n  name: x\n---\n- 1\n- 2\n");
        assert!(report.ok, "{report:?}");
        assert_eq!(report.documents, 3);
    }

    #[test]
    fn empty_input_is_valid() {
        let report = validate("");
        assert!(report.ok);
    }

    #[test]
    fn reports_position_of_syntax_error() {
        let report = validate("ok: 1\n---\nkey: value\n  bad: indent\n");
        assert!(!report.ok);
        assert_eq!(report.documents, 1);
        let d = &report.diagnostics[0];
        assert_eq!(d.document, 1);
        assert_eq!(d.line, 4, "{d:?}");
        assert!(d.column > 0);
        assert!(!d.message.is_empty());
    }

    #[test]
    fn reports_unclosed_flow_sequence() {
        let report = validate("items: [1, 2\n");
        assert!(!report.ok);
        assert!(report.diagnostics[0].line >= 1);
    }

    #[test]
    fn json_shape() {
        let json = validate_json("a: [\n");
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["ok"], false);
        assert_eq!(v["diagnostics"][0]["severity"], "error");
        assert!(validate_json("a: 1").starts_with(r#"{"ok":true"#));
    }

    #[test]
    fn converts_json_to_yaml() {
        let yaml = json_to_yaml(r#"{"kind":"Pod","metadata":{"name":"web","labels":{"app":"x"}},"spec":{"containers":[{"name":"c","ports":[80]}]}}"#)
            .expect("valid json");
        assert!(yaml.starts_with("kind: Pod\nmetadata:\n  labels:\n    app: x\n  name: web\n"), "{yaml}");
        assert!(yaml.contains("- name: c"), "{yaml}");
        assert!(validate(&yaml).ok);
    }

    #[test]
    fn json_to_yaml_reports_invalid_json() {
        assert!(json_to_yaml("{").is_err());
    }
}
