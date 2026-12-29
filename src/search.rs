use crate::library::BookRow;

#[derive(Debug, Clone, PartialEq)]
enum Token {
    LParen,
    RParen,
    And,
    Or,
    Not,
    Term(String),
}

#[derive(Debug, Clone)]
pub enum Expr {
    All,
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Text(String),
    Field { field: String, value: String },
}

pub fn quote_value(v: &str) -> String {
    if v.chars()
        .any(|c| c.is_whitespace() || matches!(c, '(' | ')' | '"'))
    {
        format!("\"{}\"", v.replace('"', "\\\""))
    } else {
        v.to_string()
    }
}

pub fn parse(query: &str) -> Expr {
    let tokens = tokenize(query);
    if tokens.is_empty() {
        return Expr::All;
    }
    let mut pos = 0;
    let expr = parse_or(&tokens, &mut pos);
    expr.unwrap_or(Expr::All)
}

fn tokenize(input: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        match chars[i] {
            '(' => {
                out.push(Token::LParen);
                i += 1;
            }
            ')' => {
                out.push(Token::RParen);
                i += 1;
            }
            '-' if i + 1 < chars.len() && !chars[i + 1].is_whitespace() => {
                out.push(Token::Not);
                i += 1;
            }
            '"' => {
                i += 1;
                let mut s = String::new();
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' && i + 1 < chars.len() {
                        i += 1;
                    }
                    s.push(chars[i]);
                    i += 1;
                }
                if i < chars.len() && chars[i] == '"' {
                    i += 1;
                }
                if !s.is_empty() {
                    out.push(Token::Term(s));
                }
            }
            _ => {
                let mut s = String::new();
                while i < chars.len() && !chars[i].is_whitespace() && !matches!(chars[i], '(' | ')')
                {
                    if chars[i] == '"' {
                        i += 1;
                        while i < chars.len() && chars[i] != '"' {
                            if chars[i] == '\\' && i + 1 < chars.len() {
                                i += 1;
                            }
                            s.push(chars[i]);
                            i += 1;
                        }
                        if i < chars.len() && chars[i] == '"' {
                            i += 1;
                        }
                    } else {
                        s.push(chars[i]);
                        i += 1;
                    }
                }
                if s.eq_ignore_ascii_case("and") {
                    out.push(Token::And);
                } else if s.eq_ignore_ascii_case("or") {
                    out.push(Token::Or);
                } else if s.eq_ignore_ascii_case("not") {
                    out.push(Token::Not);
                } else if !s.is_empty() {
                    out.push(Token::Term(s));
                }
            }
        }
    }
    out
}

fn parse_or(tokens: &[Token], pos: &mut usize) -> Option<Expr> {
    let mut left = parse_and(tokens, pos)?;
    while *pos < tokens.len() && tokens[*pos] == Token::Or {
        *pos += 1;
        if let Some(right) = parse_and(tokens, pos) {
            left = Expr::Or(Box::new(left), Box::new(right));
        }
    }
    Some(left)
}

fn parse_and(tokens: &[Token], pos: &mut usize) -> Option<Expr> {
    let mut left = parse_not(tokens, pos)?;
    while *pos < tokens.len() {
        match tokens[*pos] {
            Token::And => {
                *pos += 1;
                if let Some(right) = parse_not(tokens, pos) {
                    left = Expr::And(Box::new(left), Box::new(right));
                }
            }
            Token::Or | Token::RParen => break,
            _ => {
                if let Some(right) = parse_not(tokens, pos) {
                    left = Expr::And(Box::new(left), Box::new(right));
                } else {
                    break;
                }
            }
        }
    }
    Some(left)
}

fn parse_not(tokens: &[Token], pos: &mut usize) -> Option<Expr> {
    if *pos < tokens.len() && tokens[*pos] == Token::Not {
        *pos += 1;
        return parse_not(tokens, pos).map(|e| Expr::Not(Box::new(e)));
    }
    parse_primary(tokens, pos)
}

fn parse_primary(tokens: &[Token], pos: &mut usize) -> Option<Expr> {
    if *pos >= tokens.len() {
        return None;
    }
    match &tokens[*pos] {
        Token::LParen => {
            *pos += 1;
            let inner = parse_or(tokens, pos);
            if *pos < tokens.len() && tokens[*pos] == Token::RParen {
                *pos += 1;
            }
            inner
        }
        Token::Term(t) => {
            *pos += 1;
            Some(term_to_expr(t))
        }
        Token::RParen | Token::And | Token::Or | Token::Not => {
            *pos += 1;
            None
        }
    }
}

fn is_field_name(name: &str) -> bool {
    if name.starts_with('#') && name.len() > 1 {
        return name[1..]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_');
    }
    matches!(
        name,
        "title"
            | "author"
            | "authors"
            | "tag"
            | "tags"
            | "series"
            | "publisher"
            | "format"
            | "formats"
            | "rating"
            | "isbn"
            | "identifier"
            | "identifiers"
            | "comment"
            | "comments"
            | "cover"
            | "id"
            | "size"
            | "date"
            | "timestamp"
            | "pubdate"
    )
}

fn term_to_expr(term: &str) -> Expr {
    if let Some((left, right)) = term.split_once(':') {
        let field = left.to_ascii_lowercase();
        if is_field_name(&field) && !right.is_empty() {
            return Expr::Field {
                field,
                value: right.to_string(),
            };
        }
    }
    Expr::Text(term.to_lowercase())
}

impl Expr {
    pub fn matches(&self, book: &BookRow) -> bool {
        match self {
            Expr::All => true,
            Expr::And(a, b) => a.matches(book) && b.matches(book),
            Expr::Or(a, b) => a.matches(book) || b.matches(book),
            Expr::Not(a) => !a.matches(book),
            Expr::Text(t) => book.search.contains(t.as_str()),
            Expr::Field { field, value } => match_field(book, field, value),
        }
    }
}

fn match_text(haystack: &str, needle: &str) -> bool {
    if needle.eq_ignore_ascii_case("true") {
        return !haystack.trim().is_empty();
    }
    if needle.eq_ignore_ascii_case("false") {
        return haystack.trim().is_empty();
    }
    if let Some(exact) = needle.strip_prefix('=') {
        return haystack.eq_ignore_ascii_case(exact);
    }
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

fn match_list(items: &[String], needle: &str) -> bool {
    if needle.eq_ignore_ascii_case("true") {
        return !items.is_empty();
    }
    if needle.eq_ignore_ascii_case("false") {
        return items.is_empty();
    }
    if let Some(exact) = needle.strip_prefix('=') {
        return items.iter().any(|item| item.eq_ignore_ascii_case(exact));
    }
    let low = needle.to_lowercase();
    items.iter().any(|item| item.to_lowercase().contains(&low))
}

fn compare_num(actual: f64, expr: &str) -> Option<bool> {
    let (op, rest) = if let Some(r) = expr.strip_prefix(">=") {
        (">=", r)
    } else if let Some(r) = expr.strip_prefix("<=") {
        ("<=", r)
    } else if let Some(r) = expr.strip_prefix('>') {
        (">", r)
    } else if let Some(r) = expr.strip_prefix('<') {
        ("<", r)
    } else if let Some(r) = expr.strip_prefix('=') {
        ("=", r)
    } else {
        ("=", expr)
    };
    let target: f64 = rest.trim().parse().ok()?;
    Some(match op {
        ">=" => actual >= target - 1e-6,
        "<=" => actual <= target + 1e-6,
        ">" => actual > target + 1e-6,
        "<" => actual < target - 1e-6,
        _ => (actual - target).abs() < 1e-6,
    })
}

fn compare_date(actual: &str, expr: &str) -> bool {
    if expr.eq_ignore_ascii_case("true") {
        return !actual.is_empty();
    }
    if expr.eq_ignore_ascii_case("false") {
        return actual.is_empty();
    }
    if let Some(r) = expr.strip_prefix(">=") {
        return !actual.is_empty() && actual >= r;
    }
    if let Some(r) = expr.strip_prefix("<=") {
        return !actual.is_empty() && actual <= r;
    }
    if let Some(r) = expr.strip_prefix('>') {
        return !actual.is_empty() && actual > r;
    }
    if let Some(r) = expr.strip_prefix('<') {
        return !actual.is_empty() && actual < r;
    }
    match_text(actual, expr)
}

fn match_field(book: &BookRow, field: &str, value: &str) -> bool {
    match field {
        "title" => match_text(&book.title, value),
        "author" | "authors" => {
            if value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("false") {
                match_list(&book.authors_list, value)
            } else if value.starts_with('=') {
                match_list(&book.authors_list, value)
                    || match_text(&book.author, value)
                    || match_text(&book.author_sort, value)
            } else {
                match_list(&book.authors_list, value) || match_text(&book.author_sort, value)
            }
        }
        "tag" | "tags" => match_list(&book.tags_list, value),
        "series" => {
            if value.starts_with('=') {
                match_text(&book.series, value)
            } else {
                match_text(&book.series, value) || match_text(&book.series_display, value)
            }
        }
        "publisher" => match_text(&book.publisher, value),
        "format" | "formats" => {
            let fmts: Vec<String> = book.formats.iter().map(|f| f.format.clone()).collect();
            match_list(&fmts, value)
        }
        "rating" => {
            if value.eq_ignore_ascii_case("true") {
                return book.rating > 0;
            }
            if value.eq_ignore_ascii_case("false") {
                return book.rating == 0;
            }
            let stars = book.rating.clamp(0, 10) as f64 / 2.0;
            compare_num(stars, value).unwrap_or(false)
        }
        "isbn" => match_text(&book.isbn, value),
        "identifier" | "identifiers" => {
            if value.eq_ignore_ascii_case("true") {
                return !book.identifiers.is_empty();
            }
            if value.eq_ignore_ascii_case("false") {
                return book.identifiers.is_empty();
            }
            if let Some((k, v)) = value.split_once(':') {
                let k = k.trim_start_matches('=');
                book.identifiers
                    .iter()
                    .any(|(ik, iv)| ik.eq_ignore_ascii_case(k) && match_text(iv, v))
            } else {
                let low = value.trim_start_matches('=').to_lowercase();
                let exact = value.starts_with('=');
                book.identifiers.iter().any(|(ik, iv)| {
                    if exact {
                        ik.eq_ignore_ascii_case(&low) || iv.eq_ignore_ascii_case(&low)
                    } else {
                        ik.to_lowercase().contains(&low) || iv.to_lowercase().contains(&low)
                    }
                })
            }
        }
        "comment" | "comments" => match_text(&book.comments_plain, value),
        "cover" => {
            if value.eq_ignore_ascii_case("true") {
                book.has_cover
            } else if value.eq_ignore_ascii_case("false") {
                !book.has_cover
            } else {
                false
            }
        }
        "id" => compare_num(book.id as f64, value).unwrap_or(false),
        "size" => compare_num(book.size as f64 / 1_048_576.0, value).unwrap_or(false),
        "date" | "timestamp" => compare_date(&book.timestamp, value),
        "pubdate" => compare_date(&book.pubdate, value),
        custom if custom.starts_with('#') => match book.custom.get(custom) {
            Some(v) => match_text(v, value),
            None => value.eq_ignore_ascii_case("false"),
        },
        _ => book.search.contains(&value.to_lowercase()),
    }
}

pub fn and_filter(current: &str, term: &str) -> String {
    format!("({}) AND {term}", current.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::FormatFile;
    use std::{collections::HashMap, path::PathBuf};

    fn sample_book() -> BookRow {
        let mut custom = HashMap::new();
        custom.insert("#shelf".into(), "Favorites".into());
        BookRow {
            id: 42,
            title: "The Fellowship of the Ring".into(),
            title_sort: "Fellowship of the Ring, The".into(),
            author: "J. R. R. Tolkien".into(),
            author_sort: "Tolkien, J. R. R.".into(),
            authors_list: vec!["J. R. R. Tolkien".into()],
            timestamp: "2025-06-15".into(),
            pubdate: "1954-07-29".into(),
            size: 3 * 1_048_576,
            rating: 10,
            tags: "Fantasy, Classic".into(),
            tags_list: vec!["Fantasy".into(), "Classic".into()],
            series: "The Lord of the Rings".into(),
            series_index: 1.0,
            series_display: "The Lord of the Rings [1]".into(),
            publisher: "Allen & Unwin".into(),
            formats: vec![
                FormatFile {
                    format: "EPUB".into(),
                    size: 2 * 1_048_576,
                    path: PathBuf::from("book.epub"),
                },
                FormatFile {
                    format: "PDF".into(),
                    size: 3 * 1_048_576,
                    path: PathBuf::from("book.pdf"),
                },
            ],
            formats_display: "EPUB, PDF".into(),
            isbn: "9780261103573".into(),
            identifiers: vec![
                ("isbn".into(), "9780261103573".into()),
                ("goodreads".into(), "34".into()),
            ],
            comments_plain: "One Ring to rule them all.".into(),
            has_cover: true,
            dir: PathBuf::from("."),
            custom,
            search: "the fellowship of the ring j. r. r. tolkien tolkien, j. r. r. epub, pdf fantasy, classic allen & unwin the lord of the rings one ring to rule them all. isbn:9780261103573 goodreads:34 favorites".into(),
        }
    }

    #[test]
    fn calibre_search_queries() {
        let mut b = sample_book();
        assert!(!parse(&and_filter("tag:classic OR author:rowling", "format:mobi")).matches(&b));
        b.rating = 7;
        assert!(!parse("rating:>=4").matches(&b));
        assert!(parse("rating:=3.5").matches(&b));
        b.rating = 10;
        assert!(parse("").matches(&b));
        assert!(parse("tolkien fellowship").matches(&b));
        assert!(parse(r#"author:"J. R. R. Tolkien" AND tag:=fantasy"#).matches(&b));
        assert!(!parse("tag:=fan").matches(&b));
        assert!(parse("tag:fan").matches(&b));
        assert!(parse("rating:>=4 AND format:epub").matches(&b));
        assert!(!parse("rating:<5").matches(&b));
        assert!(parse("series:true AND cover:true AND -format:mobi").matches(&b));
        assert!(parse("(tag:scifi OR tag:classic) AND NOT author:rowling").matches(&b));
        assert!(parse("id:42 AND size:>2 AND #shelf:fav").matches(&b));
        assert!(parse("identifiers:goodreads:34 AND pubdate:>=1950").matches(&b));
        assert!(!parse("tags:false").matches(&b));
        assert!(parse("#missing:false").matches(&b));
    }
}
