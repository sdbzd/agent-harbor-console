    use super::*;

    const CONFIG: &str = r#"# 手写注释：别删
server:
  port: 9000

providers:
  # 渠道一
  alpha:
    type: openai_compatible
    enabled: true
    base_url: https://a.example
  beta:
    type: openai_compatible
    enabled: false
    base_url: https://b.example
"#;

    const KEYS: &str = r#"# 连接文件
providers:
  alpha:
    base_url: https://a.example
    api_keys:
      - "sk-alpha-1"
      - "sk-alpha-2"
"#;

    fn fixture(tag: &str) -> (ConfigIo, PathBuf) {
        let dir = std::env::temp_dir().join(format!("cfg_io_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.yaml"), CONFIG).unwrap();
        std::fs::write(dir.join("keys.yaml"), KEYS).unwrap();
        (ConfigIo::new(&dir), dir)
    }

    /// 「自动路由」列：`toggle_auto_exclude` 必须写 `provider/model`、只动
    /// `exclude_models` 那一行、再点一次能还原。
    #[test]
    fn toggle_auto_exclude_round_trip() {
        let dir = std::env::temp_dir().join(format!("cfg_auto_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = "# 注释：别删\nserver:\n  port: 9000\nadaptive_routing:\n  enabled: true\n  candidate_limit: 6\n  exclude_models: []\n  max_total_ms: 180000\n\nrouting:\n  fail_threshold: 3\n";
        std::fs::write(dir.join("config.yaml"), src).unwrap();
        let io = ConfigIo::new(&dir);

        assert!(io.toggle_auto_exclude("http://127.0.0.1:9000", "nvidia", "z-ai/glm-5.3-flash", false).unwrap());
        let text = std::fs::read_to_string(dir.join("config.yaml")).unwrap();
        assert!(text.contains("# 注释：别删"), "注释不能丢");
        assert!(text.contains("candidate_limit: 6"), "相邻标量不能动");
        assert!(text.contains("max_total_ms: 180000"), "相邻标量不能动");
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        let list: Vec<String> = v["adaptive_routing"]["exclude_models"]
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(|x| x.as_str().map(String::from))
            .collect();
        assert_eq!(list, vec!["nvidia/z-ai/glm-5.3-flash".to_string()]);

        // 读回：控制台「自动」列开关的显示值就是 `read_exclude_models`。
        // 它必须与 `toggle_auto_exclude` 写进去的完全一致 —— 否则开关点完
        // 会弹回旧值（用户报的「开关点不动」）。
        assert_eq!(
            io.read_exclude_models_for_target("http://127.0.0.1:9000").unwrap(),
            vec!["nvidia/z-ai/glm-5.3-flash".to_string()],
            "读回必须等于刚写入的值"
        );

        assert!(!io.toggle_auto_exclude("http://127.0.0.1:9000", "nvidia", "z-ai/glm-5.3-flash", true).unwrap());
        assert!(
            io.read_exclude_models_for_target("http://127.0.0.1:9000").unwrap().is_empty(),
            "第二次点击后读回空"
        );
        let text = std::fs::read_to_string(dir.join("config.yaml")).unwrap();
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        assert!(
            v["adaptive_routing"]["exclude_models"]
                .as_sequence()
                .unwrap()
                .is_empty(),
            "第二次点击应还原成 []"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn auto_file_target_rejects_remote_mismatch_and_invalid_config_without_writes() {
        let (io, dir) = fixture("auto_target_guard");
        let config = dir.join("config.yaml");
        let valid = "server:\n  host: 127.0.0.1\n  port: 19000\nadaptive_routing:\n  exclude_models: []\n";
        std::fs::write(&config, valid).unwrap();
        for base in [
            "https://127.0.0.1:19000", "http://localhost:19000",
            "http://127.0.0.2:19000", "http://[::1]:19000", "http://127.0.0.1:19001",
            "http://127.0.0.1", "http://remote.example:19000", "http://127.0.0.1:19000/api",
            "http://127.0.0.1:19000?x=1", "http://user@127.0.0.1:19000",
            "http://127.0.0.1:019000", "http://127.0.0.1:19000#fragment",
        ] {
            assert!(io.read_exclude_models_for_target(base).is_err(), "{base}");
            assert!(io.toggle_auto_exclude(base, "p", "m", false).is_err(), "{base}");
            assert_eq!(std::fs::read_to_string(&config).unwrap(), valid);
        }
        assert_eq!(io.read_exclude_models_for_target("http://127.0.0.1:19000").unwrap(), Vec::<String>::new());
        let direct = "http://127.0.0.1:19000";
        for invalid in [
            "server: broken", "server:\n  port: nope", "server:\n  port: 0",
            "server:\n  port: 19000\n  host: 192.0.2.1", "server:\n  port: 19000\n  host: 0.0.0.0",
            "server:\n  port: 19000\nadaptive_routing: null",
            "server:\n  port: 19000\nadaptive_routing:\n  exclude_models: 4",
            "server:\n  port: 19000\nadaptive_routing:\n  exclude_models: [m, 4]",
        ] {
            std::fs::write(&config, invalid).unwrap();
            assert!(io.read_exclude_models_for_target(direct).is_err());
            assert!(io.toggle_auto_exclude(direct, "p", "m", false).is_err());
            assert_eq!(std::fs::read_to_string(&config).unwrap(), invalid);
        }
        // Successfully parsed omitted server fields, unlike unreadable files,
        // legitimately use Core's IPv4 and 9000 defaults.
        std::fs::write(&config, "server: {}\n").unwrap();
        assert!(io.read_exclude_models_for_target("http://127.0.0.1:9000").unwrap().is_empty());
        assert!(io.toggle_auto_exclude(direct, "p", "m", false).is_err());
        std::fs::remove_file(&config).unwrap();
        assert!(io.read_exclude_models_for_target("http://127.0.0.1:9000").is_err());
        assert!(io.toggle_auto_exclude("http://127.0.0.1:9000", "p", "m", false).is_err());
        assert!(!config.exists());
        assert!(!std::fs::read_dir(&dir).unwrap().filter_map(Result::ok)
            .any(|e| e.file_name().to_string_lossy().starts_with("config.yaml.bak")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn auto_file_target_rechecks_global_exclusion_before_each_toggle() {
        let (io, dir) = fixture("auto_global_guard");
        let config = dir.join("config.yaml");
        let direct = "http://127.0.0.1:9000";
        let global = "server: {}\nadaptive_routing:\n  exclude_models: [vendor/model, p/vendor/model]\n";
        std::fs::write(&config, global).unwrap();
        let list = io.read_exclude_models_for_target(direct).unwrap();
        assert_eq!(list.len(), 2);
        for provider in ["p", "q"] {
            assert!(io.toggle_auto_exclude(direct, provider, "vendor/model", true).is_err());
            assert_eq!(std::fs::read_to_string(&config).unwrap(), global);
        }
        // A file change after UI read is revalidated inside the writer.
        let valid = "server: {}\nadaptive_routing:\n  exclude_models: [p/vendor/model]\n";
        std::fs::write(&config, valid).unwrap();
        assert_eq!(io.read_exclude_models_for_target(direct).unwrap(), vec!["p/vendor/model".to_owned()]);
        assert!(io.toggle_auto_exclude(direct, "p", "vendor/model", false).is_err());
        assert_eq!(std::fs::read_to_string(&config).unwrap(), valid);
        let empty = "server: {}\nadaptive_routing:\n  exclude_models: []\n";
        std::fs::write(&config, empty).unwrap();
        assert!(io.toggle_auto_exclude(direct, "p", "vendor/model", true).is_err());
        assert_eq!(std::fs::read_to_string(&config).unwrap(), empty);
        std::fs::write(&config, global).unwrap();
        assert!(io.toggle_auto_exclude(direct, "p", "vendor/model", true).is_err());
        assert_eq!(std::fs::read_to_string(&config).unwrap(), global);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 测试里只包一层，业务代码里直接调 mutate。
    fn set_enabled(io: &ConfigIo, provider: &str, on: bool) -> Result<(), String> {
        io.mutate(Target::Config, provider, |e| {
            e.set_scalar("enabled", if on { "true" } else { "false" })
        })
    }

    fn set_disabled(io: &ConfigIo, provider: &str, id: &str, off: bool) -> Result<(), String> {
        io.mutate(Target::Config, provider, |e| {
            if off {
                e.list_add("disabled_keys", id)
            } else {
                e.list_remove("disabled_keys", id)
            }
        })
    }

    fn add_key(io: &ConfigIo, provider: &str, value: &str) -> Result<(), String> {
        io.mutate(Target::Keys, provider, |e| e.list_add("api_keys", value))
    }

    fn delete_key(io: &ConfigIo, provider: &str, id: &str) -> Result<(), String> {
        let value = io.find_value(provider, id)?;
        io.mutate(Target::Keys, provider, |e| {
            e.list_remove("api_keys", &value)
        })?;
        io.mutate(Target::Config, provider, |e| {
            e.list_remove("disabled_keys", id)
        })
    }

    fn update_key(io: &ConfigIo, provider: &str, id: &str, new: &str) -> Result<(), String> {
        let old = io.find_value(provider, id)?;
        let new_id = key_fingerprint(new);
        io.mutate(Target::Keys, provider, |e| {
            e.list_replace("api_keys", &old, new)
        })?;
        if io
            .read_disabled_keys()?
            .get(provider)
            .is_some_and(|v| v.iter().any(|x| x == id))
        {
            io.mutate(Target::Config, provider, |e| {
                e.list_replace("disabled_keys", id, &new_id)
            })?;
        }
        Ok(())
    }

    #[test]
    fn fingerprint_matches_gateway() {
        // 与网关 src/keyhub/mod.rs 的 pinned 向量逐位相同。
        assert_eq!(key_fingerprint("credential-alpha"), "key-a5033f52d4cb8131");
        assert_eq!(key_fingerprint("credential-beta"), "key-5aea6d266c2b62a5");
        assert_eq!(key_fingerprint(""), "key-cbf29ce484222325");
        assert_eq!(key_fingerprint("sk-alpha-1"), "key-f7256038dcd0009c");
        assert_eq!(key_fingerprint("sk-alpha-2"), "key-f7256338dcd005b5");
    }

    #[test]
    fn enabled_reads_both_channels() {
        let (cio, dir) = fixture("read");
        let map = cio.read_enabled().unwrap();
        assert_eq!(map["alpha"], true);
        assert_eq!(map["beta"], false);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn toggle_keeps_comments() {
        let (cio, dir) = fixture("toggle");
        set_enabled(&cio, "alpha", false).unwrap();
        let text = std::fs::read_to_string(dir.join("config.yaml")).unwrap();
        assert!(text.contains("# 手写注释：别删"), "注释被抹掉了");
        assert!(text.contains("# 渠道一"), "渠道注释被抹掉了");
        assert!(text.contains("    enabled: false"));
        assert_eq!(cio.read_enabled().unwrap()["beta"], false);
        assert_eq!(cio.read_enabled().unwrap()["alpha"], false);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn toggle_back_and_forth() {
        let (cio, dir) = fixture("toggle2");
        set_enabled(&cio, "beta", true).unwrap();
        assert_eq!(cio.read_enabled().unwrap()["beta"], true);
        set_enabled(&cio, "beta", false).unwrap();
        assert_eq!(cio.read_enabled().unwrap()["beta"], false);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn noop_write_does_not_touch_file() {
        let (cio, dir) = fixture("noop");
        let path = dir.join("config.yaml");
        let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        // 已经是 true，再写一次不该产生备份
        set_enabled(&cio, "alpha", true).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), mtime);
        let baks: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".bak-"))
            .collect();
        assert!(baks.is_empty(), "无改动却产生了备份：{}", baks.len());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ensure_provider_creates_block() {
        let (cio, dir) = fixture("ensure");
        let cfg = dir.join("config.yaml");
        cio.ensure_provider(Target::Config, "custom", |e| {
            e.set_scalar("type", "openai_compatible")?;
            e.set_scalar("enabled", "true")?;
            e.set_scalar("base_url", "https://c.example/v1")?;
            e.set_scalar("timeout_seconds", "30")
        })
        .unwrap();
        cio.ensure_provider(Target::Keys, "custom", |e| {
            e.set_scalar("base_url", "https://c.example/v1")?;
            e.list_add("api_keys", "sk-custom")
        })
        .unwrap();

        let text = std::fs::read_to_string(&cfg).unwrap();
        assert!(text.contains("# 手写注释：别删"), "注释被抹掉了");
        assert!(text.contains("  custom:\n    type: openai_compatible\n    enabled: true\n    base_url: https://c.example/v1\n    timeout_seconds: 30\n"), "字段顺序不对:\n{text}");
        // 新块在 providers 段内，alpha/beta 不受影响
        assert_eq!(cio.read_enabled().unwrap()["custom"], true);
        assert_eq!(cio.read_enabled().unwrap()["alpha"], true);
        assert_eq!(cio.read_keys().unwrap()["custom"], vec!["sk-custom"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ensure_provider_edits_existing() {
        let (cio, dir) = fixture("ensure2");
        add_key(&cio, "alpha", "sk-alpha-3").unwrap();
        // 块已存在：不新建，只追加字段
        cio.ensure_provider(Target::Config, "alpha", |e| {
            e.set_scalar("timeout_seconds", "45")
        })
        .unwrap();
        let text = std::fs::read_to_string(dir.join("config.yaml")).unwrap();
        assert_eq!(text.matches("  alpha:").count(), 1, "块被重复创建:\n{text}");
        assert!(text.contains("timeout_seconds: 45"));
        assert_eq!(cio.read_keys().unwrap()["alpha"].len(), 3);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn remove_provider_roundtrip() {
        let (cio, dir) = fixture("remove");
        cio.ensure_provider(Target::Config, "custom", |e| {
            e.set_scalar("base_url", "https://c.example/v1")
        })
        .unwrap();
        assert!(cio.read_enabled().unwrap().contains_key("custom"));
        cio.remove_provider(Target::Config, "custom").unwrap();
        assert!(!cio.read_enabled().unwrap().contains_key("custom"));
        // 幂等：删不存在的块不报错
        cio.remove_provider(Target::Config, "custom").unwrap();
        let text = std::fs::read_to_string(dir.join("config.yaml")).unwrap();
        assert!(!text.contains("custom"), "{text}");
        assert_eq!(cio.read_enabled().unwrap().len(), 2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ensure_provider_inserts_before_trailing_section() {
        let (cio, dir) = fixture("ensure3");
        let cfg = dir.join("config.yaml");
        let mut text = std::fs::read_to_string(&cfg).unwrap();
        text.push_str("\nstorage:\n  state_file: state.json\n");
        std::fs::write(&cfg, &text).unwrap();

        cio.ensure_provider(Target::Config, "tail", |e| {
            e.set_scalar("base_url", "https://t.example/v1")
        })
        .unwrap();
        let out = std::fs::read_to_string(&cfg).unwrap();
        let tail = out.find("  tail:").unwrap();
        let storage = out.find("\nstorage:").unwrap();
        assert!(tail < storage, "新块插到了顶层段之后:\n{out}");
        assert!(out.contains("  tail:\n    base_url: https://t.example/v1\n"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn add_delete_roundtrip() {
        let (cio, dir) = fixture("add");
        add_key(&cio, "alpha", "sk-alpha-3").unwrap();
        assert_eq!(
            cio.read_keys().unwrap()["alpha"],
            vec!["sk-alpha-1", "sk-alpha-2", "sk-alpha-3"]
        );
        add_key(&cio, "alpha", "sk-alpha-3").unwrap(); // 幂等
        assert_eq!(cio.read_keys().unwrap()["alpha"].len(), 3);

        let id = key_fingerprint("sk-alpha-3");
        delete_key(&cio, "alpha", &id).unwrap();
        assert_eq!(
            cio.read_keys().unwrap()["alpha"],
            vec!["sk-alpha-1", "sk-alpha-2"]
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn delete_last_removes_empty_list() {
        let (cio, dir) = fixture("delall");
        add_key(&cio, "alpha", "sk-alpha-3").unwrap();
        for v in ["sk-alpha-1", "sk-alpha-2", "sk-alpha-3"] {
            delete_key(&cio, "alpha", &key_fingerprint(v)).unwrap();
        }
        let text = std::fs::read_to_string(dir.join("keys.yaml")).unwrap();
        assert!(!text.contains("api_keys:"), "空列表没清掉: {text}");
        assert!(cio.read_keys().unwrap()["alpha"].is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn update_key_replaces_in_place() {
        let (cio, dir) = fixture("update");
        let id = key_fingerprint("sk-alpha-1");
        update_key(&cio, "alpha", &id, "sk-alpha-9").unwrap();
        assert_eq!(
            cio.read_keys().unwrap()["alpha"],
            vec!["sk-alpha-9", "sk-alpha-2"]
        );
        assert!(cio.find_value("alpha", &id).is_err()); // 旧指纹失效
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn disable_roundtrip() {
        let (cio, dir) = fixture("disable");
        let id = key_fingerprint("sk-alpha-2");
        set_disabled(&cio, "alpha", &id, true).unwrap();
        assert_eq!(cio.read_disabled_keys().unwrap()["alpha"], vec![id.clone()]);
        set_disabled(&cio, "alpha", &id, true).unwrap(); // 幂等
        assert_eq!(cio.read_disabled_keys().unwrap()["alpha"].len(), 1);

        set_disabled(&cio, "alpha", &id, false).unwrap();
        assert!(cio.read_disabled_keys().unwrap()["alpha"].is_empty());
        let text = std::fs::read_to_string(dir.join("config.yaml")).unwrap();
        assert!(!text.contains("disabled_keys:"), "空列表没清掉: {text}");
        assert!(text.contains("# 手写注释：别删"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn bad_yaml_is_rejected_before_write() {
        let (cio, dir) = fixture("bad");
        std::fs::write(dir.join("config.yaml"), "providers: [\n").unwrap();
        let before = std::fs::read_to_string(dir.join("config.yaml")).unwrap();
        assert!(set_enabled(&cio, "alpha", true).is_err());
        assert_eq!(
            std::fs::read_to_string(dir.join("config.yaml")).unwrap(),
            before
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 只读真实文件，验证解析器能认用户的 config.yaml / keys.yaml。
    #[test]
    fn real_gateway_files_parse() {
        let dir = std::path::Path::new(DEFAULT_GATEWAY_DIR);
        if !dir.join("config.yaml").exists() {
            return;
        }
        let cio = ConfigIo::new(dir);
        let enabled = cio.read_enabled().expect("config.yaml 解析失败");
        assert!(!enabled.is_empty(), "config.yaml 里一个渠道都没读到");
        let keys = cio.read_keys().expect("keys.yaml 解析失败");
        assert!(!keys.is_empty(), "keys.yaml 里一个渠道都没读到");
        let disabled = cio.read_disabled_keys().expect("disabled_keys 解析失败");
        for (provider, list) in &disabled {
            for id in list {
                assert!(
                    cio.find_value(provider, id).is_ok(),
                    "渠道 {provider} 的停用指纹 {id} 在 keys.yaml 里找不到"
                );
            }
        }
        println!(
            "渠道 {} 个，启用 {} 个",
            enabled.len(),
            enabled.values().filter(|v| **v).count()
        );
        println!(
            "keys.yaml 渠道 {} 个，密钥 {} 把",
            keys.len(),
            keys.values().map(Vec::len).sum::<usize>()
        );
    }

    /// 停用 → 删除 → 指纹必须跟着消失，否则重新加同一把 key 会被静默停用。
    #[test]
    fn delete_key_clears_disabled_fingerprint() {
        let (cio, dir) = fixture("del");
        let id = key_fingerprint("sk-alpha-1");
        set_disabled(&cio, "alpha", &id, true).unwrap();
        assert_eq!(cio.read_disabled_keys().unwrap()["alpha"], vec![id.clone()]);

        delete_key(&cio, "alpha", &id).unwrap();

        assert_eq!(
            cio.read_keys().unwrap()["alpha"],
            vec!["sk-alpha-2".to_string()]
        );
        assert!(
            cio.read_disabled_keys()
                .unwrap()
                .get("alpha")
                .is_none_or(|v| v.is_empty()),
            "删除后指纹还留在 disabled_keys 里"
        );
        add_key(&cio, "alpha", "sk-alpha-1").unwrap();
        assert!(cio
            .read_disabled_keys()
            .unwrap()
            .get("alpha")
            .is_none_or(|v| v.is_empty()));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 改值后指纹变了，停用标记要跟着迁移到新指纹，开关不能自己跳回「开」。
    #[test]
    fn update_key_migrates_disabled_fingerprint() {
        let (cio, dir) = fixture("upd");
        let old_id = key_fingerprint("sk-alpha-1");
        let new_id = key_fingerprint("sk-alpha-9");
        set_disabled(&cio, "alpha", &old_id, true).unwrap();

        update_key(&cio, "alpha", &old_id, "sk-alpha-9").unwrap();

        assert_eq!(
            cio.read_keys().unwrap()["alpha"],
            vec!["sk-alpha-9".to_string(), "sk-alpha-2".to_string()]
        );
        assert_eq!(
            cio.read_disabled_keys().unwrap()["alpha"],
            vec![new_id],
            "停用标记没迁移到新指纹"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 原文件是 CRLF 时，改一行不能把整份文件的行尾拍平成 LF。
    #[test]
    fn commit_preserves_crlf() {
        let (cio, dir) = fixture("crlf");
        let path = dir.join("keys.yaml");
        let crlf = KEYS.replace('\n', "\r\n");
        std::fs::write(&path, &crlf).unwrap();

        set_enabled(&cio, "alpha", false).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let crlf_n = bytes.windows(2).filter(|w| *w == b"\r\n").count();
        let lf_n = bytes.iter().filter(|b| **b == b'\n').count();
        assert_eq!(crlf_n, lf_n, "出现裸 LF 行尾，CRLF 被拍平了");
        assert!(crlf_n > 0, "行尾全丢了");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 原文件是 LF 时不要多此一举地改成 CRLF。
    #[test]
    fn commit_keeps_lf() {
        let (cio, dir) = fixture("lf");
        let path = dir.join("keys.yaml");

        set_enabled(&cio, "alpha", false).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        assert!(!bytes.windows(2).any(|w| w == b"\r\n"), "LF 文件被写成 CRLF");
        std::fs::remove_dir_all(&dir).ok();
    }

    // ── set_path / remove_block ──────────────────────────────────────────

    const ROUTING: &str = r#"# 头注释
server:
  port: 9000

routing:
  strategy: scored
  # 熔断阈值
  fail_threshold: 3
  cooldown_seconds: 600
  auto_discover: true
  scoring:
    enabled: true
    weight_reliability: 50

fallback:
- nvidia
- opencode

adaptive_routing:
  enabled: true
  routing_groups:
    free_cloud:
      enabled: true
      providers:
        - openrouter
        - nvidia
  model_routing: {}
"#;

    fn routing_fixture(tag: &str) -> (ConfigIo, PathBuf) {
        let dir = std::env::temp_dir().join(format!("cfg_rt_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.yaml"), ROUTING).unwrap();
        (ConfigIo::new(&dir), dir)
    }

    fn read_text(dir: &Path) -> String {
        std::fs::read_to_string(dir.join("config.yaml")).unwrap()
    }

    fn yaml(v: &str) -> serde_yaml::Value {
        serde_yaml::from_str(v).unwrap()
    }

    #[test]
    fn set_path_replaces_nested_scalar() {
        let (cio, dir) = routing_fixture("rt_scalar");
        cio.set_path(Target::Config, &["routing", "fail_threshold"], &yaml("5"))
            .unwrap();
        let text = read_text(&dir);
        assert!(text.contains("  fail_threshold: 5"), "{text}");
        assert!(text.contains("# 熔断阈值"), "注释被抹了");
        assert!(text.contains("strategy: scored"), "邻居被动了");
        assert_eq!(text.matches("fail_threshold").count(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn set_path_creates_missing_key() {
        let (cio, dir) = routing_fixture("rt_new");
        cio.set_path(
            Target::Config,
            &["routing", "adaptive_window"],
            &yaml("7"),
        )
        .unwrap();
        let text = read_text(&dir);
        assert!(text.contains("adaptive_window: 7"), "{text}");
        // 插在 routing 段内，不是文件末尾
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        assert_eq!(v["routing"]["adaptive_window"].as_u64(), Some(7));
        assert_eq!(v["routing"]["fail_threshold"].as_u64(), Some(3));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn set_path_creates_nested_group() {
        let (cio, dir) = routing_fixture("rt_group");
        let p = ["adaptive_routing", "routing_groups", "newgrp"];
        cio.set_path(Target::Config, &[p[0], p[1], p[2], "enabled"], &yaml("true"))
            .unwrap();
        cio.set_path(
            Target::Config,
            &[p[0], p[1], p[2], "providers"],
            &yaml("- groq\n- openrouter"),
        )
        .unwrap();
        let text = read_text(&dir);
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        assert_eq!(v["adaptive_routing"]["routing_groups"]["newgrp"]["enabled"], true);
        assert_eq!(
            v["adaptive_routing"]["routing_groups"]["newgrp"]["providers"][0],
            "groq"
        );
        // 旧组不受影响
        assert_eq!(
            v["adaptive_routing"]["routing_groups"]["free_cloud"]["providers"]
                .as_sequence()
                .unwrap()
                .len(),
            2
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn set_path_replaces_list() {
        let (cio, dir) = routing_fixture("rt_list");
        cio.set_path(Target::Config, &["fallback"], &yaml("- groq\n- nvidia"))
            .unwrap();
        let text = read_text(&dir);
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        let items: Vec<&str> = v["fallback"]
            .as_sequence()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap())
            .collect();
        assert_eq!(items, vec!["groq", "nvidia"]);
        assert!(text.contains("routing:"), "后面的段被吞了");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn set_path_noop_does_not_write() {
        let (cio, dir) = routing_fixture("rt_noop");
        let before = std::fs::metadata(dir.join("config.yaml")).unwrap().len();
        cio.set_path(Target::Config, &["routing", "fail_threshold"], &yaml("3"))
            .unwrap();
        assert_eq!(
            std::fs::metadata(dir.join("config.yaml")).unwrap().len(),
            before,
            "无改动却落盘了"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn remove_block_removes_only_that_group() {
        let (cio, dir) = routing_fixture("rt_del");
        cio.set_path(
            Target::Config,
            &["adaptive_routing", "routing_groups", "temp"],
            &yaml("true"),
        )
        .unwrap();
        cio.remove_block(
            Target::Config,
            &["adaptive_routing", "routing_groups", "temp"],
        )
        .unwrap();
        let text = read_text(&dir);
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        assert!(v["adaptive_routing"]["routing_groups"]["temp"].is_null());
        assert!(!v["adaptive_routing"]["routing_groups"]["free_cloud"].is_null());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn remove_block_missing_is_ok() {
        let (cio, dir) = routing_fixture("rt_del2");
        cio.remove_block(Target::Config, &["adaptive_routing", "nope"]).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 规则键带通配符（`Qwen*`）要能写进 `model_routing: {}` 并删掉。
    #[test]
    fn set_path_creates_wildcard_rule() {
        let (cio, dir) = routing_fixture("rt_rule");
        cio.set_path(
            Target::Config,
            &["adaptive_routing", "model_routing", "Qwen*", "preferred_groups"],
            &serde_yaml::from_str("['free_cloud']").unwrap(),
        )
        .unwrap();
        let text = read_text(&dir);
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        assert_eq!(
            v["adaptive_routing"]["model_routing"]["Qwen*"]["preferred_groups"][0],
            serde_yaml::Value::String("free_cloud".into())
        );
        // 不是空 flow map 了
        assert!(!text.contains("model_routing: {}"));
        cio.remove_block(
            Target::Config,
            &["adaptive_routing", "model_routing", "Qwen*"],
        )
        .unwrap();
        let text = read_text(&dir);
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        assert!(v["adaptive_routing"]["model_routing"]["Qwen*"].is_null());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 规则键以 `*` 开头（YAML 必须加引号）也要能识别。
    #[test]
    fn set_path_handles_leading_star_key() {
        let (cio, dir) = routing_fixture("rt_rule2");
        cio.set_path(
            Target::Config,
            &["adaptive_routing", "model_routing", "*suffix", "preferred_providers"],
            &serde_yaml::from_str("['nvidia']").unwrap(),
        )
        .unwrap();
        cio.set_path(
            Target::Config,
            &["adaptive_routing", "model_routing", "*suffix", "preferred_providers"],
            &serde_yaml::from_str("['opencode']").unwrap(),
        )
        .unwrap();
        let text = read_text(&dir);
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        assert_eq!(
            v["adaptive_routing"]["model_routing"]["*suffix"]["preferred_providers"][0],
            serde_yaml::Value::String("opencode".into())
        );
        // 第二次写必须是原地替换，不能多出一个键
        assert_eq!(text.matches("*suffix").count(), 1, "键被重复写入:\n{text}");
        std::fs::remove_dir_all(&dir).ok();
    }


    /// 「新增组」写的就是这一串：在一个已有父段下新建整块（含 bool / 字符串 / 两个列表），
    /// 再改一次必须是原地更新而不是重复建键。对应分组管理弹窗的「＋ 新增」。
    #[test]
    fn create_group_block_then_update() {
        let (cio, dir) = routing_fixture("rt_newgrp");

        // ① 新建路由组块
        cio.set_path(
            Target::Config,
            &["adaptive_routing", "routing_groups", "fast_vision", "enabled"],
            &serde_yaml::from_str("true").unwrap(),
        )
        .unwrap();
        cio.set_path(
            Target::Config,
            &["adaptive_routing", "routing_groups", "fast_vision", "providers"],
            &serde_yaml::from_str("['groq','cloudflare']").unwrap(),
        )
        .unwrap();
        cio.set_path(
            Target::Config,
            &["adaptive_routing", "routing_groups", "fast_vision", "models"],
            &serde_yaml::from_str("['Qwen*','cf/*']").unwrap(),
        )
        .unwrap();

        // ② 新建 Agent 分组块
        cio.set_path(
            Target::Config,
            &["adaptive_routing", "agent_profiles", "reviewer", "enabled"],
            &serde_yaml::from_str("false").unwrap(),
        )
        .unwrap();
        cio.set_path(
            Target::Config,
            &["adaptive_routing", "agent_profiles", "reviewer", "default_auto_model"],
            &serde_yaml::from_str("'tools-auto'").unwrap(),
        )
        .unwrap();
        cio.set_path(
            Target::Config,
            &["adaptive_routing", "agent_profiles", "reviewer", "preferred_tasks"],
            &serde_yaml::from_str("['tools','reasoning']").unwrap(),
        )
        .unwrap();

        let text = read_text(&dir);
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        assert_eq!(v["adaptive_routing"]["routing_groups"]["fast_vision"]["enabled"], serde_yaml::Value::Bool(true));
        assert_eq!(v["adaptive_routing"]["routing_groups"]["fast_vision"]["providers"].as_sequence().unwrap().len(), 2);
        assert_eq!(v["adaptive_routing"]["routing_groups"]["fast_vision"]["models"].as_sequence().unwrap().len(), 2);
        assert_eq!(v["adaptive_routing"]["agent_profiles"]["reviewer"]["enabled"], serde_yaml::Value::Bool(false));
        assert_eq!(v["adaptive_routing"]["agent_profiles"]["reviewer"]["default_auto_model"], serde_yaml::Value::String("tools-auto".into()));
        assert_eq!(v["adaptive_routing"]["agent_profiles"]["reviewer"]["preferred_tasks"].as_sequence().unwrap().len(), 2);
        // 老组不能被碰坏
        assert!(!v["adaptive_routing"]["routing_groups"]["free_cloud"].is_null());

        // ③ 再改一次：必须原地更新，不能重复建键
        cio.set_path(
            Target::Config,
            &["adaptive_routing", "routing_groups", "fast_vision", "enabled"],
            &serde_yaml::from_str("false").unwrap(),
        )
        .unwrap();
        let text = read_text(&dir);
        assert_eq!(text.matches("fast_vision").count(), 1, "组键被重复写入:\n{text}");
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        assert_eq!(v["adaptive_routing"]["routing_groups"]["fast_vision"]["enabled"], serde_yaml::Value::Bool(false));

        // ④ 注释与原有结构不能被抹掉
        assert!(text.contains("# 头注释"), "头部注释丢失");

        // ⑤ 删除整块
        cio.remove_block(Target::Config, &["adaptive_routing", "routing_groups", "fast_vision"]).unwrap();
        cio.remove_block(Target::Config, &["adaptive_routing", "agent_profiles", "reviewer"]).unwrap();
        let text = read_text(&dir);
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        assert!(v["adaptive_routing"]["routing_groups"]["fast_vision"].is_null());
        assert!(v["adaptive_routing"]["agent_profiles"]["reviewer"].is_null());
        assert!(!v["adaptive_routing"]["routing_groups"]["free_cloud"].is_null());
        std::fs::remove_dir_all(&dir).ok();
    }
