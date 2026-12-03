use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// 工作区执行权限模式（极简二档，避免繁琐的逐条审批弹窗）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessMode {
    ReadOnly,
    AutoExecute,
}

/// 用户授权的本地项目工作区。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub access_mode: AccessMode,
    pub default_runner: Option<String>,
    #[serde(default)]
    pub group_id: Option<String>,
    #[serde(default)]
    pub sort_order: i64,
}

/// 工作区侧栏中的单层分组。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceGroup {
    pub id: String,
    pub name: String,
    pub sort_order: i64,
}
