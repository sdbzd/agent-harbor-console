//! 渠道块内的可编辑视图：只做「定点改行」，不碰文件。

use super::yaml::*;

pub struct Edits<'a> {
    pub(crate) lines: &'a mut Vec<String>,
    pub(crate) provider: &'a str,
    pub(crate) start: usize,
    pub(crate) end: usize,
    /// 新建块时按调用顺序追加（不按锚点重排），让 YAML 字段顺序稳定。
    pub(crate) append: bool,
}

impl Edits<'_> {
    /// 改标量字段（如 `enabled: true`）。没有就按块内锚点插入。
    pub fn set_scalar(&mut self, field: &str, value: &str) -> Result<(), String> {
        let line = format!("    {field}: {value}");
        match find_field(self.lines, self.start, self.end, 4, field) {
            Some(i) => self.lines[i] = line,
            None => {
                let at = if self.append { self.block_tail() } else { self.anchor() };
                self.lines.insert(at, line);
            }
        }
        self.refresh()
    }

    /// 列表里加一项（幂等）。
    pub fn list_add(&mut self, field: &str, item: &str) -> Result<(), String> {
        self.list_add_impl(field,item,false)
    }

    /// Verified local Key edits may expand an explicitly empty sequence.
    pub fn list_add_allow_empty(&mut self, field: &str, item: &str) -> Result<(), String> {
        self.list_add_impl(field,item,true)
    }

    fn list_add_impl(&mut self, field: &str, item: &str, allow_empty: bool) -> Result<(), String> {
        let item = item.trim();
        if item.is_empty() {
            return Err("列表项不能为空".into());
        }
        if self.list_contains(field, item) {
            return Ok(());
        }
        let line = format!("      - {}", yaml_scalar(item));
        match find_field(self.lines, self.start, self.end, 4, field) {
            Some(f) => match list_range(self.lines, f, self.end, 6) {
                Some((_, last)) => self.lines.insert(last + 1, line),
                None => {
                    // Canonical empty sequences are valid local edit targets.
                    if allow_empty && self.lines[f].trim()==format!("{field}: []") {
                        self.lines[f]=format!("    {field}:");
                    }
                    self.lines.insert(f + 1, line);
                }
            },
            None => {
                let at = if self.append { self.block_tail() } else { self.anchor() };
                self.lines.insert(at, format!("    {field}:"));
                self.lines.insert(at + 1, line);
            }
        }
        self.refresh()
    }

    /// 列表里删一项（幂等）。列表空了就把字段一起删掉，不留空 `field:`。
    pub fn list_remove(&mut self, field: &str, item: &str) -> Result<(), String> {
        self.list_remove_impl(field,item,false)
    }

    /// For verified local Key edits only. Keep an empty sequence so removing
    /// the final field cannot turn a typed provider mapping into YAML null.
    pub fn list_remove_keep_empty(&mut self, field: &str, item: &str) -> Result<(), String> {
        self.list_remove_impl(field,item,true)
    }

    fn list_remove_impl(&mut self, field: &str, item: &str, keep_empty: bool) -> Result<(), String> {
        let Some(f) = find_field(self.lines, self.start, self.end, 4, field) else {
            return Ok(());
        };
        let Some((first, last)) = list_range(self.lines, f, self.end, 6) else {
            return Ok(());
        };
        let mut removed = false;
        for i in (first..=last).rev() {
            if parse_item(&self.lines[i]).as_deref() == Some(item) {
                self.lines.remove(i);
                removed = true;
            }
        }
        if !removed {
            return Ok(());
        }
        self.refresh()?;
        if list_range(self.lines, f, self.end, 6).is_none() {
            if keep_empty { self.lines[f]=format!("    {field}: []"); }
            else { self.lines.remove(f); }
        }
        self.refresh()
    }

    /// 列表里原地替换一项（保持顺序）。找不到就报错。
    pub fn list_replace(&mut self, field: &str, old: &str, new: &str) -> Result<(), String> {
        let Some(f) = find_field(self.lines, self.start, self.end, 4, field) else {
            return Err(format!("渠道 `{}` 没有 {field}", self.provider));
        };
        let Some((first, last)) = list_range(self.lines, f, self.end, 6) else {
            return Err(format!("渠道 `{}` 的 {field} 为空", self.provider));
        };
        let mut replaced = false;
        for i in first..=last {
            if parse_item(&self.lines[i]).as_deref() == Some(old) {
                self.lines[i] = format!("      - {}", yaml_scalar(new));
                replaced = true;
            }
        }
        if !replaced {
            return Err(format!("渠道 `{}` 的 {field} 里找不到 {old}", self.provider));
        }
        self.refresh()
    }

    /// 列表里有没有这一项。
    pub fn list_contains(&self, field: &str, item: &str) -> bool {
        let Some(f) = find_field(self.lines, self.start, self.end, 4, field) else {
            return false;
        };
        match list_range(self.lines, f, self.end, 6) {
            Some((first, last)) => (first..=last)
                .any(|i| parse_item(&self.lines[i]).as_deref() == Some(item)),
            None => false,
        }
    }

    /// 新字段插在哪：`type` 之后，其次 `enabled`，其次 `base_url`，否则块首。
    fn anchor(&self) -> usize {
        ["type", "enabled", "base_url"]
            .iter()
            .find_map(|f| find_field(self.lines, self.start, self.end, 4, f))
            .map(|i| i + 1)
            .unwrap_or(self.start + 1)
    }

    /// 块内最后一个非空行之后（跳过块尾空行/注释），新建块时按顺序追加。
    fn block_tail(&self) -> usize {
        let mut i = self.end;
        while i > self.start + 1 && self.lines[i - 1].trim().is_empty() {
            i -= 1;
        }
        i
    }

    /// 改完后行数变了，重新定位块范围。
    fn refresh(&mut self) -> Result<(), String> {
        let (s, e) = provider_block(self.lines, self.provider)
            .ok_or_else(|| format!("渠道 `{}` 不见了", self.provider))?;
        self.start = s;
        self.end = e;
        Ok(())
    }
}

/// 密钥指纹：`key-<16 位 hex>`，FNV-1a 64。
///
/// 必须与网关 `src/keyhub/mod.rs` 的 `key_fingerprint` 逐位一致——
/// 否则 `config.yaml` 里的停用名单对不上网关认的 key。
pub fn key_fingerprint(value: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("key-{hash:016x}")
}

