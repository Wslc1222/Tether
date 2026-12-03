use std::{
    fs::{self, File},
    io::Write,
    path::Path,
};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use rustix::fs::{mkdirat, open, openat, unlinkat, AtFlags, Mode, OFlags};
use rustix::io::Errno;
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::wire::Error;

const MAX_IMAGE_BYTES: usize = 6 * 1024 * 1024;
const MAX_BASE64_BYTES: usize = MAX_IMAGE_BYTES.div_ceil(3) * 4;

#[derive(Deserialize)]
pub(crate) struct Upload {
    filename: String,
    mime_type: String,
    data_base64: String,
}

impl Upload {
    pub(crate) fn save(self, data_dir: &Path) -> Result<Value, Error> {
        if self.filename.is_empty()
            || self.filename.len() > 255
            || matches!(self.filename.as_str(), "." | "..")
            || self.filename.contains(['/', '\\', ':'])
            || self.filename.chars().any(char::is_control)
        {
            return Err(Error::new("invalid_params", "图片文件名无效"));
        }
        if self.data_base64.len() > MAX_BASE64_BYTES {
            return Err(Error::new("image_too_large", "图片大小不能超过 6 MiB"));
        }
        let bytes = STANDARD
            .decode(&self.data_base64)
            .map_err(|_| Error::new("invalid_params", "图片 Base64 编码无效"))?;
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(Error::new("image_too_large", "图片大小不能超过 6 MiB"));
        }
        let ext = match (self.mime_type.as_str(), bytes.as_slice()) {
            ("image/png", [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, ..]) => "png",
            ("image/jpeg", [0xff, 0xd8, 0xff, ..]) => "jpg",
            ("image/webp", [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..]) => {
                "webp"
            }
            ("image/gif", [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..]) => "gif",
            _ => {
                return Err(Error::new(
                    "invalid_params",
                    "图片格式无效或与 MIME 类型不匹配",
                ))
            }
        };
        let failure = || Error::new("internal_error", "无法保存图片附件");
        if !data_dir.is_absolute() {
            return Err(failure());
        }
        let root = fs::canonicalize(data_dir).map_err(|_| failure())?;
        let dir_flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let root_fd = open(&root, dir_flags, Mode::empty()).map_err(|_| failure())?;
        match mkdirat(&root_fd, "attachments", Mode::RWXU) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(_) => return Err(failure()),
        }
        let dir =
            openat(&root_fd, "attachments", dir_flags, Mode::empty()).map_err(|_| failure())?;
        let stored = format!("{}.{ext}", Uuid::new_v4());
        let fd = openat(
            &dir,
            stored.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(|_| failure())?;
        if File::from(fd).write_all(&bytes).is_err() {
            let _ = unlinkat(&dir, stored.as_str(), AtFlags::empty());
            return Err(failure());
        }
        Ok(json!({
            "path": root.join("attachments").join(stored),
            "mime_type": self.mime_type,
            "name": self.filename
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

    fn upload(name: &str, bytes: &[u8]) -> Upload {
        Upload {
            filename: name.into(),
            mime_type: "image/png".into(),
            data_base64: STANDARD.encode(bytes),
        }
    }

    #[test]
    fn stores_only_under_attachments_with_generated_name() {
        let data = tempfile::tempdir().unwrap();
        let result = upload("相册.png", PNG).save(data.path()).unwrap();
        let path = Path::new(result["path"].as_str().unwrap());
        assert_eq!(
            path.parent().unwrap(),
            data.path().canonicalize().unwrap().join("attachments")
        );
        assert!(Uuid::parse_str(path.file_stem().unwrap().to_str().unwrap()).is_ok());
        assert_eq!(fs::read(path).unwrap(), PNG);
        assert_eq!(result["name"], "相册.png");
        assert_eq!(result["mime_type"], "image/png");
    }

    #[test]
    fn rejects_supplied_paths_symlinks_mime_mismatches_and_large_uploads() {
        let data = tempfile::tempdir().unwrap();
        for name in [
            "../escape.png",
            "/tmp/escape.png",
            "folder\\escape.png",
            "..",
        ] {
            assert_eq!(
                upload(name, PNG).save(data.path()).unwrap_err().code,
                "invalid_params"
            );
        }
        assert_eq!(
            upload("fake.png", b"text")
                .save(data.path())
                .unwrap_err()
                .code,
            "invalid_params"
        );
        assert_eq!(
            upload("big.png", &vec![0; MAX_IMAGE_BYTES + 1])
                .save(data.path())
                .unwrap_err()
                .code,
            "image_too_large"
        );
        let outside = tempfile::tempdir().unwrap();
        symlink(outside.path(), data.path().join("attachments")).unwrap();
        assert!(upload("image.png", PNG).save(data.path()).is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }

    #[test]
    fn accepts_an_image_at_the_decoded_size_limit() {
        let data = tempfile::tempdir().unwrap();
        let mut input = vec![0; MAX_IMAGE_BYTES];
        input[..PNG.len()].copy_from_slice(PNG);
        let written = upload("limit.png", &input).save(data.path()).unwrap();
        assert_eq!(
            fs::metadata(written["path"].as_str().unwrap())
                .unwrap()
                .len(),
            MAX_IMAGE_BYTES as u64
        );
    }
}
