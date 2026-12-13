//! Shared pretty JSON for configuration files. Keep numbers as tokens until output.
use anyhow::{Result, ensure};
use jsonc_parser::JsonValue;
use serde_json::ser::{Formatter, PrettyFormatter};

#[derive(Clone, Copy)]
pub(crate) enum Syntax {
    Json,
    Jsonc,
}

pub(crate) fn pretty(value: JsonValue<'_>, syntax: Syntax) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    write_value(value, syntax, &mut out, &mut PrettyFormatter::new())?;
    out.push(b'\n');
    Ok(out)
}

fn write_value(
    value: JsonValue<'_>,
    syntax: Syntax,
    out: &mut Vec<u8>,
    fmt: &mut PrettyFormatter<'_>,
) -> Result<()> {
    match value {
        JsonValue::Object(object) => {
            let mut entries: Vec<_> = object.into_iter().collect();
            entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            fmt.begin_object(out)?;
            for (index, (key, value)) in entries.into_iter().enumerate() {
                fmt.begin_object_key(out, index == 0)?;
                serde_json::to_writer(&mut *out, &key)?;
                fmt.end_object_key(out)?;
                fmt.begin_object_value(out)?;
                write_value(value, syntax, out, fmt)?;
                fmt.end_object_value(out)?;
            }
            fmt.end_object(out)?;
        }
        JsonValue::Array(array) => {
            fmt.begin_array(out)?;
            for (index, value) in array.into_iter().enumerate() {
                fmt.begin_array_value(out, index == 0)?;
                write_value(value, syntax, out, fmt)?;
                fmt.end_array_value(out)?;
            }
            fmt.end_array(out)?;
        }
        JsonValue::String(s) => serde_json::to_writer(out, &s)?,
        JsonValue::Boolean(b) => fmt.write_bool(out, b)?,
        JsonValue::Null => fmt.write_null(out)?,
        // The JSONC transform historically parsed integer -0 as i64, while
        // strict JSON receipts use serde_json's floating-point -0.0.
        JsonValue::Number("-0") if matches!(syntax, Syntax::Jsonc) => fmt.write_i64(out, 0)?,
        JsonValue::Number(raw) => fmt.write_number_str(out, &number(raw)?)?,
    }
    Ok(())
}

// Keep the previous serializer's decimal spelling (and thus existing receipts)
// only when it represents the exact same decimal. A float comparison cannot
// distinguish adjacent integers above u64::MAX or long fractional parts.
fn number(raw: &str) -> Result<String> {
    let raw = raw.strip_prefix('+').unwrap_or(raw);
    if raw.contains(['x', 'X']) {
        // The JSON5 parser already bounds hexadecimal input to i64/u64.
        let n = jsonc_parser::parse_to_serde_value::<serde_json::Number>(raw, &Default::default())?;
        return Ok(n.to_string());
    }
    let float = raw.parse::<f64>()?;
    ensure!(float.is_finite(), "number is out of range");
    if !raw.contains(['.', 'e', 'E']) && raw != "-0" {
        return Ok(raw.to_owned());
    }
    let rendered = serde_json::to_string(&float)?;
    if let Some(exact) = decimal_parts(raw)
        && Some(exact) == decimal_parts(&rendered)
    {
        return Ok(rendered);
    }
    // JSON5 permits omitted digits on either side of a decimal point.
    let mut result = raw.to_owned();
    let start = usize::from(raw.starts_with('-'));
    if raw[start..].starts_with('.') {
        result.insert(start, '0');
    }
    if let Some(dot) = result.find('.')
        && !result
            .as_bytes()
            .get(dot + 1)
            .is_some_and(u8::is_ascii_digit)
    {
        result.insert(dot + 1, '0');
    }
    Ok(result)
}

// Both operands already have the same sign. Compare significant digits and
// power of ten without expanding large exponents or rounding through f64.
fn decimal_parts(raw: &str) -> Option<(String, i64)> {
    let raw = raw.trim_start_matches('-');
    let (mantissa, exponent) = raw.split_once(['e', 'E']).unwrap_or((raw, "0"));
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{whole}{fraction}");
    let significant = digits.trim_end_matches('0');
    if significant.is_empty() {
        return Some((String::new(), 0));
    }
    let scale = (whole.len() as i64) - (significant.len() as i64);
    Some((
        significant.trim_start_matches('0').to_owned(),
        exponent.parse::<i64>().ok()?.checked_add(scale)?,
    ))
}
