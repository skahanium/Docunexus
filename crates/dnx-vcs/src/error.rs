//! `dnx-vcs` 的错误类型。
//!
//! 手写 `enum` + `Display` + `std::error::Error`，不引 thiserror / anyhow——与 `DocError` /
//! `FontError` / `DocxError` 同风格。每个变体带足上下文（哪个对象、哪个名字、哪条路径），
//! 错误消息直接给用户看。
//!
//! IO 错误的原因存成字符串而不是 `io::Error`：这样才能像兄弟错误类型一样派生
//! `Clone` / `PartialEq` / `Eq`，测试里可以直接比较。

use std::fmt;
use std::path::{Path, PathBuf};

use crate::id::ObjectId;

/// 对象的种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectKind {
    /// 原始字节：正文、属性或资源文件。
    Blob,
    /// 提交对象。
    Commit,
}

impl ObjectKind {
    /// 在 `.dnx/objects/` 下的目录名。
    pub fn as_str(self) -> &'static str {
        match self {
            ObjectKind::Blob => "blob",
            ObjectKind::Commit => "commit",
        }
    }
}

impl fmt::Display for ObjectKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 版本库操作失败的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VcsError {
    /// 读写文件失败：带具体路径与当时在做什么，便于定位。
    Io {
        /// 出错的文件或目录。
        path: PathBuf,
        /// 当时在做什么（中文短语，如"读取对象"）。
        action: &'static str,
        /// 底层 IO 错误的消息。
        reason: String,
    },
    /// 项目尚未初始化版本库（`.dnx/` 不存在）。
    NotInitialized {
        /// 项目根目录。
        root: PathBuf,
    },
    /// 不是 64 位小写十六进制的对象 ID。
    InvalidObjectId {
        /// 不合法的文本。
        value: String,
    },
    /// 对象在对象库里不存在。
    ObjectNotFound {
        /// 哪一种对象。
        kind: ObjectKind,
        /// 找不到的对象 ID。
        id: ObjectId,
    },
    /// 对象文件的内容算出的哈希与它的文件名不一致：被篡改或损坏。
    /// 不会被静默接受，也不会被自动修复（C-60）。
    CorruptObject {
        /// 哪一种对象。
        kind: ObjectKind,
        /// 文件名所声明的对象 ID。
        id: ObjectId,
        /// 文件内容实际算出的对象 ID。
        actual: ObjectId,
    },
    /// 提交对象的内容不合法，编码不出来：版本号不对、资源路径非法或未按序排列。
    /// 这是构造 [`crate::Commit`](crate::commit::Commit) 时的错误，对象还没有落到磁盘上。
    InvalidCommit {
        /// 为什么不合法。
        reason: String,
    },
    /// 磁盘上的 commit 对象文本不合法（解析时发现）。
    InvalidCommitFormat {
        /// 出问题的对象 ID。
        id: ObjectId,
        /// 哪里不合法。
        reason: String,
    },
    /// 写锁已被占用。`pid` / `timestamp` 取自锁文件；锁文件为空或损坏时为 `None`。
    Locked {
        /// 持有锁的进程号。
        pid: Option<u32>,
        /// 持有锁的起始时间（Unix 秒）。
        timestamp: Option<u64>,
    },
    /// `doc-id`、标签名或资源相对路径不合法。
    InvalidName {
        /// 哪一种名字（`"doc-id"`、`"标签名"` 或 `"资源路径"`）。
        kind: &'static str,
        /// 不合法的值。
        value: String,
        /// 为什么不合法。
        reason: &'static str,
    },
    /// 公文目录里的 `属性.toml` 有问题：不是合法的 TOML、缺 `doc-id`，或 `doc-id` 与被提交的
    /// 公文不一致（防止把 A 公文的内容记到 B 公文的历史里）。
    InvalidAttributes {
        /// 出问题的属性文件。
        path: PathBuf,
        /// 哪里有问题。
        reason: String,
    },
    /// 这份公文没有需要提交的改动（R-08）。
    NothingToCommit {
        /// 没有改动的公文。
        doc_id: String,
    },
    /// 标签已经存在。同名标签不会被悄悄改成指向别的提交。
    TagAlreadyExists {
        /// 标签所属的公文。
        doc_id: String,
        /// 已存在的标签名。
        name: String,
    },
    /// 要操作的标签不存在。
    TagNotFound {
        /// 标签所属的公文。
        doc_id: String,
        /// 找不到的标签名。
        name: String,
    },
    /// 要打标签的提交不属于这份公文的历史（包括这份公文还没有任何提交）。
    ForeignCommit {
        /// 被打标签的公文。
        doc_id: String,
        /// 不属于它的提交。
        commit_id: ObjectId,
    },
    /// 应当是 UTF-8 文本的对象不是合法的 UTF-8（做差异对比时发现）。
    /// 不会用替换字符硬算出一个看似正常的差异。
    NotUtf8 {
        /// 不是 UTF-8 的对象。
        id: ObjectId,
        /// 它是什么（"正文"或"属性"）。
        what: &'static str,
    },
    /// 回滚时工作区有尚未提交的改动（或正文、属性缺失、损坏），且调用方没有要求强制回滚。
    /// 工作区没有任何文件被改写。
    DirtyWorkspace {
        /// 有未提交改动的公文。
        doc_id: String,
    },
    /// 检出历史版本的目标目录不可用：不是空的，或者位于 `.dnx/` 之内。
    ExportTarget {
        /// 被拒绝的目标目录。
        path: PathBuf,
        /// 为什么不可用。
        reason: String,
    },
    /// 对象库里混入了不是对象的文件（`objects/` 下的文件名不是合法的对象 ID）。
    /// 清理遇到这种文件就中止、一个对象都不删，等调用方先用 fsck 排查。
    ForeignObject {
        /// 那个不认识的文件。
        path: PathBuf,
    },
}

impl VcsError {
    /// 把 IO 错误包成 [`VcsError::Io`]。
    pub(crate) fn io(path: &Path, action: &'static str, err: std::io::Error) -> Self {
        VcsError::Io {
            path: path.to_path_buf(),
            action,
            reason: err.to_string(),
        }
    }
}

impl fmt::Display for VcsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VcsError::Io {
                path,
                action,
                reason,
            } => write!(f, "{action}失败：{}（{reason}）", path.display()),
            VcsError::NotInitialized { root } => write!(
                f,
                "项目 {} 还没有初始化版本库（缺少 .dnx/ 目录）",
                root.display()
            ),
            VcsError::InvalidObjectId { value } => {
                write!(f, "“{value}”不是合法的对象 ID（应为 64 位小写十六进制）")
            }
            VcsError::ObjectNotFound { kind, id } => {
                write!(f, "对象库里没有 {kind} 对象 {id}")
            }
            VcsError::CorruptObject { kind, id, actual } => write!(
                f,
                "{kind} 对象 {id} 已损坏：文件内容算出的哈希是 {actual}，与文件名不一致。\
                 版本库不会被自动修复，请先用 fsck 排查",
            ),
            VcsError::InvalidCommit { reason } => {
                write!(f, "提交对象的内容不合法，无法编码：{reason}")
            }
            VcsError::InvalidCommitFormat { id, reason } => {
                write!(f, "提交对象 {id} 的格式不合法：{reason}")
            }
            VcsError::Locked { pid, timestamp } => {
                let pid = pid.map_or_else(|| "未知".to_string(), |p| p.to_string());
                let timestamp = timestamp.map_or_else(|| "未知".to_string(), |t| t.to_string());
                write!(
                    f,
                    "版本库正被另一个写操作占用（.dnx/lock：进程 {pid}，起始 Unix 时间 {timestamp}）。\
                     确认没有其他进程在写之后，可以移除遗留的锁",
                )
            }
            VcsError::InvalidName {
                kind,
                value,
                reason,
            } => write!(f, "{kind}“{value}”不合法：{reason}"),
            VcsError::InvalidAttributes { path, reason } => {
                write!(f, "属性文件 {} 有问题：{reason}", path.display())
            }
            VcsError::NothingToCommit { doc_id } => {
                write!(f, "公文 {doc_id} 没有需要提交的改动")
            }
            VcsError::TagAlreadyExists { doc_id, name } => write!(
                f,
                "公文 {doc_id} 已有名为「{name}」的标签；要改它的指向，请先删除再重新创建"
            ),
            VcsError::TagNotFound { doc_id, name } => {
                write!(f, "公文 {doc_id} 没有名为「{name}」的标签")
            }
            VcsError::ForeignCommit { doc_id, commit_id } => write!(
                f,
                "提交 {commit_id} 不在公文 {doc_id} 的历史里，不能给它打标签"
            ),
            VcsError::NotUtf8 { id, what } => {
                write!(f, "{what}对象 {id} 不是合法的 UTF-8，无法做差异对比")
            }
            VcsError::DirtyWorkspace { doc_id } => write!(
                f,
                "公文 {doc_id} 的工作区有尚未提交的改动（或正文、属性缺失、损坏），\
                 回滚会覆盖这些内容；确认要放弃它们时请要求强制回滚"
            ),
            VcsError::ExportTarget { path, reason } => {
                write!(f, "不能把历史版本检出到 {}：{reason}", path.display())
            }
            VcsError::ForeignObject { path } => write!(
                f,
                "对象库里混入了不是对象的文件 {}；为避免误删，已停止清理且没有删除任何对象，\
                 请先用 fsck 排查",
                path.display()
            ),
        }
    }
}

impl std::error::Error for VcsError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn io_error_names_the_action_and_the_path() {
        let err = VcsError::io(
            Path::new(r"D:\项目\.dnx\objects\blob\aa\bb"),
            "读取对象",
            std::io::Error::new(std::io::ErrorKind::NotFound, "找不到文件"),
        );
        let text = err.to_string();
        assert!(text.contains("读取对象失败"), "{text}");
        assert!(text.contains("objects"), "{text}");
        assert!(text.contains("找不到文件"), "{text}");
    }

    #[test]
    fn corrupt_object_reports_both_hashes() {
        let id = ObjectId::hash(b"original");
        let actual = ObjectId::hash(b"tampered");
        let err = VcsError::CorruptObject {
            kind: ObjectKind::Blob,
            id,
            actual,
        };
        let text = err.to_string();
        assert!(text.contains(&id.to_string()), "{text}");
        assert!(text.contains(&actual.to_string()), "{text}");
        assert!(text.contains("不会被自动修复"), "{text}");
    }

    #[test]
    fn locked_error_copes_with_an_unreadable_lock_file() {
        let known = VcsError::Locked {
            pid: Some(4242),
            timestamp: Some(1_700_000_000),
        };
        assert!(known.to_string().contains("4242"), "{known}");

        let unknown = VcsError::Locked {
            pid: None,
            timestamp: None,
        };
        let text = unknown.to_string();
        assert!(text.contains("未知"), "{text}");
        assert!(text.contains(".dnx/lock"), "{text}");
    }

    #[test]
    fn invalid_name_error_names_the_kind_and_the_value() {
        let err = validate_like_doc_id("a/b");
        let text = err.to_string();
        assert!(text.contains("doc-id"), "{text}");
        assert!(text.contains("a/b"), "{text}");
        assert!(text.contains("路径分隔符"), "{text}");
    }

    fn validate_like_doc_id(value: &str) -> VcsError {
        VcsError::InvalidName {
            kind: "doc-id",
            value: value.to_string(),
            reason: "含路径分隔符",
        }
    }
}
