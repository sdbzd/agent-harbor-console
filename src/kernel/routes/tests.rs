use super::*;

// 测试从 ui/routes_page.rs 搬过来：`ConfigIo` 是 mod.rs 的私有 import，
// 不被 `use super::*` 带进来，这里显式引入。
use crate::kernel::config_io::ConfigIo;

#[test]
fn toggle_model_adds_and_removes_exact_only() {
    // 通配项在手，勾一个精确模型再取消：通配必须毫发无损
    let mut toks = vec!["nvidia/*".to_string(), "glm-5.3".to_string()];
    toggle_model(&mut toks, "z-ai/glm-5.3-flash", true);
    assert!(toks.contains(&"z-ai/glm-5.3-flash".to_string()));
    assert!(toks.contains(&"nvidia/*".to_string()), "通配被误删");
    // 重复勾选不产生重复项
    toggle_model(&mut toks, "z-ai/glm-5.3-flash", true);
    assert_eq!(toks.iter().filter(|t| *t == "z-ai/glm-5.3-flash").count(), 1);
    // 取消只删精确 id
    toggle_model(&mut toks, "z-ai/glm-5.3-flash", false);
    assert!(!toks.contains(&"z-ai/glm-5.3-flash".to_string()));
    assert!(toks.contains(&"nvidia/*".to_string()));
    assert_eq!(toks.len(), 2);
}

#[test]
fn model_universe_reads_provider_gates() {
    // 必须用临时目录，不能依赖 ConfigIo::default()：
    // 后者跟着 exe 走，换机器 / CI 上找不到 state.json 就返回空，
    // 测试会变成「时好时坏」。这里自己造一份合成的 state.json。
    let dir = std::env::temp_dir().join(format!("mu_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("state.json"),
        r#"{"provider_gates":{"nvidia":["z-ai/glm-5.3-flash","nvidia/nemotron"],"b":["nvidia/nemotron","a/x"]}}"#,
    )
    .unwrap();
    let u = model_universe(&ConfigIo::new(&dir));
    // 升序去重
    assert_eq!(u, vec!["a/x", "nvidia/nemotron", "z-ai/glm-5.3-flash"]);
    let _ = std::fs::remove_dir_all(&dir);
}

fn grp_io(tag: &str) -> (ConfigIo, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("grp_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("config.yaml"),
        "adaptive_routing:\n  enabled: true\n  routing_groups:\n    free_cloud:\n      enabled: true\n      providers:\n      - openrouter\n",
    )
    .unwrap();
    (ConfigIo::new(&dir), dir)
}

fn edit_cloud(allow: Option<bool>, cap: Option<usize>) -> GroupEdit {
    GroupEdit {
        kind: GroupKind::Routing,
        orig: Some("free_cloud".into()),
        name: "free_cloud".into(),
        enabled: true,
        providers: vec!["openrouter".into()],
        models_text: String::new(),
        auto_model: String::new(),
        tasks_text: String::new(),
        groups: Vec::new(),
        allow_paid: allow,
        candidate_limit: cap,
        error: None,
    }
}

#[test]
fn group_override_roundtrip_writes_then_clears() {
    let (io, dir) = grp_io("rt");
    // ① 设覆盖：写 Some(true)/Some(3)
    save_group(&io, &edit_cloud(Some(true), Some(3))).unwrap();
    let txt = std::fs::read_to_string(dir.join("config.yaml")).unwrap();
    assert!(txt.contains("allow_paid: true"), "没写入 allow_paid:\n{txt}");
    assert!(txt.contains("candidate_limit: 3"), "没写入 candidate_limit:\n{txt}");
    let g = load_groups(&io)
        .into_iter()
        .find(|x| x.name == "free_cloud")
        .unwrap();
    assert_eq!(g.allow_paid, Some(true));
    assert_eq!(g.candidate_limit, Some(3));

    // ② 改回继承：None 应删掉那两个键（不是留个 null）
    save_group(&io, &edit_cloud(None, None)).unwrap();
    let txt2 = std::fs::read_to_string(dir.join("config.yaml")).unwrap();
    assert!(!txt2.contains("allow_paid"), "回到继承却残留 allow_paid:\n{txt2}");
    assert!(!txt2.contains("candidate_limit"), "回到继承却残留 candidate_limit:\n{txt2}");
    let g2 = load_groups(&io)
        .into_iter()
        .find(|x| x.name == "free_cloud")
        .unwrap();
    assert_eq!(g2.allow_paid, None);
    assert_eq!(g2.candidate_limit, None);
    // 组的原有成员不能被误删
    assert!(txt2.contains("providers"), "误删了 providers:\n{txt2}");
    assert_eq!(g2.enabled, true);

    let _ = std::fs::remove_dir_all(&dir);
}
