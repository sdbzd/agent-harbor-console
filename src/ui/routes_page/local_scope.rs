//! Explicit, local-only route configuration scope. It never authorizes an HTTP action.
use super::ConfigIo;
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};
use crate::gateway::{RouteView, RouteGroupView};
use crate::kernel::routes::{
    CfgDraft, GroupEdit, GroupKind, RouteGroup, AgentGroup, split_csv,
    file_enabled_from_value, file_routes_from_value, file_groups_from_value,
    load_groups_from_value, load_agent_groups_from_value, provider_names_from_value,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct RouteRevision(usize, u64, u64);

// Private randomized change detector; no plaintext or hash is shown in UI/logs.
// This is an ordinary edit-conflict check, not a lock against a same-user race.
pub(crate) struct LocalRouteScope {
    pub(super) io: ConfigIo,
    seeds: [RandomState; 2],
    pub(super) revision: RouteRevision,
    failed_write: bool,
    invalidated: Option<String>,
    last_validation: Instant,
    pub(super) views: LocalViews,
}

pub(super) struct LocalViews {
    pub(super) routes: Vec<RouteView>,
    pub(super) groups: Vec<RouteGroupView>,
    pub(super) intent: std::collections::HashMap<(String,String),bool>,
    pub(super) group_cfg: Vec<RouteGroup>,
    pub(super) agent_cfg: Vec<AgentGroup>,
    pub(super) provider_names: Vec<String>,
}
impl LocalViews {
    fn from_document(doc: &serde_yaml::Value) -> Self {
        Self {
            routes: file_routes_from_value(doc),
            groups: file_groups_from_value(doc),
            intent: file_enabled_from_value(doc),
            group_cfg: load_groups_from_value(doc),
            agent_cfg: load_agent_groups_from_value(doc),
            provider_names: provider_names_from_value(doc),
        }
    }
}

#[derive(Clone,Copy,PartialEq,Eq)]
enum EditKind { Scalar, List, Remove }
#[derive(Clone)]
pub(super) struct EditPath { keys: Vec<String>, kind: EditKind }
impl EditPath {
    pub(super) fn set(keys: &[&str]) -> Self {
        Self::new(keys,EditKind::Scalar)
    }
    fn list(keys: &[&str]) -> Self {
        Self::new(keys,EditKind::List)
    }
    pub(super) fn remove(keys: &[&str]) -> Self {
        Self::new(keys,EditKind::Remove)
    }
    fn new(keys:&[&str],kind:EditKind)->Self {
        Self { keys:keys.iter().map(|s|(*s).to_owned()).collect(),kind }
    }
}


pub(super) fn local_scope_error() -> String {
    crate::kernel::i18n::t("本地路由配置目录或文件未确认，请检查 config.yaml。").into()
}
fn revision_error() -> String {
    crate::kernel::i18n::t("本地路由配置已变化，旧草稿作废；请重新打开本地编辑。").into()
}
fn layout_error() -> String {
    crate::kernel::i18n::t("本地 YAML 布局不支持定点修改，请使用标准缩进映射。").into()
}
fn failed_write_error() -> String {
    crate::kernel::i18n::t("本地路由写入失败，可能已有部分字段落盘；请核对文件后重新打开。").into()
}

pub(super) fn regular_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return false; };
    if !meta.file_type().is_file() || meta.file_type().is_symlink() { return false; }
    #[cfg(windows)] {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 { return false; }
    }
    true
}

fn read_document(io: &ConfigIo, seeds: &[RandomState; 2]) -> Result<(RouteRevision, String, serde_yaml::Value), String> {
    const MAX_CONFIG_BYTES: u64 = 16 * 1024 * 1024;
    let path = io.config_path();
    if !regular_file(&path) { return Err(local_scope_error()); }
    let mut bytes = Vec::new();
    std::fs::File::open(&path).map_err(|_| local_scope_error())?
        .take(MAX_CONFIG_BYTES + 1).read_to_end(&mut bytes).map_err(|_| local_scope_error())?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES { return Err(local_scope_error()); }
    let revision = RouteRevision(bytes.len(), seeds[0].hash_one(&bytes), seeds[1].hash_one(&bytes));
    let doc: serde_yaml::Value = serde_yaml::from_slice(&bytes).map_err(|_| local_scope_error())?;
    if !doc.is_mapping() { return Err(local_scope_error()); }
    if !known_mapping_shapes(&doc) { return Err(local_scope_error()); }
    let text = String::from_utf8(bytes).map_err(|_| local_scope_error())?;
    Ok((revision, text, doc))
}

// Missing optional sections use their existing documented defaults. A
// present but wrongly typed mapping or enabled flag is not a default.
fn known_mapping_shapes(doc: &serde_yaml::Value) -> bool {
    for path in [
        &["routing"][..], &["routing","scoring"], &["adaptive_routing"],
        &["adaptive_routing","routing_groups"], &["adaptive_routing","agent_profiles"],
        &["adaptive_routing","model_routing"], &["providers"],
    ] {
        let mut opt = Some(doc);
        for key in path { opt = opt.and_then(|v| v.get(*key)); }
        if opt.is_some_and(|v| !v.is_mapping() && !v.is_null()) { return false; }
    }
    if doc.get("adaptive_routing").and_then(|v|v.get("enabled")).is_some_and(|v| !v.is_bool()) {
        return false;
    }
    for path in [
        &["providers"][..], &["adaptive_routing","routing_groups"],
        &["adaptive_routing","agent_profiles"], &["adaptive_routing","model_routing"],
    ] {
        let mut value = doc;
        for key in path { value = &value[*key]; }
        if let Some(mapping) = value.as_mapping() {
            for (name,row) in mapping {
                if name.as_str().is_none_or(|n| n.is_empty()) || !row.is_mapping() ||
                    ((path == &["adaptive_routing","routing_groups"][..] ||
                        path == &["adaptive_routing","agent_profiles"][..]) &&
                        row.get("enabled").is_some_and(|v| !v.is_bool())) {
                    return false;
                }
            }
        }
    }
    true
}

// Validate only the exact paths a logical action will edit. A valid
// unrelated flow map or quoted key cannot block an independent switch.
// Existing text writer understands canonical/bare keys; an existing target
// it cannot locate is rejected, never re-created under another spelling.
fn layout_supported(text: &str, doc: &serde_yaml::Value, edits: &[EditPath]) -> bool {
    use crate::config_io::{path_block, split_lines, yaml_scalar};
    let lines = split_lines(text);
    fn check_parent(lines: &[String], keys: &[&str], value: &serde_yaml::Value, can_expand_empty: bool) -> bool {
        if !value.is_mapping() && !value.is_null() { return false; }
        let Some((start,end)) = path_block(lines,keys) else { return false; };
        let indent = 2 * (keys.len()-1);
        let name = keys[keys.len()-1];
        let pad = " ".repeat(indent);
        let line = lines[start].trim_end();
        let canonical = format!("{pad}{}:", yaml_scalar(name));
        let bare = format!("{pad}{name}:");
        let empty_flow = value.as_mapping().is_some_and(|m|m.is_empty()) &&
            can_expand_empty && (line==format!("{canonical} {{}}") || line==format!("{bare} {{}}"));
        if line != canonical && line != bare && !empty_flow { return false; }
        // A nonempty intermediate map must be the exact parsed subtree; no
        // alias/comment/alternate indentation is silently overwritten.
        let fragment = lines[start..end].iter().map(|l| {
            if l.trim().is_empty() { "" }
            else if l.starts_with(pad.as_str()) { &l[indent..] }
            else { l.as_str() }
        }).collect::<Vec<_>>().join("\n");
        let Ok(parsed) = serde_yaml::from_str::<serde_yaml::Value>(&fragment) else { return false; };
        parsed.as_mapping().is_some_and(|m| m.len()==1) && parsed.get(name)==Some(value)
    }
    for edit in edits {
        if edit.keys.is_empty() { return false; }
        let keys = edit.keys.iter().map(String::as_str).collect::<Vec<_>>();
        let mut value = doc;
        let mut absent = false;
        for depth in 0..keys.len()-1 {
            let prefix=&keys[..=depth];
            let Some(next) = value.get(keys[depth]) else {
                if path_block(&lines,prefix).is_some() { return false; }
                absent=true;
                break;
            };
            // ensure_block converts an empty flow map only at an intermediate
            // parent, never at the last parent. Refuse that exact unsupported
            // write; unrelated valid flow maps are irrelevant.
            let can_expand_empty = edit.kind!=EditKind::Remove && depth+2 < keys.len();
            if !check_parent(&lines,prefix,next,can_expand_empty) { return false; }
            value=next;
        }
        if absent { continue; }
        let leaf=keys[keys.len()-1];
        match value.get(leaf) {
            Some(value) => {
                let Some((start,end))=path_block(&lines,&keys) else { return false; };
                if edit.kind!=EditKind::Remove && value.is_mapping() { return false; }
                if edit.kind==EditKind::Scalar {
                    // Legacy set_scalar replaces one line, not a multi-line
                    // value. Reject only the actual scalar target before
                    // the logical action writes even its first field.
                    if value.is_sequence() { return false; }
                    let line=lines[start].trim_start();
                    let canonical=format!("{}:",yaml_scalar(leaf));
                    let bare=format!("{leaf}:");
                    let Some(tail)=line.strip_prefix(canonical.as_str()).or_else(||line.strip_prefix(bare.as_str())) else { return false; };
                    let tail=tail.trim_start();
                    // A block scalar can contain literal '#' lines that are
                    // not comments. Reject the block syntax itself as well.
                    if tail.starts_with('|') || tail.starts_with('>') ||
                        tail.starts_with('&') || tail.starts_with('!') { return false; }
                    // A quoted/plain continuation can also hide what looks
                    // like a comment. The header alone must parse to the
                    // exact existing scalar, not merely valid YAML.
                    let Ok(header)=serde_yaml::from_str::<serde_yaml::Value>(line) else { return false; };
                    if header.get(leaf)!=Some(value) { return false; }
                    if lines[start+1..end].iter().any(|l| {
                        let t=l.trim_start();
                        !t.is_empty() && !t.starts_with('#')
                    }) { return false; }
                }
            }
            None if path_block(&lines,&keys).is_some() => return false,
            _=>(),
        }
    }
    true
}

// Mirror the existing route-domain diff decisions so validation precedes
// every potentially partial multi-field write. Keep this list synchronized
// with RouteCfg::save / save_rules; the actual writer remains unchanged.
pub(super) fn cfg_paths(d: &CfgDraft) -> Vec<EditPath> {
    let mut paths=Vec::new();
    macro_rules! field { ($field:ident, $($key:literal),+) => {
        if d.cur.$field != d.orig.$field { paths.push(EditPath::set(&[$($key),+])); }
    }; }
    field!(strategy,"routing","strategy");
    field!(fail_threshold,"routing","fail_threshold");
    field!(cooldown_seconds,"routing","cooldown_seconds");
    field!(auto_discover,"routing","auto_discover");
    field!(scoring_enabled,"routing","scoring","enabled");
    field!(min_reliability,"routing","scoring","min_reliability");
    field!(w_rel,"routing","scoring","weight_reliability");
    field!(w_spd,"routing","scoring","weight_speed");
    field!(w_int,"routing","scoring","weight_intelligence");
    field!(adaptive_enabled,"adaptive_routing","enabled");
    field!(allow_paid,"adaptive_routing","allow_paid");
    field!(candidate_limit,"adaptive_routing","candidate_limit");
    field!(learning_window_days,"adaptive_routing","learning_window_days");
    if d.cur.fallback != d.orig.fallback { paths.push(EditPath::list(&["fallback"])); }
    for old in &d.rules_orig {
        if !d.rules.iter().any(|r|r.key==old.key) {
            paths.push(EditPath::remove(&["adaptive_routing","model_routing",&old.key]));
        }
    }
    for cur in &d.rules {
        let old=d.rules_orig.iter().find(|r|r.key==cur.key);
        if old.map(|o|o.groups.as_slice())!=Some(cur.groups.as_slice()) {
            paths.push(EditPath::list(&["adaptive_routing","model_routing",&cur.key,"preferred_groups"]));
        }
        if old.map(|o|o.providers.as_slice())!=Some(cur.providers.as_slice()) {
            paths.push(EditPath::list(&["adaptive_routing","model_routing",&cur.key,"preferred_providers"]));
        }
    }
    paths
}

pub(super) fn group_name_error(e:&GroupEdit, views:&LocalViews)->Option<String> {
    let name=e.name.trim();
    if name.is_empty() { return Some(crate::kernel::i18n::t("组名不能为空").into()); }
    let collision=e.orig.as_deref()!=Some(name) && match e.kind {
        GroupKind::Routing=>views.group_cfg.iter().any(|g|g.name==name),
        GroupKind::Agent=>views.agent_cfg.iter().any(|g|g.name==name),
    };
    collision.then(||crate::kernel::i18n::t("目标组名已存在，请选择其他名称。").into())
}

pub(super) fn group_paths(e: &GroupEdit, views: &LocalViews) -> Vec<EditPath> {
    let name=e.name.trim();
    let mut paths=Vec::new();
    if let Some(old)=e.orig.as_deref().filter(|old|*old!=name) {
        let mut root=e.kind.path().to_vec();
        root.push(old);
        paths.push(EditPath::remove(&root));
    }
    let mut root=e.kind.path().to_vec();
    root.push(name);
    let mut set=|leaf:&str, kind:EditKind| {
        let mut keyed=root.clone(); keyed.push(leaf);
        paths.push(EditPath::new(&keyed,kind));
    };
    // save_group re-reads the original group. Only same-name editing matches
    // the old row in save_groups/save_agent_groups; new and rename write all.
    let same_name=e.orig.as_deref()==Some(name);
    match e.kind {
        GroupKind::Routing => {
            let old=views.group_cfg.iter().find(|g|same_name&&g.name==name);
            if old.map(|g|g.enabled)!=Some(e.enabled) { set("enabled",EditKind::Scalar); }
            if old.map(|g|g.providers.as_slice())!=Some(e.providers.as_slice()) { set("providers",EditKind::List); }
            let models=split_csv(&e.models_text);
            if old.map(|g|g.models.as_slice())!=Some(models.as_slice()) { set("models",EditKind::List); }
            if old.map(|g|g.allow_paid)!=Some(e.allow_paid) {
                if e.allow_paid.is_some() { set("allow_paid",EditKind::Scalar); }
                else if old.and_then(|g|g.allow_paid).is_some() { set("allow_paid",EditKind::Remove); }
            }
            if old.map(|g|g.candidate_limit)!=Some(e.candidate_limit) {
                if e.candidate_limit.is_some() { set("candidate_limit",EditKind::Scalar); }
                else if old.and_then(|g|g.candidate_limit).is_some() { set("candidate_limit",EditKind::Remove); }
            }
        }
        GroupKind::Agent => {
            let old=views.agent_cfg.iter().find(|g|same_name&&g.name==name);
            if old.map(|g|g.enabled)!=Some(e.enabled) { set("enabled",EditKind::Scalar); }
            if old.map(|g|g.auto_model.as_str())!=Some(e.auto_model.trim()) { set("default_auto_model",EditKind::Scalar); }
            let tasks=split_csv(&e.tasks_text);
            if old.map(|g|g.tasks.as_slice())!=Some(tasks.as_slice()) { set("preferred_tasks",EditKind::List); }
            if old.map(|g|g.groups.as_slice())!=Some(e.groups.as_slice()) { set("provider_groups",EditKind::List); }
        }
    }
    paths
}

impl LocalRouteScope {
    pub(super) fn enter(root: &ConfigIo) -> Result<Self, String> {
        let dir = root.dir().canonicalize().map_err(|_| local_scope_error())?;
        let io = ConfigIo::new(dir);
        let seeds = [RandomState::new(), RandomState::new()];
        let (revision, _, doc) = read_document(&io, &seeds)?;
        let views=LocalViews::from_document(&doc);
        Ok(Self { io, seeds, revision, failed_write: false, invalidated:None, last_validation:Instant::now(), views })
    }

    pub(super) fn validate(&self, root: &ConfigIo) -> Result<(), String> {
        self.read_current(root, self.revision).map(|_| ())
    }

    #[cfg(test)]
    pub(super) fn expire_poll_for_test(&mut self) {
        self.last_validation=Instant::now()-Duration::from_secs(1);
    }

    pub(super) fn poll_validate(&mut self, root:&ConfigIo) -> Result<(),String> {
        if self.failed_write || self.invalidated.is_some() || self.last_validation.elapsed()>=Duration::from_millis(500) {
            self.validate(root)?;
            self.last_validation=Instant::now();
        }
        Ok(())
    }

    fn read_current(&self, root: &ConfigIo, expected: RouteRevision)
        -> Result<(String, serde_yaml::Value), String>
    {
        if self.failed_write { return Err(failed_write_error()); }
        if let Some(e)=&self.invalidated { return Err(e.clone()); }
        if root.dir().canonicalize().ok().as_deref() != Some(self.io.dir()) {
            return Err(local_scope_error());
        }
        if expected != self.revision { return Err(revision_error()); }
        let (current,text,doc) = read_document(&self.io,&self.seeds)?;
        if current != expected { return Err(revision_error()); }
        Ok((text,doc))
    }

    // Re-check everything at the actual write boundary. The existing route
    // writers can perform more than one commit per action; treat a failure as
    // potentially partial and require reopening, rather than promising rollback.
    pub(super) fn apply<T>(&mut self, root: &ConfigIo, expected: RouteRevision,
        edits: &[EditPath], mutate: impl FnOnce(&ConfigIo) -> Result<T, String>) -> Result<T, String>
    {
        let (text,doc) = match self.read_current(root,expected) {
            Ok(read)=>read,
            Err(e)=>{ self.invalidated=Some(e.clone()); return Err(e); }
        };
        if !layout_supported(&text,&doc,edits) { return Err(layout_error()); }
        let path = self.io.config_path();
        match std::fs::symlink_metadata(path.with_extension("yaml.tmp")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            _ => return Err(local_scope_error()),
        }
        for entry in std::fs::read_dir(self.io.dir()).map_err(|_| local_scope_error())? {
            let entry = entry.map_err(|_| local_scope_error())?;
            if entry.file_name().to_string_lossy().starts_with("config.yaml.bak-") && !regular_file(&entry.path()) {
                return Err(local_scope_error());
            }
        }
        // An ordinary intervening edit before the writer enters must not be
        // accepted. There remains an existing same-user race after this check.
        if let Err(e)=self.read_current(root,expected) {
            self.invalidated=Some(e.clone());
            return Err(e);
        }
        self.failed_write = true;
        let result = mutate(&self.io).map_err(|_| failed_write_error())?;
        let (revision,_,doc) = read_document(&self.io,&self.seeds).map_err(|_| failed_write_error())?;
        self.revision = revision;
        self.views = LocalViews::from_document(&doc);
        self.last_validation = Instant::now();
        self.failed_write = false;
        Ok(result)
    }

    
}

/// Explicit editor for Core's top-level agents.<name>.default_model.
/// The runtime overview is never used to populate these rows.
pub(crate) struct LocalAgentModelRow {
    pub name: String,
    pub current: String,
    pub draft: String,
}
pub(crate) struct LocalAgentModelEditor {
    scope: LocalRouteScope,
    pub rows: Vec<LocalAgentModelRow>,
}
impl LocalAgentModelEditor {
    pub(crate) fn enter(root: &ConfigIo) -> Result<Self, String> {
        let scope = LocalRouteScope::enter(root)?;
        let (_, doc) = scope.read_current(root, scope.revision)?;
        let mut rows = Vec::new();
        if let Some(agents) = doc.get("agents") {
            let invalid = || crate::kernel::i18n::t("本地 Agent 配置格式无效，请检查 config.yaml。").to_owned();
            let agents = agents.as_mapping().ok_or_else(invalid)?;
            for (key, value) in agents {
                let name = key.as_str().filter(|n| !n.trim().is_empty()).ok_or_else(invalid)?;
                let model = value.get("default_model").and_then(|v| v.as_str()).ok_or_else(invalid)?;
                rows.push(LocalAgentModelRow { name: name.to_owned(), current: model.to_owned(), draft: model.to_owned() });
            }
        }
        rows.sort_by(|a,b| a.name.cmp(&b.name));
        Ok(Self { scope, rows })
    }

    pub(crate) fn path(&self) -> std::path::PathBuf { self.scope.io.config_path() }
    pub(crate) fn poll_validate(&mut self, root: &ConfigIo) -> Result<(), String> {
        self.scope.poll_validate(root)
    }
    pub(crate) fn save(&mut self, root: &ConfigIo, name: &str, model: &str) -> Result<(), String> {
        let row = self.rows.iter_mut().find(|r| r.name == name)
            .ok_or_else(|| crate::kernel::i18n::t("本地 Agent 配置格式无效，请检查 config.yaml。").to_owned())?;
        if model.trim().is_empty() {
            return Err(crate::kernel::i18n::t("默认模型不能为空。").to_owned());
        }
        let path = ["agents", name, "default_model"];
        let rev = self.scope.revision;
        self.scope.apply(root, rev, &[EditPath::set(&path)], |io| {
            io.set_path(crate::config_io::Target::Config, &path, &serde_yaml::Value::String(model.to_owned()))
        })?;
        row.current = model.to_owned();
        row.draft = model.to_owned();
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn agent_default_model_editor_uses_local_identity_and_rejects_stale_or_foreign_file() {
    let a = tests::Temp::new(); let b = tests::Temp::new();
    let config = "agents:\n  local:\n    default_model: old-local\nadaptive_routing:\n  agent_profiles:\n    local:\n      default_auto_model: unrelated\n";
    a.put(config); b.put(config);
    let root = a.io();
    let mut editor = LocalAgentModelEditor::enter(&root).unwrap();
    assert_eq!(editor.rows.len(), 1);
    assert_eq!(editor.rows[0].current,"old-local");
    assert!(editor.save(&root,"remote-only","wrong").is_err());
    assert_eq!(std::fs::read_to_string(root.config_path()).unwrap(),config);
    editor.save(&root,"local","new-local").unwrap();
    let saved=std::fs::read_to_string(root.config_path()).unwrap();
    let doc: serde_yaml::Value = serde_yaml::from_str(&saved).unwrap();
    assert_eq!(doc["agents"]["local"]["default_model"].as_str(),Some("new-local"));
    assert_eq!(doc["adaptive_routing"]["agent_profiles"]["local"]["default_auto_model"].as_str(),Some("unrelated"));
    assert_eq!(editor.rows[0].current,"new-local");
    assert!(editor.save(&b.io(),"local","wrong-dir").is_err());
    assert_eq!(std::fs::read_to_string(b.io().config_path()).unwrap(),config);
    let mut editor=LocalAgentModelEditor::enter(&root).unwrap();
    a.put(&(saved.clone()+"# external edit\n"));
    let before=std::fs::read(root.config_path()).unwrap();
    assert!(editor.save(&root,"local","stale").is_err());
    assert_eq!(std::fs::read(root.config_path()).unwrap(),before);
}

#[cfg(test)]
#[test]
fn agent_default_model_editor_rejects_invalid_shape_and_unsupported_scalar_layout() {
    let a=tests::Temp::new();
    let root=a.io();
    a.put("agents:\n  bad:\n    default_model: false\n");
    assert!(LocalAgentModelEditor::enter(&root).is_err());
    a.put("agents:\n  local:\n    default_model: |-\n      old-local\n");
    let before=std::fs::read(root.config_path()).unwrap();
    let mut editor=LocalAgentModelEditor::enter(&root).unwrap();
    assert!(editor.save(&root,"local","new").is_err());
    assert_eq!(std::fs::read(root.config_path()).unwrap(),before);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config_io::Target;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    pub(crate) struct Temp(PathBuf);
    impl Temp {
        pub(crate) fn new() -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let name = format!("fag-route-scope-{}-{}-{}", std::process::id(),
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(),
                SEQ.fetch_add(1,Ordering::Relaxed));
            let path = std::env::temp_dir().join(name);
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
        pub(crate) fn io(&self) -> ConfigIo { ConfigIo::new(self.0.clone()) }
        pub(crate) fn put(&self, text: &str) { std::fs::write(self.0.join("config.yaml"),text).unwrap(); }
    }
    impl Drop for Temp {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    pub(crate) const CONFIG: &str = "providers:\n  local:\n    enabled: true\nadaptive_routing:\n  enabled: false\n  routing_groups:\n    group:\n      enabled: true\n";

    #[test]
    fn route_local_revision_rejects_other_directory_and_external_edit_before_write() {
        let a=Temp::new(); let b=Temp::new(); a.put(CONFIG); b.put(CONFIG);
        let root=a.io(); let mut scope=LocalRouteScope::enter(&root).unwrap();
        let old=scope.revision;
        assert!(scope.apply(&b.io(),old,&[],|_| -> Result<(),String> { panic!("wrong directory write") }).is_err());
        assert!(scope.validate(&root).is_err());
        let mut scope=LocalRouteScope::enter(&root).unwrap(); let old=scope.revision;
        let before=std::fs::read(root.config_path()).unwrap();
        scope.apply(&root,old,&[EditPath::set(&["providers","local","enabled"])],|io|io.set_path(Target::Config,&["providers","local","enabled"],&serde_yaml::Value::Bool(false))).unwrap();
        assert_ne!(before,std::fs::read(root.config_path()).unwrap());
        assert!(scope.apply(&root,old,&[],|_| -> Result<(),String> { panic!("old revision write") }).is_err());
        let mut scope=LocalRouteScope::enter(&root).unwrap();
        let latest=scope.revision;
        a.put(&(CONFIG.to_owned()+"# intervening edit\n"));
        let after=std::fs::read(root.config_path()).unwrap();
        assert!(scope.apply(&root,latest,&[],|_| -> Result<(),String> { panic!("external edit write") }).is_err());
        assert_eq!(after,std::fs::read(root.config_path()).unwrap());
        assert_eq!(std::fs::read(b.io().config_path()).unwrap(),CONFIG.as_bytes());
    }

    #[test]
    fn route_local_scope_rejects_flow_map_and_temp_before_write() {
        let a=Temp::new(); a.put("providers: { local: { enabled: true } }\n");
        let root=a.io(); let mut scope=LocalRouteScope::enter(&root).unwrap();
        let expected=scope.revision;
        assert!(scope.apply(&root,expected,&[EditPath::set(&["providers","local","enabled"])],|_| -> Result<(),String> { panic!("flow map mutation") }).is_err());
        a.put(CONFIG);
        let mut scope=LocalRouteScope::enter(&root).unwrap(); let expected=scope.revision;
        std::fs::write(root.config_path().with_extension("yaml.tmp"),b"occupied").unwrap();
        assert!(scope.apply(&root,expected,&[EditPath::set(&["providers","local","enabled"])],|_| -> Result<(),String> { panic!("occupied temp mutation") }).is_err());
        assert_eq!(std::fs::read(root.config_path()).unwrap(),CONFIG.as_bytes());
    }
    #[test]
    fn local_route_defaults_match_core_and_invalid_provider_is_unknown() {
        let dir=Temp::new();
        dir.put("providers:\n  inferred: {}\n  off:\n    enabled: false\n  bad:\n    enabled: nope\n");
        let io=dir.io();
        let scope=LocalRouteScope::enter(&io).unwrap();
        let intent=&scope.views.intent;
        assert_eq!(intent.get(&("provider".into(),"inferred".into())),Some(&true));
        assert_eq!(intent.get(&("provider".into(),"off".into())),Some(&false));
        assert!(!intent.contains_key(&("provider".into(),"bad".into())));
        assert_eq!(intent.get(&("auto".into(),"auto".into())),Some(&false));
        let cfg=crate::kernel::routes::RouteCfg::load(&io);
        assert_eq!(cfg.strategy,"least_rate");
        assert!(!cfg.adaptive_enabled);
        dir.put("providers:\n  inferred: {}\n  off:\n    enabled: false\n  bad:\n    enabled: nope\nadaptive_routing:\n  enabled: true\n");
        let scope=LocalRouteScope::enter(&io).unwrap();
        let auto=scope.views.routes.iter().find(|r|r.kind=="auto").unwrap();
        assert_eq!(auto.providers,vec!["inferred".to_owned()]);
        assert!(scope.views.routes.iter().find(|r|r.name=="inferred").unwrap().enabled);
        assert!(!scope.views.routes.iter().find(|r|r.name=="off").unwrap().enabled);
    }

    #[test]
    fn local_route_targeted_layout_preserves_unrelated_flow_and_quoted_mapping() {
        let dir=Temp::new();
        dir.put("providers:\n  local:\n    enabled: true\nrouting: {}\nadaptive_routing:\n  routing_groups: {}\n  model_routing:\n    'org/model:free':\n      preferred_groups: []\n");
        let io=dir.io(); let mut scope=LocalRouteScope::enter(&io).unwrap();
        let revision=scope.revision;
        scope.apply(&io,revision,&[EditPath::set(&["providers","local","enabled"])],|io|
            io.set_path(Target::Config,&["providers","local","enabled"],&serde_yaml::Value::Bool(false))).unwrap();
        let before=std::fs::read_to_string(io.config_path()).unwrap();
        assert!(before.contains("routing_groups: {}") && before.contains("'org/model:free':"));
        let revision=scope.revision;
        // The legacy writer cannot expand a final empty flow parent safely.
        // Refuse only this precise action, leaving the unrelated editor active.
        assert!(scope.apply(&io,revision,&[EditPath::set(&["routing","strategy"])],|_|
            -> Result<(),String>{panic!("unsupported exact path must not write")}).is_err());
        assert!(scope.validate(&io).is_ok());
        assert_eq!(std::fs::read_to_string(io.config_path()).unwrap(),before);
        let mut draft=GroupEdit::new(GroupKind::Routing);
        draft.name="new-group".into();
        draft.providers=vec!["local".into()];
        let edits=group_paths(&draft,&scope.views);
        // The empty routing_groups map is an intermediate parent, which the
        // legacy writer can expand. Other leaves and quoted rule remain intact.
        scope.apply(&io,revision,&edits,|io|crate::kernel::routes::save_group(io,&draft)).unwrap();
        assert!(scope.views.group_cfg.iter().any(|g|g.name=="new-group"));
        let after=std::fs::read_to_string(io.config_path()).unwrap();
        assert!(after.contains("routing: {}") && after.contains("'org/model:free':"));
    }

    #[test]
    fn local_route_group_name_prevalidation_rejects_empty_and_existing_destination() {
        let dir=Temp::new(); dir.put("adaptive_routing:\n  routing_groups:\n    a:\n      enabled: true\n    b:\n      enabled: false\n");
        let scope=LocalRouteScope::enter(&dir.io()).unwrap();
        let mut draft=GroupEdit::new(GroupKind::Routing);
        assert!(group_name_error(&draft,&scope.views).is_some());
        draft.orig=Some("a".into()); draft.name=" b ".into();
        assert!(group_name_error(&draft,&scope.views).is_some());
        draft.name="a".into(); assert!(group_name_error(&draft,&scope.views).is_none());
        draft.name="c".into(); assert!(group_name_error(&draft,&scope.views).is_none());
        assert!(scope.validate(&dir.io()).is_ok());
    }

    #[test]
    fn route_multiline_scalar_preflight_refuses_before_any_field_but_unrelated_write_succeeds() {
        let dir=Temp::new();
        let original="providers:\n  local:\n    enabled: true\nadaptive_routing:\n  agent_profiles:\n    agent-a:\n      enabled: true\n      default_auto_model: >-\n        org/model\n  model_routing:\n    rule-a:\n      enabled: not-a-routing-rule-flag\n      preferred_groups: []\n";
        dir.put(original);
        let io=dir.io();
        // model_routing's unknown enabled field is outside this edit's domain.
        let mut scope=LocalRouteScope::enter(&io).unwrap();
        let agent=scope.views.agent_cfg.iter().find(|a|a.name=="agent-a").unwrap();
        assert_eq!(agent.auto_model,"org/model");
        let mut draft=GroupEdit::of_agent(agent);
        draft.enabled=false; // first legacy writer field would commit
        draft.auto_model="other/model".into(); // later scalar is multi-line
        let edits=group_paths(&draft,&scope.views);
        assert_eq!(edits.len(),2);
        let revision=scope.revision;
        assert!(scope.apply(&io,revision,&edits,|_|
            -> Result<usize,String>{panic!("preflight must reject before the first mutation")}).is_err());
        assert_eq!(std::fs::read_to_string(io.config_path()).unwrap(),original);
        assert!(scope.validate(&io).is_ok());
        assert_eq!(std::fs::read_dir(io.dir()).unwrap().count(),1);
        // Same group, only an independent single-line scalar changes: the
        // unrelated multi-line field and unknown rule key remain untouched.
        draft.auto_model="org/model".into();
        let edits=group_paths(&draft,&scope.views);
        assert_eq!(edits.len(),1);
        scope.apply(&io,revision,&edits,|io|crate::kernel::routes::save_group(io,&draft)).unwrap();
        let changed=std::fs::read_to_string(io.config_path()).unwrap();
        assert_eq!(changed,original.replacen("      enabled: true","      enabled: false",1));
        assert!(scope.validate(&io).is_ok());
    }

    #[test]
    fn deleting_last_route_maps_preserves_pinned_typed_map_deserialization() {
        // Core AdaptiveRoutingConfig uses serde(default) HashMap fields for
        // these three parents, not Value or Option. serde_yaml 0.9.34 accepts
        // Value::Null as an empty map in from_value (the Core loading path).
        // Exercise actual last-item delete writers with that exact container
        // contract, rather than guessing from YAML surface syntax.
        #[derive(serde::Deserialize)]
        struct Adaptive {
            #[serde(default)] routing_groups: std::collections::HashMap<String,serde_yaml::Value>,
            #[serde(default)] agent_profiles: std::collections::HashMap<String,serde_yaml::Value>,
            #[serde(default)] model_routing: std::collections::HashMap<String,serde_yaml::Value>,
        }
        #[derive(serde::Deserialize)]
        struct Root { adaptive_routing: Adaptive }
        let dir=Temp::new();
        dir.put("adaptive_routing:\n  routing_groups:\n    group-a:\n      enabled: true\n  agent_profiles:\n    agent-a:\n      enabled: true\n  model_routing:\n    model-a:\n      preferred_groups: []\n");
        let io=dir.io();
        let mut scope=LocalRouteScope::enter(&io).unwrap();
        let revision=scope.revision;
        let edits=[
            EditPath::remove(&["adaptive_routing","routing_groups","group-a"]),
            EditPath::remove(&["adaptive_routing","agent_profiles","agent-a"]),
            EditPath::remove(&["adaptive_routing","model_routing","model-a"]),
        ];
        let rules=crate::kernel::routes::load_rules(&io);
        scope.apply(&io,revision,&edits,|io| {
            crate::kernel::routes::delete_group(io,GroupKind::Routing,"group-a")?;
            crate::kernel::routes::delete_group(io,GroupKind::Agent,"agent-a")?;
            crate::kernel::routes::save_rules(io,&[],&rules)?;
            Ok(())
        }).unwrap();
        let actual=std::fs::read_to_string(io.config_path()).unwrap();
        assert!(actual.contains("  routing_groups:\n") && actual.contains("  agent_profiles:\n") &&
            actual.lines().any(|l|l=="  model_routing:"));
        let parsed:serde_yaml::Value=serde_yaml::from_str(&actual).unwrap();
        for key in ["routing_groups","agent_profiles","model_routing"] {
            assert!(parsed["adaptive_routing"][key].is_null());
        }
        let typed:Root=serde_yaml::from_value(parsed).unwrap();
        assert!(typed.adaptive_routing.routing_groups.is_empty());
        assert!(typed.adaptive_routing.agent_profiles.is_empty());
        assert!(typed.adaptive_routing.model_routing.is_empty());
        let explicit:serde_yaml::Value=serde_yaml::from_str("adaptive_routing:\n  routing_groups: null\n").unwrap();
        let typed_explicit:Root=serde_yaml::from_value(explicit).unwrap();
        assert!(typed_explicit.adaptive_routing.routing_groups.is_empty());
        assert!(scope.validate(&io).is_ok());
    }

}
