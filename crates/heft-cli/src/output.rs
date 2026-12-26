use anyhow::Result;
use serde_json::{Map, Value};
use std::collections::BTreeSet;

pub(crate) fn emit(value: &Value, json: bool) -> Result<()> {
    if json {
        out!("{value}");
    } else {
        out!("{}", toon_format::encode_default(&tabular(value.clone()))?);
    }
    Ok(())
}

fn tabular(value: Value) -> Value {
    match value {
        Value::Object(fields) => {
            Value::Object(fields.into_iter().map(|(k, v)| (k, tabular(v))).collect())
        }
        Value::Array(items) => {
            let rows: Option<Vec<Map<String, Value>>> =
                items.iter().map(|item| item.as_object().cloned()).collect();
            rows.map_or(Value::Array(items), |rows| Value::Array(flat_rows(rows)))
        }
        scalar => scalar,
    }
}

fn flat_rows(mut rows: Vec<Map<String, Value>>) -> Vec<Value> {
    let columns: BTreeSet<String> = rows.iter().flat_map(|row| row.keys().cloned()).collect();
    for column in columns {
        let shapes: BTreeSet<Option<Vec<String>>> = rows
            .iter()
            .map(|row| table_shape(row.get(&column)))
            .collect();
        let fits_table = shapes.len() == 1 && !shapes.contains(&None);
        for row in &mut rows {
            let cell = row.entry(column.clone()).or_insert(Value::Null);
            if !fits_table {
                *cell = inline(cell.take());
            }
        }
    }
    rows.into_iter().map(Value::Object).collect()
}

fn table_shape(cell: Option<&Value>) -> Option<Vec<String>> {
    match cell {
        Some(Value::Object(fields)) => (!fields.is_empty()
            && fields.values().all(|v| !v.is_object() && !v.is_array()))
        .then(|| fields.keys().cloned().collect()),
        Some(Value::Array(_)) => None,
        _ => Some(Vec::new()),
    }
}

fn inline(value: Value) -> Value {
    let word = |value: &Value| match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    match value {
        Value::Object(fields) => Value::String(
            fields
                .iter()
                .map(|(name, value)| format!("{name}={}", word(value)))
                .collect::<Vec<_>>()
                .join("; "),
        ),
        Value::Array(items) => Value::String(items.iter().map(word).collect::<Vec<_>>().join("; ")),
        scalar => scalar,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn toon(value: Value) -> String {
        toon_format::encode_default(&tabular(value)).unwrap()
    }

    #[test]
    fn uneven_rows_still_become_one_table() {
        let text = toon(json!({"gaps": [
            {"path": "/a b", "missing": ["Tool", "Care"], "marks": {"Care": "Review"}},
            {"path": "/c", "missing": [], "marks": {}, "note": "x"},
        ]}));
        assert_eq!(text.lines().count(), 3, "{text}");
        assert!(text.starts_with("gaps[2]{"), "{text}");
        assert!(text.contains("Tool; Care"), "{text}");
        assert!(text.contains("Care=Review"), "{text}");
    }

    #[test]
    fn uniform_nested_columns_keep_their_fields() {
        let text = toon(json!([
            {"dimension": "Tool", "gap": {"path": "/a", "bytes": 5}},
            {"dimension": "Care", "gap": {"path": "/b", "bytes": 6}},
        ]));
        assert!(text.contains("/a"), "{text}");
        assert!(!text.contains("path=/a"), "{text}");
    }
}
