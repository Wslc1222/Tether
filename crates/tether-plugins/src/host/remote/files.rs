use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{io::Read, path::Component};

impl PluginHost {
    pub(super) fn read_file(
        &self,
        plugin: &Plugin,
        requested: &Path,
        asset: bool,
    ) -> Result<Value, RpcError> {
        let denied = || RpcError::new("forbidden", "资源不在允许的范围内");
        let missing = |_: io::Error| RpcError::not_found("无法读取资源");
        let raw = requested.to_string_lossy();
        if raw.contains('\0') {
            return Err(denied());
        }
        let path = if asset {
            if requested.is_absolute()
                || raw.contains('\\')
                || requested.components().any(|p| p == Component::ParentDir)
            {
                return Err(denied());
            }
            let root = {
                let data = plugin.view.data.lock().unwrap();
                data.webview_manifest().map_err(webview_rpc_error)?;
                data.snapshot
                    .manifest_path
                    .parent()
                    .ok_or_else(denied)?
                    .to_owned()
            }
            .canonicalize()
            .map_err(missing)?;
            let file = root.join(requested).canonicalize().map_err(missing)?;
            if !file.starts_with(&root) || file == root {
                return Err(denied());
            }
            file
        } else {
            let workspaces = self
                .runtime
                .list_workspaces()
                .map_err(|e| RpcError::internal(e.to_string()))?;
            let active = self.app.lock().unwrap().active_workspace_id.clone();
            let workspace = workspaces.iter().find(|w| Some(&w.id) == active.as_ref());
            let file = if requested.is_absolute() {
                requested.canonicalize()
            } else {
                workspace
                    .ok_or_else(denied)?
                    .path
                    .join(requested)
                    .canonicalize()
            }
            .map_err(missing)?;
            let id = plugin
                .view
                .data
                .lock()
                .unwrap()
                .snapshot
                .manifest
                .id
                .clone();
            let dirs = [
                self.settings.data_dir.join(&id),
                self.settings.cache_dir.join(&id),
            ];
            let roots: Vec<_> = dirs
                .iter()
                .chain(workspaces.iter().map(|w| &w.path))
                .filter_map(|dir| dir.canonicalize().ok())
                .collect();
            if !roots
                .iter()
                .any(|root| file != *root && file.starts_with(root))
                && !(requested == file
                    && self.scope.lock().unwrap().allows_file(&self.runtime, &file))
            {
                // 显式引用只授权绝对文件。规范化后已在目录外，若上级路径曾经过授权根，
                // 就是通过父目录或链接越界，不能再借视图树获得授权。
                let explicit = |p: &Path| {
                    p.is_absolute()
                        && !p.components().any(|part| part == Component::ParentDir)
                        && !p.is_symlink()
                        && !p.ancestors().skip(1).any(|parent| {
                            parent.canonicalize().is_ok_and(|dir| roots.contains(&dir))
                        })
                };
                if !explicit(requested) {
                    return Err(denied());
                }
                let mut images = Vec::new();
                for root in plugin.view.data.lock().unwrap().snapshot.views.values() {
                    root.visit(&mut |node| match node {
                        UiNode::Image {
                            path: Some(path), ..
                        } => images.push(PathBuf::from(path)),
                        UiNode::Avatar { src, .. } => images.extend(src.iter().cloned()),
                        UiNode::ChatMessage(m) => {
                            if let Some(blocks) = &m.blocks {
                                for block in blocks {
                                    if let crate::ui::ChatMessageBlock::Images { items, .. } = block
                                    {
                                        images.extend(items.iter().map(|i| i.path.clone()));
                                    }
                                }
                            } else {
                                images.extend(m.images.iter().map(|i| i.path.clone()));
                            }
                            images.extend(m.sender.as_ref().and_then(|s| s.avatar_src.clone()));
                        }
                        UiNode::Textarea { completions, .. }
                        | UiNode::ChatComposer(crate::ui::ChatComposer { completions, .. }) => {
                            images.extend(
                                completions
                                    .iter()
                                    .flatten()
                                    .flat_map(|group| &group.items)
                                    .filter_map(|item| item.avatar_src.clone()),
                            );
                        }
                        _ => {}
                    });
                }
                if !images.iter().any(|p| {
                    p == requested
                        || (p.is_absolute()
                            && p.canonicalize().is_ok_and(|image| image == file)
                            && explicit(p))
                }) {
                    return Err(denied());
                }
            }
            file
        };
        let limit = if asset { 4 << 20 } else { 10 << 20 };
        let meta = path.metadata().map_err(missing)?;
        if !meta.is_file() || meta.len() > limit {
            return Err(denied());
        }
        let mut bytes = Vec::new();
        fs::File::open(&path)
            .map_err(missing)?
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .map_err(missing)?;
        if bytes.len() as u64 > limit {
            return Err(denied());
        }
        let mime = if asset {
            match requested
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str()
            {
                "html" | "htm" => "text/html",
                "js" | "mjs" => "text/javascript",
                "css" => "text/css",
                "json" => "application/json",
                "svg" => "image/svg+xml",
                "png" => "image/png",
                "jpeg" | "jpg" => "image/jpeg",
                "webp" => "image/webp",
                "gif" => "image/gif",
                "bmp" => "image/bmp",
                "ico" => "image/x-icon",
                "woff" => "font/woff",
                "woff2" => "font/woff2",
                "ttf" => "font/ttf",
                "otf" => "font/otf",
                "txt" => "text/plain",
                "wasm" => "application/wasm",
                _ => "application/octet-stream",
            }
        } else {
            match bytes.as_slice() {
                [137, 80, 78, 71, 13, 10, 26, 10, ..] => "image/png",
                [255, 216, 255, ..] => "image/jpeg",
                [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
                [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => "image/gif",
                [b'B', b'M', ..] if bytes.len() >= 26 => "image/bmp",
                _ if std::str::from_utf8(&bytes).is_ok_and(|text| {
                    let text = text.trim_start_matches('\u{feff}').trim_start();
                    let text = if text.starts_with("<?xml") {
                        text.split_once("?>").map_or("", |(_, s)| s.trim_start())
                    } else {
                        text
                    };
                    text.strip_prefix("<svg").is_some_and(|s| {
                        s.starts_with([' ', '\t', '\r', '\n', '>', '/']) && s.contains('>')
                    })
                }) =>
                {
                    "image/svg+xml"
                }
                _ => return Err(RpcError::invalid_params("不支持的图片格式")),
            }
        };
        let mut result = json!({"mime_type":mime,"data_base64":STANDARD.encode(bytes)});
        if !asset {
            result["filename"] = json!(path.file_name().and_then(|s| s.to_str()));
        }
        Ok(result)
    }
}
