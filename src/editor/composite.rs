use super::*;
use std::collections::HashMap;

type Fields = HashMap<String, String>;

pub(crate) struct Templates {
    formulas: Vec<(String, String)>,
    stored: Vec<custom::Column>,
}
impl Templates {
    pub fn load(db: &Connection) -> Result<Self> {
        let formulas=db.prepare("SELECT name,label,display FROM custom_columns WHERE datatype='composite' AND NOT mark_for_delete ORDER BY name")?
            .query_map([],|r|{
                let config:serde_json::Value=serde_json::from_str(&r.get::<_,String>(2)?).unwrap_or_default();
                Ok((format!("{} (#{})",r.get::<_,String>(0)?,r.get::<_,String>(1)?),config["composite_template"].as_str().unwrap_or_default().to_owned()))
            })?.collect::<rusqlite::Result<Vec<_>>>()?;
        let stored = if formulas.is_empty() {
            vec![]
        } else {
            custom::stored(db, false)?
                .into_iter()
                .filter(|c| {
                    let key = format!("{{#{}", c.label);
                    formulas.iter().any(|(_, template)| template.contains(&key))
                })
                .collect()
        };
        Ok(Self { formulas, stored })
    }
    pub fn evaluate(&mut self, db: &Connection, id: i64) -> Result<Vec<(String, Result<String>)>> {
        if self.formulas.is_empty() {
            return Ok(vec![]);
        }
        let m = read(db, id)?;
        let mut values = fields(&m, id, &formats::list(db, id)?);
        for c in &mut self.stored {
            c.load(db, id)?;
            values.insert(format!("#{}", c.label), c.value.clone());
        }
        Ok(self
            .formulas
            .iter()
            .map(|(name, template)| (name.clone(), render(template, &values)))
            .collect())
    }
}

fn fields(m: &Metadata, id: i64, formats: &[String]) -> Fields {
    [
        ("id", id.to_string()),
        ("title", m.title.clone()),
        ("authors", m.authors.clone()),
        ("author_sort", m.author_sort.clone()),
        ("tags", m.tags.clone()),
        ("publisher", m.publisher.clone()),
        ("series", m.series.clone()),
        (
            "series_index",
            if m.series.is_empty() {
                String::new()
            } else {
                m.index.clone()
            },
        ),
        (
            "rating",
            if m.rating == 0 {
                String::new()
            } else {
                (m.rating as f64 / 2.).to_string()
            },
        ),
        ("isbn", m.isbn.clone()),
        ("comments", m.comments.clone()),
        ("formats", formats.join(", ")),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v))
    .collect()
}

pub(super) fn validate(db: &Connection, template: &str) -> Result<()> {
    let mut values = fields(&Metadata::default(), 0, &[]);
    for c in custom::stored(db, false)? {
        values.insert(format!("#{}", c.label), String::new());
    }
    render(template, &values)?;
    Ok(())
}

fn render(mut input: &str, values: &Fields) -> Result<String> {
    let start = input.trim_start();
    ensure!(
        !start.is_empty() && !start.starts_with("program:") && !start.starts_with("python:"),
        "Missing or unsupported template"
    );
    let mut out = String::new();
    while let Some(i) = input.find(['{', '}']) {
        out.push_str(&input[..i]);
        input = &input[i..];
        if input.starts_with("{{") || input.starts_with("}}") {
            out.push_str(&input[..1]);
            input = &input[2..];
            continue;
        }
        let (expr, rest) = input
            .strip_prefix('{')
            .and_then(|s| s.split_once('}'))
            .context("Unmatched template brace")?;
        input = rest;
        let (key, spec) = expr.split_once(':').unwrap_or((expr, ""));
        let mut parts = spec.split('|');
        let op = parts.next().unwrap();
        let (prefix, suffix) = match (parts.next(), parts.next(), parts.next()) {
            (None, None, None) => ("", ""),
            (Some(a), Some(b), None) => (a, b),
            _ => anyhow::bail!("Use |prefix|suffix"),
        };
        let value = values
            .get(key)
            .with_context(|| format!("Unsupported field {key}"))?;
        let result = match op {
            "" => value.clone(),
            "uppercase()" => value.to_uppercase(),
            "lowercase()" => value.to_lowercase(),
            _ => anyhow::bail!("Unsupported template operation {op}"),
        };
        if !result.is_empty() {
            out.push_str(prefix);
            out.push_str(&result);
            out.push_str(suffix);
        }
        ensure!(out.len() <= 1024 * 1024, "Calculated value too large");
    }
    out.push_str(input);
    Ok(out)
}
