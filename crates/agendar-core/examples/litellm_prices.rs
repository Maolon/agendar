use agendar_core::model::UtcTime;
use agendar_core::pricing::TableSource;
use agendar_core::pricing::trim::{REPO, to_file_text, trim};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [path, commit, date] = args.as_slice() else {
        eprintln!("usage: litellm_prices <full.json> <commit> <commit-date RFC 3339>");
        std::process::exit(2);
    };
    let date = chrono::DateTime::parse_from_rfc3339(date)
        .ok()
        .and_then(|at| UtcTime::from_datetime(at.with_timezone(&chrono::Utc)).ok())
        .unwrap_or_else(|| {
            eprintln!("not an RFC 3339 date: {date}");
            std::process::exit(2);
        });
    let bytes = std::fs::read(path).unwrap_or_else(|error| {
        eprintln!("cannot read {path}: {error}");
        std::process::exit(1);
    });
    let source = TableSource {
        repo: REPO.to_owned(),
        commit: Some(commit.clone()),
        date,
    };
    match trim(&bytes, source).and_then(|table| to_file_text(&table)) {
        Ok(text) => print!("{text}"),
        Err(error) => {
            eprintln!("{}", error.message());
            std::process::exit(1);
        }
    }
}
