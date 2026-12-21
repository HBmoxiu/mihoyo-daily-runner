use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

use crate::config::ProjectPaths;
use crate::core::engine::WorkflowDefinition;
use crate::modules::{get_installed_manifest, list_installed_manifests, ModuleManifest};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecommendedTemplate {
    pub relative_path: String,
    pub display_name: String,
    pub description: String,
    pub default_roi: [f64; 4],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateStatusItem {
    pub game_id: String,
    pub relative_path: String,
    pub display_name: String,
    pub description: String,
    pub default_roi: [f64; 4],
    pub exists: bool,
    pub ref_width: u32,
    pub ref_height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameSpec {
    pub game_id: String,
    pub display_name: String,
    pub version: String,
    pub description: String,
    pub process_name: String,
    pub title_keywords: Vec<String>,
    pub discovery_subdirs: Vec<String>,
    pub registry_dir_hints: Vec<String>,
    pub workflow_file: String,
    pub recommended_templates: Vec<RecommendedTemplate>,
}

impl From<ModuleManifest> for GameSpec {
    fn from(m: ModuleManifest) -> Self {
        Self {
            game_id: m.id,
            display_name: m.display_name,
            version: m.version,
            description: m.description,
            process_name: m.process_name,
            title_keywords: m.title_keywords,
            discovery_subdirs: m.discovery_subdirs,
            registry_dir_hints: m.registry_dir_hints,
            workflow_file: m.workflow_file,
            recommended_templates: m.recommended_templates,
        }
    }
}

pub fn all_game_specs(paths: &ProjectPaths) -> Vec<GameSpec> {
    list_installed_manifests(paths)
        .into_iter()
        .map(GameSpec::from)
        .collect()
}

pub fn get_game_spec(paths: &ProjectPaths, game_id: &str) -> Option<GameSpec> {
    get_installed_manifest(paths, game_id).map(GameSpec::from)
}

pub fn load_workflow(paths: &ProjectPaths, game_id: &str) -> Result<WorkflowDefinition> {
    let spec = get_game_spec(paths, game_id)
        .with_context(|| format!("组件 '{}' 尚未安装", game_id))?;
    let wf_path = paths
        .modules_dir
        .join(&spec.game_id)
        .join(&spec.workflow_file);
    let content = std::fs::read_to_string(&wf_path)
        .with_context(|| format!("读取工作流失败: {}", wf_path.display()))?;
    let def: WorkflowDefinition = serde_yaml::from_str(&content)
        .with_context(|| format!("解析工作流 YAML 失败: {}", wf_path.display()))?;
    Ok(def)
}

pub fn load_all_workflows(paths: &ProjectPaths) -> Result<Vec<WorkflowDefinition>> {
    let mut list = Vec::new();
    for spec in all_game_specs(paths) {
        list.push(load_workflow(paths, &spec.game_id)?);
    }
    Ok(list)
}

pub fn get_templates_status(paths: &ProjectPaths) -> Vec<TemplateStatusItem> {
    let mut items = Vec::new();
    for spec in all_game_specs(paths) {
        for tpl in spec.recommended_templates {
            let full = paths.templates_dir.join(&tpl.relative_path);
            let exists = full.is_file();
            let meta = crate::core::vision::load_template_meta(Path::new(&full));
            items.push(TemplateStatusItem {
                game_id: spec.game_id.clone(),
                relative_path: tpl.relative_path,
                display_name: tpl.display_name,
                description: tpl.description,
                default_roi: tpl.default_roi,
                exists,
                ref_width: meta.ref_width,
                ref_height: meta.ref_height,
            });
        }
    }
    items
}
