//! 评分预设的本地持久化（**只属于控制台**，不写网关）。
//!
//! 诚实原则：预设只是「一组评分参数的快捷方式」，不是第二套生效配置。
//! 真正生效的永远是网关 `GET/PUT /admin/routing/strategy` 的当前值；
//! 点预设 = 把滑块填成这组值，仍要按「应用」才落盘到网关。
//! 所以这里**不写** `config.yaml` / `state.json`，也不伪造「已生效」。
//!
//! 内置预设是代码常量（用户要求「几个模式，可以自由切换，不同组合」）；
//! 自定义预设存 `%APPDATA%\fag-console\presets.json`（原子写：先 .tmp 再 rename）。

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// 一组评分参数：三轴权重 + 可靠性门槛 + 惩罚尺度
#[derive(Clone, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub w_rel: f64,
    pub w_spd: f64,
    pub w_int: f64,
    pub min_rel: f64,
    pub penalty: f64,
}

impl Preset {
    /// 三轴权重归一化后的整数百分比（展示用；与网关 `pct()` 同口径）
    pub fn parts(&self) -> (i64, i64, i64) {
        let total = (self.w_rel + self.w_spd + self.w_int).max(1e-9);
        (
            (self.w_rel / total * 100.0).round() as i64,
            (self.w_spd / total * 100.0).round() as i64,
            (self.w_int / total * 100.0).round() as i64,
        )
    }

    /// 「稳定/速度/智能」的百分比摘要，如 `50/25/25`
    pub fn summary(&self) -> String {
        let (r, s, i) = self.parts();
        format!("{r}/{s}/{i}")
    }

    /// 悬停提示：完整参数
    pub fn tip(&self) -> String {
        format!(
            "{} · 稳定 {} 速度 {} 智能 {}\n可靠性门槛 {:.2} · 惩罚尺度 {:.0}",
            self.name,
            self.parts().0,
            self.parts().1,
            self.parts().2,
            self.min_rel,
            self.penalty
        )
    }

    /// 与当前草稿是否同值（用于点亮「当前选中」的预设）
    pub fn matches(&self, w_rel: f64, w_spd: f64, w_int: f64, min_rel: f64, penalty: f64) -> bool {
        (self.w_rel - w_rel).abs() < 1e-6
            && (self.w_spd - w_spd).abs() < 1e-6
            && (self.w_int - w_int).abs() < 1e-6
            && (self.min_rel - min_rel).abs() < 1e-6
            && (self.penalty - penalty).abs() < 1e-6
    }
}

/// 内置预设：四档，覆盖「稳定 / 均衡 / 速度 / 智能」四种取向。
/// 权重口径与网关 `ScoringConfig` 默认值一致（50/25/25 为均衡）。
pub fn builtin_presets() -> Vec<Preset> {
    vec![
        Preset {
            name: "稳定优先".into(),
            w_rel: 70.0,
            w_spd: 20.0,
            w_int: 10.0,
            min_rel: 0.0,
            penalty: 20.0,
        },
        Preset {
            name: "均衡".into(),
            w_rel: 50.0,
            w_spd: 25.0,
            w_int: 25.0,
            min_rel: 0.0,
            penalty: 20.0,
        },
        Preset {
            name: "速度优先".into(),
            w_rel: 20.0,
            w_spd: 65.0,
            w_int: 15.0,
            min_rel: 0.0,
            penalty: 20.0,
        },
        Preset {
            name: "智能优先".into(),
            w_rel: 15.0,
            w_spd: 20.0,
            w_int: 65.0,
            min_rel: 0.0,
            penalty: 20.0,
        },
    ]
}

#[derive(Serialize, Deserialize, Default)]
struct File {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    presets: Vec<Preset>,
}

/// 预设文件路径：与对话历史同目录（`%APPDATA%\fag-console\`）
pub fn store_path() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let dir = PathBuf::from(appdata).join("fag-console");
        if std::fs::create_dir_all(&dir).is_ok() {
            return dir.join("presets.json");
        }
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("fag-console-presets.json")
}

/// 读取自定义预设；文件不存在或损坏时返回空列表（不 panic、不覆盖）
pub fn load(path: &Path) -> Vec<Preset> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(f) = serde_json::from_str::<File>(&raw) else {
        return Vec::new();
    };
    f.presets
}

/// 原子写：先写 `.tmp` 再 rename，避免半截文件
pub fn save(path: &Path, presets: &[Preset]) -> std::io::Result<()> {
    let f = File {
        version: 1,
        presets: presets.to_vec(),
    };
    let text = serde_json::to_string_pretty(&f)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// 同名覆盖、否则追加（用户重复保存同一个名字时，不该出现两条）
pub fn upsert(presets: &mut Vec<Preset>, p: Preset) {
    if let Some(slot) = presets.iter_mut().find(|x| x.name == p.name) {
        *slot = p;
    } else {
        presets.push(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_are_normalised() {
        let p = Preset {
            name: "t".into(),
            w_rel: 70.0,
            w_spd: 20.0,
            w_int: 10.0,
            min_rel: 0.0,
            penalty: 20.0,
        };
        assert_eq!(p.parts(), (70, 20, 10));
        assert_eq!(p.summary(), "70/20/10");
    }

    #[test]
    fn upsert_replaces_same_name() {
        let mut v = Vec::new();
        let mut p = Preset {
            name: "我的".into(),
            w_rel: 50.0,
            w_spd: 25.0,
            w_int: 25.0,
            min_rel: 0.0,
            penalty: 20.0,
        };
        upsert(&mut v, p.clone());
        p.w_rel = 80.0;
        upsert(&mut v, p);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].w_rel, 80.0);
    }

    #[test]
    fn round_trip_through_file() {
        let dir = std::env::temp_dir().join(format!("fag-preset-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("presets.json");
        let mut v = Vec::new();
        upsert(
            &mut v,
            Preset {
                name: "流式".into(),
                w_rel: 20.0,
                w_spd: 65.0,
                w_int: 15.0,
                min_rel: 0.1,
                penalty: 30.0,
            },
        );
        save(&path, &v).unwrap();
        let back = load(&path);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].name, "流式");
        assert!((back[0].min_rel - 0.1).abs() < 1e-9);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
