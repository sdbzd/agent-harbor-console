//! 三份 YAML 共用的取值/小工具。
//!
//! 只做「读成字符串 / 读成字符串列表 / 拆逗号」这类纯变换，不碰 UI。

use crate::kernel::config_io::{ConfigIo, Target};
use serde_yaml::Value;

pub(crate) fn put(io: &ConfigIo, path: &[&str], v: &Value) -> Result<usize, String> {
    io.set_path(Target::Config, path, v)?;
    Ok(1)
}

pub(crate) fn dr_str(v: &Value, default: &str) -> String {
    v.as_str().unwrap_or(default).to_string()
}

pub(crate) fn str_list(v: &Value) -> Vec<String> {
    v.as_sequence()
        .map(|s| {
            s.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn split_csv(s: &str) -> Vec<String> {
    s.split(',')
        .map(|x| x.trim())
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .collect()
}
