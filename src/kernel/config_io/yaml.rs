//! YAML 文本工具：按行定点读写。
//!
//! 不用 serde_yaml 往返——那会抹掉注释和字段顺序。
//! 只认「缩进 + 键名」定位块，改写单行。

// ── 文本工具 ──────────────────────────────────────────────────────────────

pub(crate) fn split_lines(text: &str) -> Vec<String> {
    text.lines().map(str::to_string).collect()
}

pub(crate) fn join_lines(lines: &[String], trailing_newline: bool) -> String {
    let mut out = lines.join("\n");
    if trailing_newline {
        out.push('\n');
    }
    out
}

pub(crate) fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// 找 `providers:` 下 `  <name>:` 块的行范围 `[start, end)`。
///
/// `end` 是下一个缩进 <= 2 的键所在行，或文件末尾。注释行与空行跳过。
pub(crate) fn provider_block(lines: &[String], name: &str) -> Option<(usize, usize)> {
    let top = lines.iter().position(|l| l.trim_end() == "providers:")?;
    let mut start = None;
    let mut i = top + 1;
    while i < lines.len() {
        let line = &lines[i];
        let trimmed = line.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('#') {
            let indent = indent_of(line);
            if indent == 0 {
                break;
            }
            if indent == 2 && trimmed.ends_with(':') {
                if start.is_some() {
                    return Some((start.unwrap(), i));
                }
                let key = trimmed
                    .trim_end_matches(':')
                    .trim()
                    .trim_matches(['"', '\'']);
                if key == name {
                    start = Some(i);
                }
            }
        }
        i += 1;
    }
    start.map(|s| (s, i))
}

/// `providers:` 段最后一个非空行之后的位置（新渠道块插在这里）。
/// 文件里没有 `providers:` 段时返回 `None`。
pub(crate) fn providers_section_tail(lines: &[String]) -> Option<usize> {
    let top = lines.iter().position(|l| l.trim_end() == "providers:")?;
    let mut i = top + 1;
    let mut last = top + 1;
    while i < lines.len() {
        let line = &lines[i];
        let trimmed = line.trim();
        if !trimmed.is_empty() && indent_of(line) == 0 && !trimmed.starts_with('#') {
            break;
        }
        if !trimmed.is_empty() {
            last = i + 1;
        }
        i += 1;
    }
    Some(last)
}

/// 这一行是不是 `key` 的键行（裸写或带引号都认）。
///
/// 规则键可能是 `Qwen*` / `*suffix` / `cf/*`，YAML 里可能被引号包起来，
/// 比对时必须同时认裸键和 `yaml_scalar(key)` 两种写法。
pub(crate) fn key_matches(t: &str, key: &str) -> bool {
    let bare = format!("{key}:");
    let quoted = format!("{}:", yaml_scalar(key));
    [bare, quoted]
        .iter()
        .any(|k| t == k.as_str() || t.starts_with(&format!("{k} ")))
}

/// 在 `[from, to)` 里找 `indent` 缩进的 `key:` 块，返回 `[键行, 块尾)`。
///
/// 块尾是下一个缩进 <= `indent` 的非空行；块内空行/注释跳过。
pub(crate) fn block_at(
    lines: &[String],
    from: usize,
    to: usize,
    indent: usize,
    key: &str,
) -> Option<(usize, usize)> {
    let mut i = from;
    while i < to {
        let trimmed = lines[i].trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }
        let ind = indent_of(&lines[i]);
        if ind < indent {
            return None;
        }
        if ind == indent && key_matches(trimmed, key) {
            let mut j = i + 1;
            while j < to {
                let t2 = lines[j].trim();
                if t2.is_empty() || t2.starts_with('#') {
                    j += 1;
                    continue;
                }
                if indent_of(&lines[j]) <= indent {
                    break;
                }
                j += 1;
            }
            return Some((i, j));
        }
        i += 1;
    }
    None
}

/// 逐级找 `path` 对应的块，返回 `[键行, 块尾)`。
pub(crate) fn path_block(lines: &[String], path: &[&str]) -> Option<(usize, usize)> {
    let mut from = 0usize;
    let mut to = lines.len();
    let mut found = None;
    for (depth, key) in path.iter().enumerate() {
        let (s, e) = block_at(lines, from, to, depth * 2, key)?;
        found = Some((s, e));
        from = s + 1;
        to = e;
    }
    found
}

/// 键行是不是「`key: 值`」的标量（而不是 `key:` 的映射头）。
pub(crate) fn has_scalar(lines: &[String], at: usize) -> bool {
    match lines[at].find(':') {
        Some(i) => !lines[at][i + 1..].trim().is_empty(),
        None => false,
    }
}

/// 块内最后一个非空行之后的位置（插新键时用，跳过尾部空行）。
pub(crate) fn tail_of(lines: &[String], from: usize, to: usize) -> usize {
    let mut i = to;
    while i > from && lines[i - 1].trim().is_empty() {
        i -= 1;
    }
    i
}

/// 这一行是不是 `indent` 缩进块的子行。
///
/// 列表项与键同缩进（`fallback:` 后 `- x` 在 0 列）也算子行。
pub(crate) fn child_line(lines: &[String], at: usize, indent: usize) -> bool {
    let ind = indent_of(&lines[at]);
    ind > indent || (ind == indent && lines[at].trim_start().starts_with('-'))
}

/// 确保 `path` 块存在（父段缺失时逐级补建），返回块内子行范围 `[from, to)`。
///
/// 父级是标量（`routing: scored`）而子级要写时，就地把父级改成映射。
pub(crate) fn ensure_block(
    lines: &mut Vec<String>,
    path: &[&str],
) -> Result<(usize, usize), String> {
    let mut from = 0usize;
    let mut to = lines.len();
    for (depth, key) in path.iter().enumerate() {
        let indent = depth * 2;
        match block_at(lines, from, to, indent, key) {
            Some((s, e)) => {
                if has_scalar(lines, s) && depth + 1 < path.len() {
                    let ind = indent_of(&lines[s]);
                    lines[s] = format!("{}{}:", " ".repeat(ind), yaml_scalar(key));
                }
                from = s + 1;
                to = e;
            }
            None => {
                let at = tail_of(lines, from, to);
                lines.insert(at, format!("{}{}:", " ".repeat(indent), yaml_scalar(key)));
                from = at + 1;
                to = at + 1;
            }
        }
    }
    Ok((from, to))
}

/// 在 `[from, to)` 里找 `key` 行的位置（`indent` 缩进）。
pub(crate) fn find_key(lines: &[String], from: usize, to: usize, indent: usize, key: &str) -> Option<usize> {
    let mut i = from;
    while i < to {
        let t = lines[i].trim();
        if t.is_empty() || t.starts_with('#') {
            i += 1;
            continue;
        }
        let ind = indent_of(&lines[i]);
        if ind < indent {
            return None;
        }
        if ind == indent && key_matches(t, key) {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// 把 `path` 指向的标量改成 `rendered`；没有这一行就补。返回是否真的改动。
pub(crate) fn set_scalar(lines: &mut Vec<String>, path: &[&str], rendered: &str) -> Result<bool, String> {
    let (key, parents) = path.split_last().ok_or("路径为空")?;
    let indent = 2 * (path.len() - 1);
    let (from, to) = ensure_block(lines, parents)?;
    let new = format!("{}{}: {rendered}", " ".repeat(indent), yaml_scalar(key));
    match find_key(lines, from, to, indent, key) {
        Some(i) => {
            if lines[i] == new {
                return Ok(false);
            }
            lines[i] = new;
        }
        None => {
            let at = tail_of(lines, from, to);
            lines.insert(at, new);
        }
    }
    Ok(true)
}

/// 把 `path` 指向的列表整体替换成 `rendered`（`serde_yaml` 的多行序列文本）。
pub(crate) fn set_list(lines: &mut Vec<String>, path: &[&str], rendered: &str) -> Result<bool, String> {
    let (key, parents) = path.split_last().ok_or("路径为空")?;
    let indent = 2 * (path.len() - 1);
    let (from, to) = ensure_block(lines, parents)?;
    let pad = " ".repeat(indent);
    // 单行序列（`[]`、`[a, b]`）写成 `key: []`，不能另起一行：
    // `key:` 与下一行 `  []` 同缩进时，YAML 会把 `[]` 当成兄弟键，
    // 解析直接失败（自检会拦下来，表现为「改完的 YAML 解析不过」）。
    // 多行序列（`- a` / `- b`）才用块形式。
    let block: Vec<String> = if rendered.starts_with('[') && !rendered.contains('\n') {
        vec![format!("{pad}{}: {rendered}", yaml_scalar(key))]
    } else {
        let mut b = vec![format!("{pad}{}:", yaml_scalar(key))];
        for line in rendered.lines() {
            b.push(format!("{pad}{line}"));
        }
        b
    };
    match find_key(lines, from, to, indent, key) {
        Some(i) => {
            let mut j = i + 1;
            while j < to {
                let t = lines[j].trim();
                if t.is_empty() || t.starts_with('#') {
                    j += 1;
                    continue;
                }
                if !child_line(lines, j, indent) {
                    break;
                }
                j += 1;
            }
            if lines[i..j] == block[..] {
                return Ok(false);
            }
            lines.splice(i..j, block);
        }
        None => {
            let at = tail_of(lines, from, to);
            lines.splice(at..at, block);
        }
    }
    Ok(true)
}

/// 在 `[start, end)` 里找 `indent` 缩进、以 `key:` 开头的行。
pub(crate) fn find_field(
    lines: &[String],
    start: usize,
    end: usize,
    indent: usize,
    key: &str,
) -> Option<usize> {
    let needle = format!("{key}:");
    (start + 1..end).find(|&i| {
        let line = &lines[i];
        indent_of(line) == indent && line.trim_start().starts_with(&needle)
    })
}

/// 列表项的行号范围 `[first, last]`（含）。`item_indent` 是 `-` 的缩进。
pub(crate) fn list_range(lines: &[String], field: usize, end: usize, item_indent: usize) -> Option<(usize, usize)> {
    let mut first = None;
    let mut last = None;
    for i in field + 1..end {
        let line = &lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let indent = indent_of(line);
        if indent < item_indent {
            break;
        }
        if indent == item_indent {
            if trimmed.starts_with('-') {
                if first.is_none() {
                    first = Some(i);
                }
                last = Some(i);
            } else {
                break; // 同缩进的兄弟字段
            }
        }
    }
    first.map(|f| (f, last.unwrap_or(f)))
}

/// 用 serde_yaml 生成标量，保证引号/转义与解析器一致。
pub fn yaml_scalar(value: &str) -> String {
    serde_yaml::to_string(value)
        .unwrap_or_else(|_| format!("{value:?}"))
        .trim()
        .to_string()
}

/// 从 `- value` 列表行解析出值。
pub(crate) fn parse_item(line: &str) -> Option<String> {
    let rest = line.trim().strip_prefix('-')?.trim();
    serde_yaml::from_str(rest).ok()
}

