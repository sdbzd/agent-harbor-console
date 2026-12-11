fn number(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && (s.len() == 1 || !s.starts_with('0'))
}

fn matches_release(tag: &str, package: &str) -> bool {
    let name = tag.strip_prefix('v').unwrap_or(tag);
    let Some(tail) = name.strip_prefix(package) else { return false; };
    if tail.is_empty() { return true; }
    tail.strip_prefix('-').and_then(|s| s.split_once('.')).is_some_and(|(lane, seq)| {
        matches!(lane, "rc" | "preview" | "test") && number(seq) && seq.len() <= 28
    })
}

/// Return the visible package/tag and source SHA without claiming a local build is a release.
pub fn resolve(
    package: &str,
    explicit: Option<&str>,
    git_ref: (Option<&str>, Option<&str>),
    run: Option<(Option<&str>, Option<&str>)>,
    sha: Option<&str>,
) -> Result<(String, String), &'static str> {
    let sha = sha.filter(|v| v.len() == 40 && v.bytes().all(|b| b.is_ascii_hexdigit())).unwrap_or("");
    let ref_tag = if git_ref.0 == Some("tag") { git_ref.1 } else { None };
    if let Some(tag) = explicit.or(ref_tag) {
        if !matches_release(tag, package) || ref_tag.is_some_and(|actual| actual != tag) {
            return Err("release tag does not match the package or GitHub ref");
        }
        return Ok((tag.to_string(), sha.to_string()));
    }
    if let Some((Some(run_id), Some(attempt))) = run {
        if number(run_id) && run_id != "0" && run_id.len() <= 20 && number(attempt) && attempt != "0" && attempt.len() <= 4 && !sha.is_empty() {
            return Ok((format!("v{package}-test.{run_id}{attempt:0>4}"), sha.to_string()));
        }
        return Err("invalid GitHub run, attempt or source SHA");
    }
    if run.is_some() { return Err("missing GitHub run identity"); }
    Ok((format!("v{package}-dev"), String::new()))
}
