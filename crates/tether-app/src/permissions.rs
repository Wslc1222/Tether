use crate::notifications::NotificationAccess;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiskAccess {
    Authorized,
    Denied,
    NoProtectedDirectory,
    Unavailable,
}

impl DiskAccess {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Authorized => "已授权",
            Self::Denied => "未授权",
            Self::NoProtectedDirectory => "未检测到受保护目录",
            Self::Unavailable => "无法检测",
        }
    }

    pub(crate) fn detect() -> Self {
        if cfg!(target_os = "macos") {
            if let Some(home) = std::env::home_dir() {
                return Self::probe(["Library/Safari", "Library/Mail"].map(|relative| {
                    std::fs::read_dir(home.join(relative))?
                        .next()
                        .transpose()
                        .map(|_| ())
                }));
            }
        }
        Self::Unavailable
    }

    fn probe(results: impl IntoIterator<Item = std::io::Result<()>>) -> Self {
        use std::io::ErrorKind;
        let mut readable = false;
        let mut unavailable = false;
        for result in results {
            match result {
                Ok(()) => readable = true,
                Err(error) if error.kind() == ErrorKind::PermissionDenied => return Self::Denied,
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(_) => unavailable = true,
            }
        }
        if unavailable {
            Self::Unavailable
        } else if readable {
            Self::Authorized
        } else {
            Self::NoProtectedDirectory
        }
    }
}

pub(crate) struct SystemPermissions {
    pub(crate) disk: DiskAccess,
    pub(crate) notifications: NotificationAccess,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind::{NotFound, Other, PermissionDenied};

    #[test]
    fn protected_directory_probe_distinguishes_missing_from_denied() {
        assert_eq!(
            DiskAccess::probe([Err(NotFound.into()), Err(NotFound.into())]),
            DiskAccess::NoProtectedDirectory
        );
        assert_eq!(
            DiskAccess::probe([Err(NotFound.into()), Ok(())]),
            DiskAccess::Authorized
        );
        assert_eq!(
            DiskAccess::probe([Ok(()), Err(PermissionDenied.into())]),
            DiskAccess::Denied
        );
        assert_eq!(
            DiskAccess::probe([Err(Other.into()), Err(NotFound.into())]),
            DiskAccess::Unavailable
        );
    }
}
